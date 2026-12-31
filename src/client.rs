//! Async HTTP client wrapping the Alpaca Markets REST API.
use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, TimeDelta};

use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::config::{AlpacaConfig, AlpacaEnv};
use crate::error::{error_message, Error, Result};
use crate::prefs::ProxySection;
use crate::retry::{parse_retry_after, random_u64, RetryPolicy};
use crate::types::{
    AccountInfo, Adjustment, Asset, BarsResponse, CalendarDay, HistoricalBar,
    HistoricalBarsResponse, MarketClock, MinuteBar, NewsArticle, NewsResponse, Order, OrderId,
    OrderRequest, PortfolioHistory, Position, Snapshot, Watchlist, WatchlistId, WatchlistSummary,
};

/// The most orders `GET /orders` returns in one page.
const ORDERS_PAGE_SIZE: u32 = 500;

/// No query string.
const NO_QUERY: &[(&str, &str)] = &[];

/// How long [`AlpacaClient`] waits before giving up on a request.
///
/// Both limits apply to each attempt, so a retried call can take several times
/// as long. Exceeding either one is an [`Error::Timeout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Limit on opening the connection, including the TLS handshake.
    pub connect: Duration,
    /// Limit on the whole request, from connecting to reading the last byte of
    /// the response.
    pub request: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            request: Duration::from_secs(30),
        }
    }
}

/// Async HTTP client for the Alpaca Markets REST API.
///
/// All methods require valid credentials in the [`AlpacaConfig`] provided at
/// construction time. Each call sets the `APCA-API-KEY-ID` and
/// `APCA-API-SECRET-KEY` request headers automatically.
///
/// Every method checks the HTTP status before reading the body and returns a
/// typed [`Error`], so callers can tell a rejected request from a network
/// failure without parsing a message.
///
/// Requests answered with HTTP 429 or 5xx, and `GET` requests that time out,
/// are retried with backoff, three attempts by default; see [`RetryPolicy`] and
/// [`AlpacaClient::with_retry_policy`].
///
/// Requests give up after the limits in [`Timeouts`]; see
/// [`AlpacaClient::with_timeouts`].
pub struct AlpacaClient {
    http: reqwest::Client,
    config: AlpacaConfig,
    retry: RetryPolicy,
    /// Kept so that [`AlpacaClient::with_timeouts`] can rebuild `http`.
    proxy: Option<reqwest::Proxy>,
}

/// Build the proxy described by the `[proxy]` preferences, if any.
///
/// `socks5` wins over `http` when both are set. Returns `Ok(None)` when no proxy
/// is configured so the caller falls back to `HTTP_PROXY` / `HTTPS_PROXY`.
/// The URL is deliberately left out of the error: it may embed credentials.
fn proxy_from_prefs(cfg: &ProxySection) -> Result<Option<reqwest::Proxy>> {
    let non_empty = |s: &Option<String>| s.clone().filter(|v| !v.trim().is_empty());
    let Some(url) = non_empty(&cfg.socks5).or_else(|| non_empty(&cfg.http)) else {
        return Ok(None);
    };
    let proxy = reqwest::Proxy::all(url.trim())
        .map_err(|_| Error::Config("invalid proxy URL in preferences".into()))?;
    let no_proxy = non_empty(&cfg.no_proxy).and_then(|list| reqwest::NoProxy::from_string(&list));
    Ok(Some(proxy.no_proxy(no_proxy)))
}

/// The HTTP client, through `proxy` when there is one.
fn build_http(proxy: Option<reqwest::Proxy>, timeouts: Timeouts) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(timeouts.connect)
        .timeout(timeouts.request);
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| Error::Config(format!("failed to build HTTP client: {e}")))
}

/// How the next page of `/orders` is bounded. `until` is exclusive.
#[derive(Clone, Copy, PartialEq)]
enum Cursor {
    /// At the oldest submit time seen. Pages cannot overlap, but orders that
    /// share that time and did not fit are skipped.
    Exclusive,
    /// Just after it, so those orders are read again along with the rest.
    Overlapping,
}

/// Why a walk through `/orders` ended.
#[derive(PartialEq)]
enum WalkEnd {
    /// A short page: there is nothing more.
    ShortPage,
    /// A full page that gave nothing to continue from.
    Stuck,
    /// The page limit was reached.
    PageCap,
}

/// `timestamp` a microsecond later, or unchanged if it is not RFC 3339.
fn just_after(timestamp: &str) -> String {
    DateTime::parse_from_rfc3339(timestamp).map_or_else(
        |_| timestamp.to_owned(),
        |t| (t + TimeDelta::microseconds(1)).to_rfc3339_opts(SecondsFormat::AutoSi, true),
    )
}

/// The error for a non-success `status`, from the response `body` and its
/// `Retry-After` header.
fn status_error(
    status: StatusCode,
    retry_after: Option<std::time::Duration>,
    body: &[u8],
) -> Error {
    match status {
        StatusCode::TOO_MANY_REQUESTS => Error::RateLimited { retry_after },
        // Not 403: Alpaca answers it for refusals such as insufficient buying
        // power, and rejects bad credentials with 401.
        StatusCode::UNAUTHORIZED => Error::Auth {
            status: status.as_u16(),
            message: error_message(body, status),
        },
        _ => Error::Api {
            status: status.as_u16(),
            message: error_message(body, status),
        },
    }
}

/// `GET /account` style label for `method` and the path of `url`, without the
/// host or query string, for error messages.
fn endpoint_label(method: &Method, url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let path = path.split('?').next().unwrap_or(path);
    format!("{method} {path}")
}

impl AlpacaClient {
    /// Create a new client using the given configuration.
    ///
    /// Uses reqwest's defaults, so `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY`
    /// are honoured. Use [`AlpacaClient::with_proxy`] to apply saved preferences.
    ///
    /// # Panics
    ///
    /// If the TLS backend cannot be initialised, as `reqwest::Client::new` does.
    pub fn new(config: AlpacaConfig) -> Self {
        Self {
            http: build_http(None, Timeouts::default()).expect("failed to build HTTP client"),
            config,
            retry: RetryPolicy::default(),
            proxy: None,
        }
    }

    /// Replace the default [`Timeouts`], consuming and returning `self`. The
    /// proxy and retry policy are kept.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] if the HTTP client cannot be rebuilt.
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Result<Self> {
        self.http = build_http(self.proxy.clone(), timeouts)?;
        Ok(self)
    }

    /// Replace the retry policy, consuming and returning `self`.
    ///
    /// Use [`RetryPolicy::none`] to make a single attempt per call.
    pub fn with_retry_policy(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Create a client that routes REST traffic through the proxy in `proxy`.
    ///
    /// Priority: `[proxy]` preferences, then the `HTTP_PROXY` / `HTTPS_PROXY`
    /// environment variables, then a direct connection.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] if the configured proxy URL is invalid, rather than
    /// silently connecting directly, or the HTTP client cannot be built.
    pub fn with_proxy(config: AlpacaConfig, proxy: &ProxySection) -> Result<Self> {
        let proxy = proxy_from_prefs(proxy)?;
        Ok(Self {
            http: build_http(proxy.clone(), Timeouts::default())?,
            config,
            retry: RetryPolicy::default(),
            proxy,
        })
    }

    /// Returns `true` when this client is configured for the paper trading environment.
    ///
    /// Useful for skipping API calls that are unsupported on the paper endpoint
    /// (e.g., `/v2/watchlists`).
    pub fn is_paper(&self) -> bool {
        self.config.env == AlpacaEnv::Paper
    }

    /// Returns `true` when dry-run mode is active.
    ///
    /// In dry-run mode, order-submission calls are simulated locally and never
    /// forwarded to the Alpaca API. All read-only calls still reach the
    /// configured endpoint.
    pub fn is_dry_run(&self) -> bool {
        self.config.dry_run
    }

    fn auth_headers(&self) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(
            "APCA-API-KEY-ID",
            HeaderValue::from_str(&self.config.key)
                .map_err(|_| Error::Config("API key contains invalid header characters".into()))?,
        );
        headers.insert(
            "APCA-API-SECRET-KEY",
            HeaderValue::from_str(&self.config.secret).map_err(|_| {
                Error::Config("API secret contains invalid header characters".into())
            })?,
        );
        Ok(headers)
    }

    /// How long to wait before retrying after `err`, or `None` to give up.
    ///
    /// `retry` counts the retries already made. A 429, a 5xx or a timeout is
    /// retried. A `POST` is retried only on 429: after a 5xx or a timeout it may
    /// have been processed, and repeating an order submission could place it
    /// twice. A timeout is retried only for a `GET`, since a `DELETE` that did
    /// succeed would fail the second time.
    fn retry_delay(
        &self,
        method: &Method,
        err: &Error,
        retry: u32,
        random: u64,
    ) -> Option<std::time::Duration> {
        if retry + 1 >= self.retry.max_attempts {
            return None;
        }
        match err {
            Error::RateLimited { retry_after } => {
                Some(self.retry.delay(retry, *retry_after, random))
            }
            Error::Api { status, .. } if *status >= 500 && *method != Method::POST => {
                Some(self.retry.delay(retry, None, random))
            }
            Error::Timeout(_) if *method == Method::GET => {
                Some(self.retry.delay(retry, None, random))
            }
            _ => None,
        }
    }

    /// Send a request, retrying per the [`RetryPolicy`], and return the body of
    /// a success response.
    ///
    /// The status is checked before the body is read, so a 4xx or 5xx is
    /// reported as what it is instead of as a decode failure. When the retry
    /// budget runs out the last error is returned.
    async fn send<Q: Serialize + ?Sized>(
        &self,
        method: Method,
        url: String,
        query: &Q,
        body: Option<&serde_json::Value>,
    ) -> Result<Vec<u8>> {
        let mut retry = 0;
        loop {
            let err = match self.send_once(&method, &url, query, body).await {
                Ok(bytes) => return Ok(bytes),
                Err(err) => err,
            };
            let Some(wait) = self.retry_delay(&method, &err, retry, random_u64()) else {
                return Err(err);
            };
            tracing::warn!(
                endpoint = %endpoint_label(&method, &url),
                error = %err,
                retry = retry + 1,
                wait_ms = wait.as_millis() as u64,
                "request failed; retrying"
            );
            tokio::time::sleep(wait).await;
            retry += 1;
        }
    }

    /// One attempt of [`send`](Self::send).
    async fn send_once<Q: Serialize + ?Sized>(
        &self,
        method: &Method,
        url: &str,
        query: &Q,
        body: Option<&serde_json::Value>,
    ) -> Result<Vec<u8>> {
        let mut req = self
            .http
            .request(method.clone(), url)
            .query(query)
            .headers(self.auth_headers()?);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);
        let bytes = resp.bytes().await?;
        if status.is_success() {
            Ok(bytes.to_vec())
        } else {
            Err(status_error(status, retry_after, &bytes))
        }
    }

    /// [`send`](Self::send), then decode the body as JSON.
    async fn fetch<T: DeserializeOwned, Q: Serialize + ?Sized>(
        &self,
        method: Method,
        url: String,
        query: &Q,
        body: Option<&serde_json::Value>,
    ) -> Result<T> {
        let endpoint = endpoint_label(&method, &url);
        let bytes = self.send(method, url, query, body).await?;
        serde_json::from_slice(&bytes).map_err(|source| Error::Decode { endpoint, source })
    }

    /// Like [`fetch`](Self::fetch), but a JSON `null` body is the type's
    /// default (an empty list or map). Alpaca sends `null` where a Go nil slice
    /// would be.
    async fn fetch_or_default<T: DeserializeOwned + Default, Q: Serialize + ?Sized>(
        &self,
        method: Method,
        url: String,
        query: &Q,
    ) -> Result<T> {
        self.fetch::<Option<T>, Q>(method, url, query, None)
            .await
            .map(Option::unwrap_or_default)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.config.base_url, path)
    }

    /// Append the configured `feed` query parameter, when the feed has one.
    fn add_feed(&self, params: &mut Vec<(&'static str, String)>) {
        if let Some(feed) = self.config.data_feed.rest_feed() {
            params.push(("feed", feed.to_string()));
        }
    }

    /// Build a URL against the Alpaca market-data API (`data.alpaca.markets`).
    ///
    /// In production the data API lives on a separate host from the broker API.
    /// For local tests (base URL is not `alpaca.markets`) we fall back to the
    /// configured base URL so wiremock mocks work without a second server.
    fn data_url(&self, path: &str) -> String {
        if self.config.base_url.contains("alpaca.markets") {
            format!("https://data.alpaca.markets/v2{}", path)
        } else {
            format!("{}{}", self.config.base_url, path)
        }
    }

    /// Fetch the current account snapshot (`GET /account`).
    pub async fn get_account(&self) -> Result<AccountInfo> {
        self.fetch(Method::GET, self.url("/account"), NO_QUERY, None)
            .await
    }

    /// Fetch all current open positions (`GET /positions`).
    pub async fn get_positions(&self) -> Result<Vec<Position>> {
        self.fetch_or_default(Method::GET, self.url("/positions"), NO_QUERY)
            .await
    }

    /// Fetch every order with `status` (`GET /orders`), newest first.
    ///
    /// Common values for `status`: `"open"`, `"closed"`, `"all"`.
    ///
    /// Reads as many pages of 500 as it takes. For `"closed"` and `"all"` that
    /// is the account's whole order history; use
    /// [`get_closed_orders`](Self::get_closed_orders) to read a bounded part.
    ///
    /// # Errors
    ///
    /// [`Error::Incomplete`] if the end of the list cannot be reached. A partial
    /// list is never returned.
    pub async fn get_orders(&self, status: &str) -> Result<Vec<Order>> {
        self.all_orders(status, None, None).await
    }

    /// Fetch every order with `status` for `symbols` (`GET /orders`), newest
    /// first. Returns an empty list, without a request, if `symbols` has no
    /// non-blank entry.
    ///
    /// Use this to find a bracket order's stop-loss once the entry has filled.
    /// That leg is `held`, which `"open"` leaves out; `"all"` returns it as an
    /// order of its own.
    ///
    /// `"all"` also returns cancelled, filled and expired orders, and `held`
    /// alone does not identify a working stop: filter on [`Order::side`],
    /// [`Order::stop_price`] and [`Order::status`]. A bracket's legs exist
    /// before its entry fills, so check that there is a position too.
    ///
    /// Reads as many pages of 500 as it takes. For `"closed"` and `"all"` that
    /// is the whole order history of those symbols; use
    /// [`get_orders_for_symbols_after`](Self::get_orders_for_symbols_after) to
    /// read a bounded part.
    ///
    /// # Errors
    ///
    /// [`Error::Incomplete`] if the end of the list cannot be reached. A partial
    /// list is never returned.
    pub async fn get_orders_for_symbols(
        &self,
        status: &str,
        symbols: &[String],
    ) -> Result<Vec<Order>> {
        self.orders_for_symbols(status, symbols, None).await
    }

    /// [`get_orders_for_symbols`](Self::get_orders_for_symbols), reading only
    /// orders submitted after `after`, an RFC 3339 time such as
    /// `2026-03-01T00:00:00Z`.
    ///
    /// The bound is on [`Order::submitted_at`], not on when an order filled or
    /// last changed. To find orders that can still execute, reach back further
    /// than the oldest of them: Alpaca cancels a GTC order 90 days after it is
    /// created.
    ///
    /// Do not take the bound from a bracket's entry. The stop-loss leg is
    /// submitted slightly before the entry and keeps that time, so `after` set
    /// to the entry's `submitted_at` leaves the stop-loss out. Use a time before
    /// the bracket was placed.
    ///
    /// Do not rely on the bound to leave out an order submitted at `after`
    /// itself. Alpaca compares finer times than it reports, so passing back an
    /// order's `submitted_at` can return that order again.
    ///
    /// Alpaca ignores a blank `after`, which reads the whole history.
    ///
    /// # Errors
    ///
    /// [`Error::Api`] with status 422 if Alpaca cannot read `after`, and
    /// [`Error::Incomplete`] as for `get_orders_for_symbols`.
    pub async fn get_orders_for_symbols_after(
        &self,
        status: &str,
        symbols: &[String],
        after: &str,
    ) -> Result<Vec<Order>> {
        self.orders_for_symbols(status, symbols, Some(after)).await
    }

    async fn orders_for_symbols(
        &self,
        status: &str,
        symbols: &[String],
        after: Option<&str>,
    ) -> Result<Vec<Order>> {
        // An empty `symbols` parameter would not filter at all.
        let symbols = symbols
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",");
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        self.all_orders(status, Some(&symbols), after).await
    }

    /// Read `/orders` to its end, or fail with [`Error::Incomplete`].
    async fn all_orders(
        &self,
        status: &str,
        symbols: Option<&str>,
        after: Option<&str>,
    ) -> Result<Vec<Order>> {
        let (orders, end) = self
            .walk_orders(
                status,
                symbols,
                after,
                ORDERS_PAGE_SIZE,
                u32::MAX,
                Cursor::Overlapping,
            )
            .await?;
        if end == WalkEnd::ShortPage {
            Ok(orders)
        } else {
            Err(Error::Incomplete {
                fetched: orders.len(),
            })
        }
    }

    /// Fetch closed orders, newest first, following pagination until Alpaca
    /// has no more or `max_pages` pages have been read.
    ///
    /// `/orders` has no page token. Each page is requested with
    /// `direction=desc` and `until` set to the submit time of the oldest order
    /// of the page before; `until` is exclusive, so pages do not overlap, but
    /// orders are de-duplicated by id regardless. Reading stops early on a
    /// short page.
    ///
    /// Returns the orders and whether the walk stopped at `max_pages` with more
    /// left to read.
    pub async fn get_closed_orders(
        &self,
        page_size: u32,
        max_pages: u32,
    ) -> Result<(Vec<Order>, bool)> {
        let (orders, end) = self
            .walk_orders(
                "closed",
                None,
                None,
                page_size,
                max_pages,
                Cursor::Exclusive,
            )
            .await?;
        Ok((orders, end == WalkEnd::PageCap))
    }

    /// Page through `/orders` with `status`, newest first, de-duplicated by id.
    /// `symbols` is a comma-separated filter, or `None` for every symbol.
    /// `after` bounds every page by submit time.
    async fn walk_orders(
        &self,
        status: &str,
        symbols: Option<&str>,
        after: Option<&str>,
        page_size: u32,
        max_pages: u32,
        cursor: Cursor,
    ) -> Result<(Vec<Order>, WalkEnd)> {
        let limit = page_size.to_string();
        let mut orders: Vec<Order> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut until: Option<String> = None;

        for _ in 0..max_pages {
            let mut query = vec![
                ("status", status),
                ("direction", "desc"),
                ("limit", limit.as_str()),
            ];
            if let Some(s) = symbols {
                query.push(("symbols", s));
            }
            if let Some(a) = after {
                query.push(("after", a));
            }
            if let Some(u) = until.as_deref() {
                query.push(("until", u));
            }
            let page: Vec<Order> = self
                .fetch_or_default(Method::GET, self.url("/orders"), &query)
                .await?;

            let full = page.len() >= page_size as usize;
            let next = page
                .iter()
                .filter_map(|o| o.submitted_at.as_deref())
                .next_back()
                .map(|oldest| match cursor {
                    Cursor::Exclusive => oldest.to_owned(),
                    Cursor::Overlapping => just_after(oldest),
                });
            let before = orders.len();
            for order in page {
                if seen.insert(order.id) {
                    orders.push(order);
                }
            }
            if !full {
                return Ok((orders, WalkEnd::ShortPage));
            }
            // A full page that moved the cursor nowhere would loop forever.
            match next {
                Some(next) if orders.len() > before && until.as_ref() != Some(&next) => {
                    until = Some(next)
                }
                _ => return Ok((orders, WalkEnd::Stuck)),
            }
        }
        Ok((orders, WalkEnd::PageCap))
    }

    /// Submit a new order (`POST /orders`).
    ///
    /// Returns the created [`Order`] with its assigned `id` and initial status.
    pub async fn submit_order(&self, req: &OrderRequest) -> Result<Order> {
        let body = serde_json::to_value(req).map_err(|source| Error::Decode {
            endpoint: "POST /orders (request)".into(),
            source,
        })?;
        self.fetch(Method::POST, self.url("/orders"), NO_QUERY, Some(&body))
            .await
    }

    /// Cancel an open order by its ID (`DELETE /orders/{id}`).
    ///
    /// The ID is an [`OrderId`], so a watchlist or asset ID cannot be passed by
    /// mistake:
    ///
    /// ```compile_fail
    /// use alpaca_trader_rs::{client::AlpacaClient, types::WatchlistId};
    ///
    /// async fn wrong(client: &AlpacaClient, watchlist: WatchlistId) {
    ///     // error[E0308]: expected `OrderId`, found `WatchlistId`
    ///     let _ = client.cancel_order(watchlist).await;
    /// }
    /// ```
    pub async fn cancel_order(&self, id: OrderId) -> Result<()> {
        self.send(
            Method::DELETE,
            self.url(&format!("/orders/{}", id)),
            NO_QUERY,
            None,
        )
        .await
        .map(drop)
    }

    /// Fetch a single order by its Alpaca order ID (`GET /orders/{id}`).
    ///
    /// Returns the current state of the order including fill details.
    pub async fn get_order(&self, id: OrderId) -> Result<Order> {
        self.fetch(
            Method::GET,
            self.url(&format!("/orders/{}", id)),
            NO_QUERY,
            None,
        )
        .await
    }

    /// Fetch a single order by the ID the client gave it
    /// (`GET /orders:by_client_order_id`).
    ///
    /// Use it after [`submit_order`](Self::submit_order) fails with
    /// [`Error::Timeout`] or [`Error::Network`] to find out whether the order
    /// was accepted.
    ///
    /// # Errors
    ///
    /// [`Error::Api`] with status 404 when there is no such order. Soon after a
    /// failed submission that does not prove there never will be one: the
    /// request may still be in progress.
    pub async fn get_order_by_client_order_id(&self, client_order_id: &str) -> Result<Order> {
        self.fetch(
            Method::GET,
            self.url("/orders:by_client_order_id"),
            &[("client_order_id", client_order_id)],
            None,
        )
        .await
    }

    /// Fetch the current market clock (`GET /clock`).
    ///
    /// Returns whether the market is open and the next open/close times.
    pub async fn get_clock(&self) -> Result<MarketClock> {
        self.fetch(Method::GET, self.url("/clock"), NO_QUERY, None)
            .await
    }

    /// Fetch the trading days from `start` to `end` inclusive, oldest first
    /// (`GET /calendar`). Both are `YYYY-MM-DD`.
    ///
    /// Weekends and holidays are left out, so the list is empty when the range
    /// has no trading day. It is also empty for dates outside the calendar
    /// Alpaca publishes, which does not show that the market is shut then.
    ///
    /// Alpaca ignores a blank `start` or `end`, leaving that side unbounded.
    ///
    /// # Errors
    ///
    /// [`Error::Api`] with status 400 if Alpaca cannot read a date, or if `end`
    /// is before `start`.
    pub async fn get_calendar(&self, start: &str, end: &str) -> Result<Vec<CalendarDay>> {
        self.fetch_or_default(
            Method::GET,
            self.url("/calendar"),
            &[("start", start), ("end", end)],
        )
        .await
    }

    /// List all watchlists for the account (`GET /watchlists`).
    ///
    /// Returns summaries (id + name only). Use [`get_watchlist`] to fetch full asset lists.
    ///
    /// [`get_watchlist`]: AlpacaClient::get_watchlist
    pub async fn list_watchlists(&self) -> Result<Vec<WatchlistSummary>> {
        self.fetch_or_default(Method::GET, self.url("/watchlists"), NO_QUERY)
            .await
    }

    /// Fetch a watchlist including its full asset list (`GET /watchlists/{id}`).
    pub async fn get_watchlist(&self, id: WatchlistId) -> Result<Watchlist> {
        self.fetch(
            Method::GET,
            self.url(&format!("/watchlists/{}", id)),
            NO_QUERY,
            None,
        )
        .await
    }

    /// Add a symbol to a watchlist (`POST /watchlists/{id}`).
    ///
    /// Returns the updated [`Watchlist`] with the new symbol included.
    pub async fn add_to_watchlist(&self, id: WatchlistId, symbol: &str) -> Result<Watchlist> {
        let body = serde_json::json!({ "symbol": symbol });
        self.fetch(
            Method::POST,
            self.url(&format!("/watchlists/{}", id)),
            NO_QUERY,
            Some(&body),
        )
        .await
    }

    /// Remove a symbol from a watchlist (`DELETE /watchlists/{id}/{symbol}`).
    ///
    /// Returns the updated [`Watchlist`] with the symbol removed.
    pub async fn remove_from_watchlist(&self, id: WatchlistId, symbol: &str) -> Result<Watchlist> {
        self.fetch(
            Method::DELETE,
            self.url(&format!("/watchlists/{}/{}", id, symbol)),
            NO_QUERY,
            None,
        )
        .await
    }

    /// Fetch a single asset by symbol or asset ID (`GET /assets/{symbol_or_id}`).
    ///
    /// Returns full asset details including tradability and fractionability flags.
    pub async fn get_asset(&self, symbol: &str) -> Result<Asset> {
        self.fetch(
            Method::GET,
            self.url(&format!("/assets/{}", symbol)),
            NO_QUERY,
            None,
        )
        .await
    }

    /// List the assets that match the filters (`GET /assets`).
    ///
    /// `status` is `"active"` or `"inactive"`, and `asset_class` is
    /// `"us_equity"` or `"crypto"`. `None` sends no filter, which lists both
    /// statuses and both classes: Alpaca documents `us_equity` as the default
    /// class, but its response includes crypto too.
    ///
    /// A value Alpaca does not recognise gives an empty list, not an error, and
    /// a blank one is ignored. Inactive assets can have an empty `name`.
    ///
    /// The endpoint is not paginated, so one call returns every match, which for
    /// US equities is tens of thousands of records. Fetch the list once and
    /// cache it rather than calling this for each search.
    ///
    /// The request timeout in [`Timeouts`] covers the whole download; raise it
    /// with [`AlpacaClient::with_timeouts`] on a slow connection.
    pub async fn list_assets(
        &self,
        status: Option<&str>,
        asset_class: Option<&str>,
    ) -> Result<Vec<Asset>> {
        self.fetch_or_default(
            Method::GET,
            self.url("/assets"),
            &[("status", status), ("asset_class", asset_class)],
        )
        .await
    }

    /// Replace the entire contents of a watchlist (`PUT /watchlists/{id}`).
    ///
    /// All existing symbols are replaced with `symbols`. To rename the watchlist
    /// at the same time, pass `name`; pass `None` to keep the existing name.
    ///
    /// Returns the updated [`Watchlist`].
    pub async fn replace_watchlist(
        &self,
        id: WatchlistId,
        name: Option<&str>,
        symbols: &[&str],
    ) -> Result<Watchlist> {
        let mut body = serde_json::json!({ "symbols": symbols });
        if let Some(n) = name {
            body["name"] = serde_json::Value::String(n.to_owned());
        }
        self.fetch(
            Method::PUT,
            self.url(&format!("/watchlists/{}", id)),
            NO_QUERY,
            Some(&body),
        )
        .await
    }

    /// Look up a watchlist by name (`GET /watchlists:by_name?name={name}`).
    ///
    /// Useful when only the human-readable name is known and the UUID is not
    /// cached locally. Returns the full [`Watchlist`] including its assets.
    pub async fn get_watchlist_by_name(&self, name: &str) -> Result<Watchlist> {
        self.fetch(
            Method::GET,
            self.url("/watchlists:by_name"),
            &[("name", name)],
            None,
        )
        .await
    }

    /// Fetch portfolio equity history (`GET /account/portfolio/history`).
    ///
    /// `period` and `timeframe` map directly to the Alpaca API query parameters.
    /// Typical combinations:
    /// - `("1D",  "1Min")` — intraday 1-minute bars (default)
    /// - `("1W",  "1H")`  — past week, hourly bars
    /// - `("1M",  "1D")`  — past month, daily bars
    /// - `("YTD", "1D")`  — year-to-date, daily bars
    pub async fn get_portfolio_history(
        &self,
        period: &str,
        timeframe: &str,
    ) -> Result<PortfolioHistory> {
        self.fetch(
            Method::GET,
            self.url("/account/portfolio/history"),
            &[("timeframe", timeframe), ("period", period)],
            None,
        )
        .await
    }

    /// Fetch latest market snapshots for multiple symbols from the data API
    /// (`GET /v2/stocks/snapshots?symbols=...&feed=iex`).
    ///
    /// Returns a map of symbol → [`Snapshot`] with daily bar data (volume) and
    /// the previous day's bar (previous close for Change% computation).
    /// Returns an empty map if `symbols` is empty.
    pub async fn get_snapshots(&self, symbols: &[String]) -> Result<HashMap<String, Snapshot>> {
        if symbols.is_empty() {
            return Ok(HashMap::new());
        }
        let mut params = vec![("symbols", symbols.join(","))];
        self.add_feed(&mut params);
        self.fetch_or_default(Method::GET, self.data_url("/stocks/snapshots"), &params)
            .await
    }

    /// URL of the news endpoint, which lives under `/v1beta1` rather than `/v2`.
    ///
    /// Mirrors [`Self::data_url`]: production uses `data.alpaca.markets`, local
    /// test servers fall back to the configured base URL.
    fn news_url(&self) -> String {
        if self.config.base_url.contains("alpaca.markets") {
            "https://data.alpaca.markets/v1beta1/news".to_string()
        } else {
            format!("{}/v1beta1/news", self.config.base_url)
        }
    }

    /// Fetch the most recent news articles for `symbol`
    /// (`GET /v1beta1/news?symbols=...&limit=...`), newest first.
    pub async fn get_news(&self, symbol: &str, limit: u32) -> Result<Vec<NewsArticle>> {
        let limit = limit.to_string();
        let resp: NewsResponse = self
            .fetch(
                Method::GET,
                self.news_url(),
                &[("symbols", symbol), ("limit", limit.as_str())],
                None,
            )
            .await?;
        Ok(resp.news)
    }

    /// Fetch intraday 1-minute bars for a single symbol from the data API.
    ///
    /// Returns every bar for the current UTC calendar date on the configured
    /// feed, oldest first, following `next_page_token` until the API has no
    /// more. Pre-market and after-hours bars are included, so an active symbol
    /// exceeds a single page. The caller converts the raw bars to
    /// sparkline-ready `u64` cent values.
    pub async fn get_intraday_bars(&self, symbol: &str) -> Result<Vec<MinuteBar>> {
        use chrono::Utc;
        let today = Utc::now().format("%Y-%m-%d").to_string();
        let mut all_bars: Vec<MinuteBar> = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut params: Vec<(&'static str, String)> = vec![
                ("timeframe", "1Min".to_string()),
                ("start", today.clone()),
                ("limit", "1000".to_string()),
            ];
            self.add_feed(&mut params);
            if let Some(ref token) = page_token {
                params.push(("page_token", token.clone()));
            }
            let resp: BarsResponse = self
                .fetch(
                    Method::GET,
                    self.data_url(&format!("/stocks/{symbol}/bars")),
                    &params,
                    None,
                )
                .await?;
            all_bars.extend(resp.bars);
            match resp.next_page_token {
                Some(token) => page_token = Some(token),
                None => break,
            }
        }
        Ok(all_bars)
    }

    /// Fetch OHLCV bars for `symbol` between `start` and `end` (RFC-3339 strings)
    /// at the given `timeframe` (e.g. `"1Min"`, `"5Min"`, `"1Hour"`, `"1Day"`).
    ///
    /// Handles pagination automatically and returns all bars in chronological order.
    ///
    /// Prices are unadjusted, so a series jumps at a stock split; see
    /// [`get_historical_bars_adjusted`](Self::get_historical_bars_adjusted).
    pub async fn get_historical_bars(
        &self,
        symbol: &str,
        timeframe: &str,
        start: &str,
        end: &str,
    ) -> Result<Vec<HistoricalBar>> {
        self.get_historical_bars_adjusted(symbol, timeframe, start, end, &[])
            .await
    }

    /// [`get_historical_bars`](Self::get_historical_bars), adjusted for the
    /// corporate actions in `adjustments`.
    ///
    /// Several can be combined, such as `[Adjustment::Split,
    /// Adjustment::Dividend]`. Pass [`Adjustment::All`] or [`Adjustment::Raw`]
    /// on its own: Alpaca does not document them combined with others. An empty
    /// slice leaves the bars unadjusted.
    pub async fn get_historical_bars_adjusted(
        &self,
        symbol: &str,
        timeframe: &str,
        start: &str,
        end: &str,
        adjustments: &[Adjustment],
    ) -> Result<Vec<HistoricalBar>> {
        let adjustment = adjustments
            .iter()
            .map(Adjustment::as_str)
            .collect::<Vec<_>>()
            .join(",");
        let mut all_bars: Vec<HistoricalBar> = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut params: Vec<(&'static str, String)> = vec![
                ("timeframe", timeframe.to_string()),
                ("start", start.to_string()),
                ("end", end.to_string()),
                ("limit", "1000".to_string()),
            ];
            if !adjustment.is_empty() {
                params.push(("adjustment", adjustment.clone()));
            }
            self.add_feed(&mut params);
            if let Some(ref token) = page_token {
                params.push(("page_token", token.clone()));
            }
            let resp: HistoricalBarsResponse = self
                .fetch(
                    Method::GET,
                    self.data_url(&format!("/stocks/{symbol}/bars")),
                    &params,
                    None,
                )
                .await?;
            all_bars.extend(resp.bars);
            match resp.next_page_token {
                Some(token) => page_token = Some(token),
                None => break,
            }
        }
        Ok(all_bars)
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AlpacaConfig, AlpacaEnv};
    use crate::types::{OrderId, WatchlistId};
    use rust_decimal_macros::dec;
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn paper_config(base_url: String) -> AlpacaConfig {
        AlpacaConfig {
            base_url,
            key: "PKTEST".into(),
            secret: "secret".into(),
            env: AlpacaEnv::Paper,
            dry_run: false,
            data_feed: Default::default(),
        }
    }

    fn live_config(base_url: String) -> AlpacaConfig {
        AlpacaConfig {
            base_url,
            key: "AKTEST".into(),
            secret: "secret".into(),
            env: AlpacaEnv::Live,
            dry_run: false,
            data_feed: Default::default(),
        }
    }

    // ── Unit tests ────────────────────────────────────────────────────────────

    #[test]
    fn is_paper_true_for_paper_env() {
        let client = AlpacaClient::new(paper_config("http://localhost".into()));
        assert!(client.is_paper());
    }

    #[test]
    fn is_paper_false_for_live_env() {
        let client = AlpacaClient::new(live_config("http://localhost".into()));
        assert!(!client.is_paper());
    }

    #[test]
    fn is_dry_run_false_by_default() {
        let client = AlpacaClient::new(paper_config("http://localhost".into()));
        assert!(!client.is_dry_run());
    }

    #[test]
    fn is_dry_run_true_when_set() {
        let config = AlpacaConfig {
            base_url: "http://localhost".into(),
            key: "k".into(),
            secret: "s".into(),
            env: AlpacaEnv::Paper,
            dry_run: true,
            data_feed: Default::default(),
        };
        let client = AlpacaClient::new(config);
        assert!(client.is_dry_run());
    }

    #[test]
    fn data_url_uses_data_alpaca_markets_for_production() {
        let config = AlpacaConfig {
            base_url: "https://paper-api.alpaca.markets".into(),
            key: "k".into(),
            secret: "s".into(),
            env: AlpacaEnv::Paper,
            dry_run: false,
            data_feed: Default::default(),
        };
        let client = AlpacaClient::new(config);
        assert_eq!(
            client.data_url("/stocks/snapshots"),
            "https://data.alpaca.markets/v2/stocks/snapshots"
        );
    }

    #[test]
    fn data_url_uses_base_url_for_non_production() {
        let client = AlpacaClient::new(paper_config("http://localhost:9999".into()));
        assert_eq!(
            client.data_url("/stocks/snapshots"),
            "http://localhost:9999/stocks/snapshots"
        );
    }

    #[tokio::test]
    async fn get_snapshots_returns_empty_map_without_request_when_no_symbols() {
        // No mock server — any HTTP would panic/fail; proves no request is made.
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        let result = client.get_snapshots(&[]).await.unwrap();
        assert!(result.is_empty());
    }

    // ── HTTP integration tests ────────────────────────────────────────────────

    #[tokio::test]
    async fn get_account_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "100000", "buying_power": "200000",
                "cash": "50000", "long_market_value": "50000",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let acct = client.get_account().await.unwrap();
        assert_eq!(acct.status, "ACTIVE");
        assert_eq!(acct.equity, dec!(100000));
    }

    #[tokio::test]
    async fn get_account_returns_error_on_bad_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::Decode { endpoint, .. } if endpoint == "GET /account"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn get_account_returns_error_on_unauthorized() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(
                ResponseTemplate::new(401).set_body_json(json!({"message": "forbidden."})),
            )
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::Auth { status: 401, message } if message == "forbidden."),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn get_positions_parses_empty_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let positions = client.get_positions().await.unwrap();
        assert!(positions.is_empty());
    }

    #[tokio::test]
    async fn get_orders_parses_empty_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let orders = client.get_orders("open").await.unwrap();
        assert!(orders.is_empty());
    }

    #[tokio::test]
    async fn submit_order_sends_post_and_parses_response() {
        use crate::types::OrderRequest;
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("ord-1"), "symbol": "AAPL", "side": "buy",
                "order_type": "market", "status": "accepted",
                "filled_qty": "0", "time_in_force": "day"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let req = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(1)),
            notional: None,
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            limit_price: None,
            ..Default::default()
        };
        let order = client.submit_order(&req).await.unwrap();
        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "accepted");
    }

    #[tokio::test]
    async fn cancel_order_succeeds_on_204() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/orders/{}",
                crate::types::fixture_uuid("order-abc")
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        client
            .cancel_order(OrderId::from_name("order-abc"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn get_order_returns_order_with_fill_details() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/orders/{}",
                crate::types::fixture_uuid("ord-fill-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("ord-fill-1"),
                "symbol": "AAPL",
                "side": "buy",
                "order_type": "limit",
                "status": "filled",
                "filled_qty": "10",
                "filled_avg_price": "185.50",
                "filled_at": "2024-01-02T14:30:00Z",
                "time_in_force": "day"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let order = client
            .get_order(OrderId::from_name("ord-fill-1"))
            .await
            .unwrap();

        assert_eq!(order.id, OrderId::from_name("ord-fill-1"));
        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "filled");
        assert_eq!(order.filled_qty, dec!(10));
        assert_eq!(order.filled_avg_price, Some(dec!(185.50)));
        assert_eq!(order.filled_at.as_deref(), Some("2024-01-02T14:30:00Z"));
    }

    #[tokio::test]
    async fn get_order_hits_correct_path() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/orders/{}",
                crate::types::fixture_uuid("specific-order-id")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("specific-order-id"),
                "symbol": "TSLA",
                "side": "sell",
                "order_type": "market",
                "status": "accepted",
                "filled_qty": "0",
                "time_in_force": "day"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let order = client
            .get_order(OrderId::from_name("specific-order-id"))
            .await
            .unwrap();
        assert_eq!(order.id, OrderId::from_name("specific-order-id"));
    }

    #[tokio::test]
    async fn get_order_returns_error_on_bad_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/orders/{}",
                crate::types::fixture_uuid("ord-bad")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client
            .get_order(OrderId::from_name("ord-bad"))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Decode { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn get_order_returns_error_on_request_failure() {
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        let err = client
            .get_order(OrderId::from_name("ord-x"))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[tokio::test]
    async fn get_clock_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": true,
                "next_open": "2026-05-13T13:30:00Z",
                "next_close": "2026-05-12T20:00:00Z",
                "timestamp": "2026-05-12T15:00:00Z"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let clock = client.get_clock().await.unwrap();
        assert!(clock.is_open);
    }

    #[tokio::test]
    async fn list_watchlists_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-1"), "name": "My List"}
            ])))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let lists = client.list_watchlists().await.unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].name, "My List");
    }

    #[tokio::test]
    async fn get_watchlist_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-1"), "name": "My List", "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .get_watchlist(WatchlistId::from_name("wl-1"))
            .await
            .unwrap();
        assert_eq!(wl.name, "My List");
        assert!(wl.assets.is_empty());
    }

    #[tokio::test]
    async fn add_to_watchlist_returns_updated_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-1"), "name": "My List",
                "assets": [{
                    "id": crate::types::fixture_uuid("a-1"), "symbol": "AAPL", "name": "Apple Inc.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": true, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .add_to_watchlist(WatchlistId::from_name("wl-1"), "AAPL")
            .await
            .unwrap();
        assert_eq!(wl.assets.len(), 1);
        assert_eq!(wl.assets[0].symbol, "AAPL");
    }

    #[tokio::test]
    async fn remove_from_watchlist_returns_updated_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/watchlists/{}/AAPL",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-1"), "name": "My List", "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .remove_from_watchlist(WatchlistId::from_name("wl-1"), "AAPL")
            .await
            .unwrap();
        assert!(wl.assets.is_empty());
    }

    #[tokio::test]
    async fn get_asset_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/assets/AAPL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("asset-1"), "symbol": "AAPL", "name": "Apple Inc.",
                "exchange": "NASDAQ", "class": "us_equity",
                "tradable": true, "shortable": true, "fractionable": true,
                "easy_to_borrow": true
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let asset = client.get_asset("AAPL").await.unwrap();
        assert_eq!(asset.symbol, "AAPL");
        assert_eq!(asset.name, "Apple Inc.");
        assert!(asset.tradable);
        assert!(asset.fractionable);
    }

    #[tokio::test]
    async fn get_asset_500_returns_err() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/assets/UNKNOWN"))
            .respond_with(ResponseTemplate::new(500).set_body_string("server error"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let result = client.get_asset("UNKNOWN").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn replace_watchlist_puts_symbols_and_returns_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-1"), "name": "My List",
                "assets": [{
                    "id": crate::types::fixture_uuid("a-1"), "symbol": "TSLA", "name": "Tesla Inc.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": false, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .replace_watchlist(WatchlistId::from_name("wl-1"), None, &["TSLA"])
            .await
            .unwrap();
        assert_eq!(wl.assets.len(), 1);
        assert_eq!(wl.assets[0].symbol, "TSLA");
    }

    #[tokio::test]
    async fn replace_watchlist_with_name_sends_name_field() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-1"), "name": "Renamed",
                "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .replace_watchlist(WatchlistId::from_name("wl-1"), Some("Renamed"), &[])
            .await
            .unwrap();
        assert_eq!(wl.name, "Renamed");
        assert!(wl.assets.is_empty());
    }

    #[tokio::test]
    async fn get_watchlist_by_name_returns_full_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/watchlists:by_name"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-42"), "name": "Tech Stocks",
                "assets": [{
                    "id": crate::types::fixture_uuid("a-2"), "symbol": "MSFT", "name": "Microsoft Corp.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": true, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client.get_watchlist_by_name("Tech Stocks").await.unwrap();
        assert_eq!(wl.id, WatchlistId::from_name("wl-42"));
        assert_eq!(wl.name, "Tech Stocks");
        assert_eq!(wl.assets.len(), 1);
        assert_eq!(wl.assets[0].symbol, "MSFT");
    }

    #[tokio::test]
    async fn get_watchlist_by_name_not_found_returns_err() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/watchlists:by_name"))
            .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let result = client.get_watchlist_by_name("Nonexistent").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn get_portfolio_history_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "equity": [100000.0, 100100.0, null],
                "timestamp": [1000, 2000, 3000],
                "base_value": 100000.0
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let history = client.get_portfolio_history("1D", "1Min").await.unwrap();
        assert_eq!(history.equity.len(), 3);
        assert_eq!(history.equity[0], Some(100000.0));
        assert_eq!(history.equity[2], None);
    }

    #[tokio::test]
    async fn get_snapshots_with_symbols_calls_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/snapshots"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let result = client.get_snapshots(&["AAPL".to_string()]).await.unwrap();
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn get_intraday_bars_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [{"c": 195.5}],
                "symbol": "AAPL",
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client.get_intraday_bars("AAPL").await.unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].c, 195.5);
    }

    fn minute_bars(closes: std::ops::RangeInclusive<u32>) -> Vec<serde_json::Value> {
        closes.map(|c| json!({"c": c as f64})).collect()
    }

    #[tokio::test]
    async fn get_intraday_bars_follows_next_page_token_and_keeps_order() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": minute_bars(1..=3),
                "next_page_token": "p2",
                "symbol": "AAPL"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("page_token", "p2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": minute_bars(4..=5),
                "next_page_token": "p3",
                "symbol": "AAPL"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("page_token", "p3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": minute_bars(6..=6),
                "next_page_token": null,
                "symbol": "AAPL"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let closes: Vec<f64> = client
            .get_intraday_bars("AAPL")
            .await
            .unwrap()
            .iter()
            .map(|b| b.c)
            .collect();
        assert_eq!(closes, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }

    #[tokio::test]
    async fn get_intraday_bars_single_page_makes_one_request() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("timeframe", "1Min"))
            .and(wiremock::matchers::query_param("feed", "iex"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": minute_bars(1..=2),
                "next_page_token": null
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        assert_eq!(client.get_intraday_bars("AAPL").await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn get_intraday_bars_asks_for_a_page_larger_than_the_old_400_cap() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("limit", "1000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"bars": []})))
            .expect(1)
            .mount(&server)
            .await;
        let client = AlpacaClient::new(paper_config(server.uri()));
        client.get_intraday_bars("AAPL").await.unwrap();
    }

    #[tokio::test]
    async fn get_intraday_bars_fails_when_a_later_page_fails() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": minute_bars(1..=2),
                "next_page_token": "p2"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("page_token", "p2"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        // A silently shortened series is the bug being fixed; fail loudly instead.
        assert!(client.get_intraday_bars("AAPL").await.is_err());
    }

    #[tokio::test]
    async fn get_intraday_bars_treats_null_bars_as_empty() {
        let server = MockServer::start().await;
        // Exactly what the data API answers before the first IEX print of the day.
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": null,
                "next_page_token": null,
                "symbol": "AAPL"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client.get_intraday_bars("AAPL").await.unwrap();
        assert!(bars.is_empty());
    }

    #[tokio::test]
    async fn get_intraday_bars_still_fails_on_a_malformed_body() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_intraday_bars("AAPL").await.unwrap_err();
        assert!(matches!(err, Error::Decode { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn get_historical_bars_treats_null_bars_as_an_empty_range() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": null,
                "next_page_token": null,
                "symbol": "AAPL"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("AAPL", "1Day", "2030-01-02", "2030-01-03")
            .await
            .unwrap();
        assert!(bars.is_empty());
    }

    #[tokio::test]
    async fn get_historical_bars_keeps_paging_past_a_null_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": null,
                "next_page_token": "t2"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param("page_token", "t2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [historical_bar_json("2024-01-02T09:30:00Z", 185.0)],
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap();
        assert_eq!(bars.len(), 1);
    }

    fn historical_bar_json(timestamp: &str, close: f64) -> serde_json::Value {
        json!({
            "t": timestamp,
            "o": close - 1.0,
            "h": close + 2.0,
            "l": close - 2.0,
            "c": close,
            "v": 100000.0,
            "vw": close + 0.5,
            "n": 500u64
        })
    }

    // ── asset list ────────────────────────────────────────────────────────

    fn asset_record(symbol: &str, exchange: &str) -> serde_json::Value {
        json!({
            "id": crate::types::fixture_uuid(symbol), "symbol": symbol,
            "name": format!("{symbol} Inc."), "exchange": exchange,
            "class": "us_equity", "status": "active",
            "tradable": true, "shortable": false, "fractionable": false,
            "easy_to_borrow": false, "attributes": []
        })
    }

    /// Call `list_assets` against a server answering `body`, and return the
    /// assets with the query string that was sent.
    async fn assets(
        status: Option<&str>,
        asset_class: Option<&str>,
        body: serde_json::Value,
    ) -> (Vec<Asset>, Option<String>) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/assets"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let assets = AlpacaClient::new(paper_config(server.uri()))
            .list_assets(status, asset_class)
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        (assets, requests[0].url.query().map(str::to_owned))
    }

    #[tokio::test]
    async fn list_assets_sends_only_the_filters_given() {
        for (status, asset_class, query) in [
            (None, None, None),
            (Some("active"), None, Some("status=active")),
            (None, Some("crypto"), Some("asset_class=crypto")),
            (
                Some("active"),
                Some("us_equity"),
                Some("status=active&asset_class=us_equity"),
            ),
        ] {
            let (_, sent) = assets(status, asset_class, json!([])).await;
            assert_eq!(sent.as_deref().filter(|q| !q.is_empty()), query);
        }
    }

    #[tokio::test]
    async fn list_assets_parses_every_record() {
        let body = json!([asset_record("AAPL", "NASDAQ"), asset_record("XYZ", "")]);

        let (assets, _) = assets(Some("active"), None, body).await;

        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].symbol, "AAPL");
        assert_eq!(assets[1].exchange, "");
    }

    #[tokio::test]
    async fn list_assets_parses_an_empty_list() {
        for body in [json!([]), json!(null)] {
            assert!(assets(None, None, body).await.0.is_empty());
        }
    }

    #[tokio::test]
    async fn list_assets_reports_an_error_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/assets"))
            .respond_with(
                ResponseTemplate::new(403).set_body_json(json!({"message": "forbidden."})),
            )
            .mount(&server)
            .await;

        let err = AlpacaClient::new(paper_config(server.uri()))
            .list_assets(Some("active"), None)
            .await
            .unwrap_err();

        assert!(matches!(err, Error::Api { status: 403, .. }), "{err:?}");
    }

    // ── market calendar ───────────────────────────────────────────────────

    fn calendar_day(date: &str, close: &str, session_close: &str) -> serde_json::Value {
        json!({
            "date": date, "open": "09:30", "close": close,
            "session_open": "0400", "session_close": session_close,
            "settlement_date": "2024-12-02"
        })
    }

    async fn calendar(start: &str, end: &str, body: serde_json::Value) -> Vec<CalendarDay> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/calendar"))
            .and(wiremock::matchers::query_param("start", start))
            .and(wiremock::matchers::query_param("end", end))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        AlpacaClient::new(paper_config(server.uri()))
            .get_calendar(start, end)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn get_calendar_parses_a_normal_day_and_a_half_day() {
        let body = json!([
            calendar_day("2024-11-27", "16:00", "2000"),
            calendar_day("2024-11-29", "13:00", "1700"),
        ]);

        let days = calendar("2024-11-27", "2024-11-29", body).await;

        assert_eq!(days.len(), 2);
        assert_eq!(
            (days[0].date.as_str(), days[0].close.as_str()),
            ("2024-11-27", "16:00")
        );
        assert_eq!(
            days[1],
            CalendarDay {
                date: "2024-11-29".into(),
                open: "09:30".into(),
                close: "13:00".into(),
                session_open: "0400".into(),
                session_close: "1700".into(),
                settlement_date: "2024-12-02".into(),
            }
        );
    }

    #[tokio::test]
    async fn get_calendar_parses_a_range_without_a_trading_day() {
        for body in [json!([]), serde_json::Value::Null] {
            assert!(calendar("2024-12-25", "2024-12-25", body).await.is_empty());
        }
    }

    // ── bar adjustment ────────────────────────────────────────────────────

    #[test]
    fn adjustments_use_alpacas_spellings() {
        let all = [
            Adjustment::Raw,
            Adjustment::Split,
            Adjustment::Dividend,
            Adjustment::SpinOff,
            Adjustment::All,
        ];
        assert_eq!(
            all.map(|a| a.as_str()),
            ["raw", "split", "dividend", "spin-off", "all"]
        );
    }

    /// The `adjustment` parameter of every request the server received.
    async fn adjustments_sent(server: &MockServer) -> Vec<Option<String>> {
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .map(|r| {
                r.url
                    .query_pairs()
                    .find(|(k, _)| k == "adjustment")
                    .map(|(_, v)| v.into_owned())
            })
            .collect()
    }

    async fn bars_server() -> (MockServer, AlpacaClient) {
        let server = MockServer::start().await;
        // A first page with a token, then a last page.
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"bars": [], "next_page_token": "more"})),
            )
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"bars": []})))
            .mount(&server)
            .await;
        let client = AlpacaClient::new(paper_config(server.uri()));
        (server, client)
    }

    #[tokio::test]
    async fn adjusted_bars_send_the_combined_value_on_every_page() {
        let (server, client) = bars_server().await;
        client
            .get_historical_bars_adjusted(
                "AAPL",
                "1Day",
                "2024-01-02",
                "2024-01-03",
                &[Adjustment::Split, Adjustment::Dividend],
            )
            .await
            .unwrap();

        let expected = Some("split,dividend".to_string());
        assert_eq!(
            adjustments_sent(&server).await,
            [expected.clone(), expected]
        );
    }

    #[tokio::test]
    async fn unadjusted_bars_send_no_adjustment() {
        let (server, client) = bars_server().await;
        client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap();

        assert_eq!(adjustments_sent(&server).await, [None, None]);
    }

    #[tokio::test]
    async fn get_historical_bars_single_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [
                    historical_bar_json("2024-01-02T09:30:00Z", 185.0),
                    historical_bar_json("2024-01-03T09:30:00Z", 186.5),
                ],
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap();

        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].timestamp, "2024-01-02T09:30:00Z");
        assert_eq!(bars[0].close, 185.0);
        assert_eq!(bars[0].open, 184.0);
        assert_eq!(bars[0].high, 187.0);
        assert_eq!(bars[0].low, 183.0);
        assert_eq!(bars[0].volume, 100000.0);
        assert_eq!(bars[0].vwap, 185.5);
        assert_eq!(bars[0].trade_count, 500);
        assert_eq!(bars[1].timestamp, "2024-01-03T09:30:00Z");
        assert_eq!(bars[1].close, 186.5);
    }

    #[tokio::test]
    async fn get_historical_bars_paginates_until_no_token() {
        let server = MockServer::start().await;

        // First request (no page_token) returns one bar and a next_page_token.
        Mock::given(method("GET"))
            .and(path("/stocks/TSLA/bars"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [historical_bar_json("2024-01-02T09:30:00Z", 200.0)],
                "next_page_token": "page2token"
            })))
            .mount(&server)
            .await;

        // Second request (page_token=page2token) returns the last bar with null token.
        Mock::given(method("GET"))
            .and(path("/stocks/TSLA/bars"))
            .and(wiremock::matchers::query_param("page_token", "page2token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [historical_bar_json("2024-01-03T09:30:00Z", 205.0)],
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("TSLA", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap();

        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].close, 200.0);
        assert_eq!(bars[1].close, 205.0);
    }

    #[tokio::test]
    async fn get_historical_bars_returns_empty_when_no_bars() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [],
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("AAPL", "1Hour", "2024-01-02", "2024-01-02")
            .await
            .unwrap();

        assert!(bars.is_empty());
    }

    #[tokio::test]
    async fn get_historical_bars_returns_error_on_bad_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap_err();

        assert!(matches!(err, Error::Decode { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn get_historical_bars_returns_error_on_request_failure() {
        // Point the client at a port with nothing listening so send() fails.
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        let err = client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap_err();

        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[tokio::test]
    async fn get_historical_bars_sends_correct_query_params() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/MSFT/bars"))
            .and(wiremock::matchers::query_param("timeframe", "5Min"))
            .and(wiremock::matchers::query_param("start", "2024-03-01"))
            .and(wiremock::matchers::query_param("end", "2024-03-05"))
            .and(wiremock::matchers::query_param("feed", "iex"))
            .and(wiremock::matchers::query_param("limit", "1000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [historical_bar_json("2024-03-01T09:30:00Z", 400.0)],
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let bars = client
            .get_historical_bars("MSFT", "5Min", "2024-03-01", "2024-03-05")
            .await
            .unwrap();

        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].close, 400.0);
    }

    // ── Proxy support ─────────────────────────────────────────────────────────

    fn account_json() -> serde_json::Value {
        json!({
            "status": "ACTIVE", "equity": "100000", "buying_power": "200000",
            "cash": "50000", "long_market_value": "50000", "currency": "USD"
        })
    }

    async fn mock_account(server: &MockServer, api_path: &str) {
        Mock::given(method("GET"))
            .and(path(api_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(account_json()))
            .mount(server)
            .await;
    }

    fn http_proxy(url: String) -> ProxySection {
        ProxySection {
            http: Some(url),
            ..Default::default()
        }
    }

    #[test]
    fn proxy_from_prefs_none_when_unset_or_blank() {
        assert!(proxy_from_prefs(&ProxySection::default())
            .unwrap()
            .is_none());
        let blank = ProxySection {
            http: Some("  ".into()),
            socks5: Some(String::new()),
            no_proxy: Some("localhost".into()),
        };
        assert!(proxy_from_prefs(&blank).unwrap().is_none());
    }

    #[test]
    fn proxy_from_prefs_accepts_http_and_socks5() {
        assert!(
            proxy_from_prefs(&http_proxy("http://proxy.corp.com:8080".into()))
                .unwrap()
                .is_some()
        );
        let socks = ProxySection {
            socks5: Some("socks5://proxy.corp.com:1080".into()),
            no_proxy: Some("localhost,127.0.0.1".into()),
            ..Default::default()
        };
        assert!(proxy_from_prefs(&socks).unwrap().is_some());
    }

    #[test]
    fn proxy_from_prefs_rejects_invalid_url_without_leaking_it() {
        let bad = "://user:hunter2@";
        let err = proxy_from_prefs(&http_proxy(bad.into())).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("invalid proxy URL"), "{msg}");
        assert!(!msg.contains("hunter2"), "credentials leaked: {msg}");
    }

    #[test]
    fn with_proxy_errors_on_invalid_url() {
        let cfg = paper_config("http://alpaca.test/v2".into());
        assert!(AlpacaClient::with_proxy(cfg, &http_proxy("://".into())).is_err());
    }

    #[tokio::test]
    async fn with_proxy_default_prefs_connect_directly() {
        let target = MockServer::start().await;
        mock_account(&target, "/account").await;
        let client =
            AlpacaClient::with_proxy(paper_config(target.uri()), &ProxySection::default()).unwrap();
        assert_eq!(client.get_account().await.unwrap().status, "ACTIVE");
    }

    #[tokio::test]
    async fn with_proxy_routes_rest_through_http_proxy() {
        let proxy = MockServer::start().await;
        mock_account(&proxy, "/v2/account").await;
        // The target host does not exist: the call can only succeed via the proxy.
        let cfg = paper_config("http://alpaca.invalid/v2".into());
        let client = AlpacaClient::with_proxy(cfg, &http_proxy(proxy.uri())).unwrap();
        assert_eq!(client.get_account().await.unwrap().status, "ACTIVE");
        assert_eq!(proxy.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn with_proxy_no_proxy_list_bypasses_the_proxy() {
        let proxy = MockServer::start().await;
        mock_account(&proxy, "/account").await;
        let target = MockServer::start().await;
        mock_account(&target, "/account").await;

        // Without no_proxy the request goes via the proxy...
        let via_proxy =
            AlpacaClient::with_proxy(paper_config(target.uri()), &http_proxy(proxy.uri())).unwrap();
        via_proxy.get_account().await.unwrap();
        assert_eq!(proxy.received_requests().await.unwrap().len(), 1);
        assert_eq!(target.received_requests().await.unwrap().len(), 0);

        // ...and with the host listed it goes straight to the target.
        let prefs = ProxySection {
            http: Some(proxy.uri()),
            no_proxy: Some("127.0.0.1".into()),
            ..Default::default()
        };
        let direct = AlpacaClient::with_proxy(paper_config(target.uri()), &prefs).unwrap();
        direct.get_account().await.unwrap();
        assert_eq!(proxy.received_requests().await.unwrap().len(), 1);
        assert_eq!(target.received_requests().await.unwrap().len(), 1);
    }

    /// Minimal SOCKS5 server: no-auth handshake, records the requested target
    /// port, then answers the tunnelled HTTP request with `body` as JSON.
    async fn spawn_socks5_stub(
        body: String,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<u16>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut hdr = [0u8; 2];
            s.read_exact(&mut hdr).await.unwrap();
            let mut methods = vec![0u8; hdr[1] as usize];
            s.read_exact(&mut methods).await.unwrap();
            s.write_all(&[5, 0]).await.unwrap();

            let mut req = [0u8; 4];
            s.read_exact(&mut req).await.unwrap();
            assert_eq!(req[3], 1, "stub only supports IPv4 targets");
            let mut host = [0u8; 4];
            s.read_exact(&mut host).await.unwrap();
            let mut port = [0u8; 2];
            s.read_exact(&mut port).await.unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();

            let mut buf = vec![0u8; 4096];
            let _ = s.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            let _ = s.shutdown().await;
            u16::from_be_bytes(port)
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn with_proxy_routes_rest_through_socks5_proxy() {
        let (addr, requested_port) = spawn_socks5_stub(account_json().to_string()).await;
        let prefs = ProxySection {
            socks5: Some(format!("socks5://{addr}")),
            ..Default::default()
        };
        // Nothing listens on 4242: only the SOCKS5 tunnel can answer.
        let cfg = paper_config("http://127.0.0.1:4242".into());
        let client = AlpacaClient::with_proxy(cfg, &prefs).unwrap();
        assert_eq!(client.get_account().await.unwrap().status, "ACTIVE");
        assert_eq!(requested_port.await.unwrap(), 4242);
    }

    // ── get_closed_orders (pagination) ────────────────────────────────────────

    fn closed_order(id: &str, submitted_at: &str) -> serde_json::Value {
        json!({
            "id": crate::types::fixture_uuid(id), "symbol": "AAPL", "side": "buy", "order_type": "market",
            "status": "filled", "submitted_at": submitted_at,
            "filled_qty": "1", "filled_avg_price": "100", "time_in_force": "day"
        })
    }

    /// Mount one page: matched when `until` equals `until`, or is absent for `None`.
    async fn mount_closed_page(
        server: &MockServer,
        until: Option<&str>,
        body: Vec<serde_json::Value>,
    ) {
        let mock = Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param("status", "closed"))
            .and(wiremock::matchers::query_param("direction", "desc"))
            .and(wiremock::matchers::query_param("limit", "2"));
        let mock = match until {
            Some(u) => mock.and(wiremock::matchers::query_param("until", u)),
            None => mock.and(wiremock::matchers::query_param_is_missing("until")),
        };
        mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn get_closed_orders_follows_until_across_pages_past_a_single_page() {
        let server = MockServer::start().await;
        mount_closed_page(
            &server,
            None,
            vec![
                closed_order("o5", "2026-03-05T10:00:00Z"),
                closed_order("o4", "2026-03-04T10:00:00Z"),
            ],
        )
        .await;
        mount_closed_page(
            &server,
            Some("2026-03-04T10:00:00Z"),
            vec![
                closed_order("o3", "2026-03-03T10:00:00Z"),
                closed_order("o2", "2026-03-02T10:00:00Z"),
            ],
        )
        .await;
        // A short last page ends the walk.
        mount_closed_page(
            &server,
            Some("2026-03-02T10:00:00Z"),
            vec![closed_order("o1", "2026-03-01T10:00:00Z")],
        )
        .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, truncated) = client.get_closed_orders(2, 10).await.unwrap();
        let ids: Vec<_> = orders.iter().map(|o| o.id).collect();
        assert_eq!(ids, ["o5", "o4", "o3", "o2", "o1"].map(OrderId::from_name));
        assert!(!truncated);
    }

    #[tokio::test]
    async fn get_closed_orders_stops_at_the_page_cap_and_says_so() {
        let server = MockServer::start().await;
        mount_closed_page(
            &server,
            None,
            vec![
                closed_order("o4", "2026-03-04T10:00:00Z"),
                closed_order("o3", "2026-03-03T10:00:00Z"),
            ],
        )
        .await;
        mount_closed_page(
            &server,
            Some("2026-03-03T10:00:00Z"),
            vec![
                closed_order("o2", "2026-03-02T10:00:00Z"),
                closed_order("o1", "2026-03-01T10:00:00Z"),
            ],
        )
        .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, truncated) = client.get_closed_orders(2, 2).await.unwrap();
        assert_eq!(orders.len(), 4);
        assert!(truncated, "two full pages read, more may remain");
    }

    #[tokio::test]
    async fn get_closed_orders_with_no_orders_is_empty_and_not_truncated() {
        let server = MockServer::start().await;
        mount_closed_page(&server, None, vec![]).await;
        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, truncated) = client.get_closed_orders(2, 10).await.unwrap();
        assert!(orders.is_empty());
        assert!(!truncated);
    }

    #[tokio::test]
    async fn get_closed_orders_drops_orders_repeated_across_pages() {
        let server = MockServer::start().await;
        mount_closed_page(
            &server,
            None,
            vec![
                closed_order("o3", "2026-03-03T10:00:00Z"),
                closed_order("o2", "2026-03-02T10:00:00Z"),
            ],
        )
        .await;
        // The boundary order comes back again, alongside one new order.
        mount_closed_page(
            &server,
            Some("2026-03-02T10:00:00Z"),
            vec![
                closed_order("o2", "2026-03-02T10:00:00Z"),
                closed_order("o1", "2026-03-01T10:00:00Z"),
            ],
        )
        .await;
        mount_closed_page(&server, Some("2026-03-01T10:00:00Z"), vec![]).await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, _) = client.get_closed_orders(2, 10).await.unwrap();
        let ids: Vec<_> = orders.iter().map(|o| o.id).collect();
        assert_eq!(ids, ["o3", "o2", "o1"].map(OrderId::from_name));
    }

    // ── get_orders (pagination) ───────────────────────────────────────────

    /// Orders `first..first + count`, newest first, one second apart.
    fn order_run(first: usize, count: usize) -> Vec<serde_json::Value> {
        (first..first + count)
            .map(|i| closed_order(&format!("o{i}"), &run_time(i)))
            .collect()
    }

    fn run_time(i: usize) -> String {
        let secs = 3_000 - i;
        format!("2026-03-01T10:{:02}:{:02}Z", secs / 60, secs % 60)
    }

    /// Mount one `get_orders` page, matched on the `until` it is asked with.
    async fn mount_page(server: &MockServer, until: Option<String>, body: Vec<serde_json::Value>) {
        let mock = Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param("status", "open"))
            .and(wiremock::matchers::query_param("direction", "desc"))
            .and(wiremock::matchers::query_param("limit", "500"));
        let mock = match until {
            Some(u) => mock.and(wiremock::matchers::query_param("until", u)),
            None => mock.and(wiremock::matchers::query_param_is_missing("until")),
        };
        mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(server)
            .await;
    }

    /// `run_time(i)` plus the microsecond that makes the next page overlap.
    fn just_after_run_time(i: usize) -> String {
        run_time(i).replace('Z', ".000001Z")
    }

    #[tokio::test]
    async fn get_orders_reads_every_page() {
        let server = MockServer::start().await;
        mount_page(&server, None, order_run(0, 500)).await;
        // The overlap brings back the last order of the first page.
        mount_page(&server, Some(just_after_run_time(499)), order_run(499, 4)).await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let orders = client.get_orders("open").await.unwrap();

        let ids: Vec<_> = orders.iter().map(|o| o.id).collect();
        let expected: Vec<_> = (0..503)
            .map(|i| OrderId::from_name(&format!("o{i}")))
            .collect();
        assert_eq!(ids, expected);
    }

    #[tokio::test]
    async fn get_orders_keeps_orders_submitted_at_the_same_instant_across_pages() {
        let server = MockServer::start().await;
        mount_page(&server, None, order_run(0, 500)).await;
        // Submitted together with o499, but past the end of the first page.
        let mut second = order_run(499, 1);
        second.push(closed_order("twin", &run_time(499)));
        mount_page(&server, Some(just_after_run_time(499)), second).await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let orders = client.get_orders("open").await.unwrap();

        assert_eq!(orders.len(), 501);
        assert_eq!(orders[500].id, OrderId::from_name("twin"));
    }

    #[tokio::test]
    async fn get_orders_errors_rather_than_returning_part_of_the_list() {
        let server = MockServer::start().await;
        // The same full page whatever is asked: the end can never be reached.
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(order_run(0, 500)))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_orders("open").await.unwrap_err();

        assert!(matches!(err, Error::Incomplete { fetched: 500 }), "{err:?}");
        assert!(!err.is_transient());
        assert_eq!(err.status(), None);
        assert_eq!(
            err.to_string(),
            "incomplete list: could not read past 500 orders"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn get_orders_fails_when_a_later_page_fails() {
        let server = MockServer::start().await;
        mount_page(&server, None, order_run(0, 500)).await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param(
                "until",
                just_after_run_time(499),
            ))
            .respond_with(ResponseTemplate::new(422).set_body_json(json!({"message": "bad"})))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_orders("open").await.unwrap_err();

        assert_eq!(err.status(), Some(422));
    }

    #[tokio::test]
    async fn get_orders_for_symbols_filters_every_page() {
        let server = MockServer::start().await;
        let pages = [
            (None, order_run(0, 500)),
            (Some(just_after_run_time(499)), order_run(499, 4)),
        ];
        for (until, body) in pages {
            let mock = Mock::given(method("GET"))
                .and(path("/orders"))
                .and(wiremock::matchers::query_param("status", "all"))
                .and(wiremock::matchers::query_param("symbols", "AAPL,BTC/USD"));
            let mock = match until {
                Some(u) => mock.and(wiremock::matchers::query_param("until", u)),
                None => mock.and(wiremock::matchers::query_param_is_missing("until")),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
        }

        let client = AlpacaClient::new(paper_config(server.uri()));
        let symbols = [" AAPL".to_owned(), String::new(), "BTC/USD".to_owned()];
        let orders = client
            .get_orders_for_symbols("all", &symbols)
            .await
            .unwrap();

        assert_eq!(orders.len(), 503);
    }

    #[tokio::test]
    async fn get_orders_for_symbols_sends_nothing_without_a_symbol() {
        let server = MockServer::start().await;
        let client = AlpacaClient::new(paper_config(server.uri()));

        for symbols in [vec![], vec![String::new(), "  ".to_owned()]] {
            let orders = client
                .get_orders_for_symbols("all", &symbols)
                .await
                .unwrap();
            assert!(orders.is_empty());
        }

        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_orders_for_symbols_errors_rather_than_returning_part_of_the_list() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(order_run(0, 500)))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client
            .get_orders_for_symbols("all", &["AAPL".to_owned()])
            .await
            .unwrap_err();

        assert!(matches!(err, Error::Incomplete { fetched: 500 }), "{err:?}");
    }

    #[tokio::test]
    async fn get_orders_for_symbols_after_bounds_every_page() {
        let server = MockServer::start().await;
        let after = "2026-01-01T00:00:00Z";
        // The second page is short: the walk ends at the bound.
        let pages = [
            (None, order_run(0, 500)),
            (Some(just_after_run_time(499)), order_run(499, 4)),
        ];
        for (until, body) in pages {
            let mock = Mock::given(method("GET"))
                .and(path("/orders"))
                .and(wiremock::matchers::query_param("status", "all"))
                .and(wiremock::matchers::query_param("symbols", "AAPL"))
                .and(wiremock::matchers::query_param("after", after));
            let mock = match until {
                Some(u) => mock.and(wiremock::matchers::query_param("until", u)),
                None => mock.and(wiremock::matchers::query_param_is_missing("until")),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
        }

        let client = AlpacaClient::new(paper_config(server.uri()));
        let orders = client
            .get_orders_for_symbols_after("all", &["AAPL".to_owned()], after)
            .await
            .unwrap();

        assert_eq!(orders.len(), 503);
    }

    #[tokio::test]
    async fn get_orders_for_symbols_after_sends_nothing_without_a_symbol() {
        let server = MockServer::start().await;
        let client = AlpacaClient::new(paper_config(server.uri()));

        let orders = client
            .get_orders_for_symbols_after("all", &[], "2026-01-01T00:00:00Z")
            .await
            .unwrap();

        assert!(orders.is_empty());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn just_after_adds_a_microsecond_and_keeps_finer_digits() {
        assert_eq!(
            just_after("2026-03-01T10:00:00Z"),
            "2026-03-01T10:00:00.000001Z"
        );
        assert_eq!(
            just_after("2026-03-01T10:00:00.123456789Z"),
            "2026-03-01T10:00:00.123457789Z"
        );
        assert_eq!(just_after("not a time"), "not a time");
    }

    #[tokio::test]
    async fn get_closed_orders_gives_up_when_a_full_page_makes_no_progress() {
        let server = MockServer::start().await;
        // Every page is the same two orders: the cursor would never move.
        let page = vec![
            closed_order("o2", "2026-03-02T10:00:00Z"),
            closed_order("o1", "2026-03-01T10:00:00Z"),
        ];
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, truncated) = client.get_closed_orders(2, 50).await.unwrap();
        assert_eq!(orders.len(), 2);
        assert!(!truncated);
        assert!(
            server.received_requests().await.unwrap().len() <= 3,
            "must not keep requesting the same page"
        );
    }

    #[tokio::test]
    async fn get_closed_orders_without_submit_times_cannot_page_on() {
        let server = MockServer::start().await;
        let no_time = |id: &str| {
            json!({
                "id": crate::types::fixture_uuid(id), "symbol": "AAPL", "side": "buy", "order_type": "market",
                "status": "filled", "filled_qty": "1", "time_in_force": "day"
            })
        };
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(vec![no_time("a"), no_time("b")]),
            )
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let (orders, truncated) = client.get_closed_orders(2, 50).await.unwrap();
        assert_eq!(orders.len(), 2);
        assert!(!truncated);
    }

    #[tokio::test]
    async fn get_closed_orders_reports_http_errors_not_a_parse_failure() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({"message": "slow down"})))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_closed_orders(2, 5).await.unwrap_err();
        assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn get_closed_orders_keeps_nothing_when_a_later_page_fails() {
        let server = MockServer::start().await;
        mount_closed_page(
            &server,
            None,
            vec![
                closed_order("o2", "2026-03-02T10:00:00Z"),
                closed_order("o1", "2026-03-01T10:00:00Z"),
            ],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param(
                "until",
                "2026-03-01T10:00:00Z",
            ))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        // A partial history would produce wrong FIFO P&L, so it is all or nothing.
        assert!(client.get_closed_orders(2, 5).await.is_err());
    }

    #[tokio::test]
    async fn get_portfolio_history_reports_the_http_status_not_a_parse_failure() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(422).set_body_json(json!({"message": "bad"})))
            .mount(&server)
            .await;
        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client
            .get_portfolio_history("1A", "5Min")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 422, message } if message == "bad"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn get_portfolio_history_reads_timestamps_alongside_equity() {
        let (_s, c) = client_serving(
            "/account/portfolio/history",
            json!({"equity": [1.0, null], "timestamp": [100, 200]}),
        )
        .await;
        let h = c.get_portfolio_history("1D", "5Min").await.unwrap();
        assert_eq!(h.equity, vec![Some(1.0), None]);
        assert_eq!(h.timestamp, vec![100, 200]);
    }

    // ── data feed ────────────────────────────────────────────────────────────

    fn feed_client(server: &MockServer, feed: crate::config::DataFeed) -> AlpacaClient {
        AlpacaClient::new(paper_config(server.uri()).with_data_feed(feed))
    }

    #[tokio::test]
    async fn snapshots_and_bars_send_the_configured_feed() {
        for feed in [crate::config::DataFeed::Iex, crate::config::DataFeed::Sip] {
            let want = feed.as_str();
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/stocks/snapshots"))
                .and(wiremock::matchers::query_param("feed", want))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/stocks/AAPL/bars"))
                .and(wiremock::matchers::query_param("feed", want))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"bars": []})))
                .expect(2)
                .mount(&server)
                .await;
            let c = feed_client(&server, feed);
            c.get_snapshots(&["AAPL".to_string()]).await.unwrap();
            c.get_intraday_bars("AAPL").await.unwrap();
            c.get_historical_bars("AAPL", "1Day", "2024-01-01", "2024-01-02")
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn the_crypto_feed_leaves_the_stock_feed_parameter_out() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/snapshots"))
            .and(wiremock::matchers::query_param_is_missing("feed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param_is_missing("feed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"bars": []})))
            .expect(2)
            .mount(&server)
            .await;
        let c = feed_client(&server, crate::config::DataFeed::Crypto);
        c.get_snapshots(&["AAPL".to_string()]).await.unwrap();
        c.get_intraday_bars("AAPL").await.unwrap();
        c.get_historical_bars("AAPL", "1Day", "2024-01-01", "2024-01-02")
            .await
            .unwrap();
    }

    // ── null collections ──────────────────────────────────────────────────────

    /// Serve `body` for GET `route` and return a client pointed at it.
    async fn client_serving(route: &str, body: serde_json::Value) -> (MockServer, AlpacaClient) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        let client = AlpacaClient::new(paper_config(server.uri()));
        (server, client)
    }

    #[tokio::test]
    async fn a_null_positions_list_is_empty() {
        let (_s, c) = client_serving("/positions", json!(null)).await;
        assert!(c.get_positions().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_null_orders_list_is_empty() {
        let (_s, c) = client_serving("/orders", json!(null)).await;
        assert!(c.get_orders("all").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_null_closed_orders_page_is_empty_and_not_truncated() {
        let (_s, c) = client_serving("/orders", json!(null)).await;
        let (orders, truncated) = c.get_closed_orders(2, 5).await.unwrap();
        assert!(orders.is_empty());
        assert!(!truncated);
    }

    #[tokio::test]
    async fn a_null_watchlist_list_is_empty() {
        let (_s, c) = client_serving("/watchlists", json!(null)).await;
        assert!(c.list_watchlists().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_null_snapshot_map_is_empty() {
        let (_s, c) = client_serving("/stocks/snapshots", json!(null)).await;
        let got = c.get_snapshots(&["AAPL".to_string()]).await.unwrap();
        assert!(got.is_empty());
    }

    #[tokio::test]
    async fn a_watchlist_with_null_assets_has_none() {
        let (_s, c) = client_serving(
            &format!("/watchlists/{}", crate::types::fixture_uuid("w1")),
            json!({"id": crate::types::fixture_uuid("w1"), "name": "Empty", "assets": null}),
        )
        .await;
        let w = c.get_watchlist(WatchlistId::from_name("w1")).await.unwrap();
        assert_eq!(w.name, "Empty");
        assert!(w.assets.is_empty());
    }

    #[tokio::test]
    async fn null_news_is_an_empty_list_not_an_error() {
        let (_s, c) = client_serving("/v1beta1/news", json!({"news": null})).await;
        assert!(c.get_news("AAPL", 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn portfolio_history_with_null_equity_is_empty() {
        let (_s, c) = client_serving(
            "/account/portfolio/history",
            json!({"equity": null, "timestamp": null}),
        )
        .await;
        assert!(c
            .get_portfolio_history("1D", "5Min")
            .await
            .unwrap()
            .equity
            .is_empty());
    }

    #[tokio::test]
    async fn populated_collections_still_parse() {
        let (_s, c) = client_serving(
            "/account/portfolio/history",
            json!({"equity": [100.0, null, 102.5]}),
        )
        .await;
        let h = c.get_portfolio_history("1D", "5Min").await.unwrap();
        assert_eq!(h.equity, vec![Some(100.0), None, Some(102.5)]);

        let (_s, c) = client_serving(
            &format!("/watchlists/{}", crate::types::fixture_uuid("w1")),
            json!({"id": crate::types::fixture_uuid("w1"), "name": "W", "assets": [{
                "id": crate::types::fixture_uuid("a1"), "class": "us_equity", "exchange": "NASDAQ",
                "symbol": "AAPL", "name": "Apple", "tradable": true,
                "shortable": true, "fractionable": true
            }]}),
        )
        .await;
        assert_eq!(
            c.get_watchlist(WatchlistId::from_name("w1"))
                .await
                .unwrap()
                .assets
                .len(),
            1
        );
    }

    // ── typed errors ─────────────────────────────────────────────────────────

    /// A client talking to a server that answers every request with `template`.
    async fn failing_client(template: ResponseTemplate) -> (MockServer, AlpacaClient) {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(template)
            .mount(&server)
            .await;
        let client =
            AlpacaClient::new(paper_config(server.uri())).with_retry_policy(RetryPolicy::none());
        (server, client)
    }

    fn alpaca_error(status: u16, message: &str) -> ResponseTemplate {
        ResponseTemplate::new(status).set_body_json(json!({"code": 1, "message": message}))
    }

    #[tokio::test]
    async fn a_401_is_an_auth_error_with_alpacas_message() {
        let (_s, c) = failing_client(alpaca_error(401, "unauthorized.")).await;
        let err = c.get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::Auth { status: 401, message } if message == "unauthorized."),
            "{err:?}"
        );
        assert_eq!(err.status(), Some(401));
        assert!(!err.is_transient());
    }

    #[tokio::test]
    async fn a_refused_order_is_an_api_error_not_an_auth_failure() {
        let body = serde_json::json!({"code": 40310000, "message": "insufficient buying power"});
        let (_s, c) = failing_client(ResponseTemplate::new(403).set_body_json(body)).await;
        let req = crate::types::OrderRequest {
            symbol: "AAPL".into(),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            ..Default::default()
        };
        let err = c.submit_order(&req).await.unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 403, message } if message == "insufficient buying power"),
            "{err:?}"
        );
        assert!(!err.is_transient());
        assert_eq!(
            err.to_string(),
            "Alpaca API error (HTTP 403): insufficient buying power"
        );
    }

    #[tokio::test]
    async fn a_422_is_an_api_error_carrying_the_validation_message() {
        let (_s, c) = failing_client(alpaca_error(422, "qty must be > 0")).await;
        let req = crate::types::OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(0)),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            ..Default::default()
        };
        let err = c.submit_order(&req).await.unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 422, message } if message == "qty must be > 0"),
            "{err:?}"
        );
        assert!(!err.is_transient());
    }

    #[tokio::test]
    async fn a_404_is_an_api_error() {
        let (_s, c) = failing_client(alpaca_error(404, "order not found")).await;
        let err = c.get_order(OrderId::from_name("nope")).await.unwrap_err();
        assert!(matches!(err, Error::Api { status: 404, .. }), "{err:?}");
    }

    #[tokio::test]
    async fn a_429_without_retry_after_is_rate_limited_with_no_wait() {
        let (_s, c) = failing_client(ResponseTemplate::new(429)).await;
        let err = c.get_account().await.unwrap_err();
        assert!(
            matches!(err, Error::RateLimited { retry_after: None }),
            "{err:?}"
        );
        assert!(err.is_transient());
        assert_eq!(err.status(), Some(429));
    }

    #[tokio::test]
    async fn a_429_with_retry_after_reports_the_wait() {
        let (_s, c) =
            failing_client(ResponseTemplate::new(429).insert_header("Retry-After", "7")).await;
        let err = c.get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::RateLimited { retry_after: Some(d) } if d.as_secs() == 7),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_retry_after_date_is_not_understood_and_reads_as_absent() {
        let (_s, c) = failing_client(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "Wed, 21 Oct 2026 07:28:00 GMT"),
        )
        .await;
        let err = c.get_account().await.unwrap_err();
        assert!(
            matches!(err, Error::RateLimited { retry_after: None }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_500_is_a_transient_api_error() {
        let (_s, c) = failing_client(alpaca_error(500, "internal")).await;
        let err = c.get_clock().await.unwrap_err();
        assert!(matches!(&err, Error::Api { status: 500, .. }), "{err:?}");
        assert!(err.is_transient());
    }

    #[tokio::test]
    async fn a_plain_text_error_body_is_kept_as_the_message() {
        let (_s, c) =
            failing_client(ResponseTemplate::new(502).set_body_string("bad gateway upstream"))
                .await;
        let err = c.get_clock().await.unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 502, message } if message == "bad gateway upstream"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn an_empty_error_body_falls_back_to_the_status_phrase() {
        let (_s, c) = failing_client(ResponseTemplate::new(503)).await;
        let err = c.get_clock().await.unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 503, message } if message == "Service Unavailable"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn every_endpoint_checks_the_status_before_decoding() {
        // A 200-shaped body on an error status must still be an error, and a
        // body that is not JSON must not turn a 4xx into a decode failure.
        for status in [401u16, 403, 404, 422] {
            let (_s, c) =
                failing_client(ResponseTemplate::new(status).set_body_string("nope")).await;
            for (name, result) in call_every_endpoint(&c).await {
                let err = result.expect_err(name);
                assert_eq!(
                    err.status(),
                    Some(status),
                    "{name} with HTTP {status} gave {err:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_error_status_with_a_valid_looking_body_is_still_an_error() {
        let (_s, c) = failing_client(
            ResponseTemplate::new(500).set_body_json(json!({"status": "ACTIVE", "equity": "1"})),
        )
        .await;
        assert!(matches!(
            c.get_account().await,
            Err(Error::Api { status: 500, .. })
        ));
    }

    #[tokio::test]
    async fn cancel_order_now_reports_a_failed_cancel() {
        // It used to return Ok for any status, hiding "order not cancelable".
        let (_s, c) = failing_client(alpaca_error(422, "order is not cancelable")).await;
        let err = c.cancel_order(OrderId::from_name("o1")).await.unwrap_err();
        assert!(matches!(err, Error::Api { status: 422, .. }), "{err:?}");
    }

    #[tokio::test]
    async fn cancel_order_accepts_an_empty_204() {
        let (_s, c) = failing_client(ResponseTemplate::new(204)).await;
        c.cancel_order(OrderId::from_name("o1")).await.unwrap();
    }

    #[test]
    fn endpoint_labels_drop_the_host_and_query() {
        assert_eq!(
            endpoint_label(
                &Method::GET,
                "https://paper-api.alpaca.markets/v2/account?x=1"
            ),
            "GET /v2/account"
        );
        assert_eq!(
            endpoint_label(&Method::POST, "http://127.0.0.1:9/orders"),
            "POST /orders"
        );
        assert_eq!(endpoint_label(&Method::GET, "no-scheme"), "GET ");
    }

    #[test]
    fn the_error_is_send_sync_and_converts_into_anyhow() {
        fn assert_send_sync<T: Send + Sync + 'static>() {}
        assert_send_sync::<Error>();
        let e: anyhow::Error = Error::Config("x".into()).into();
        assert!(e.to_string().contains("invalid configuration"));
    }

    #[test]
    fn an_invalid_proxy_url_is_a_config_error_that_hides_the_url() {
        let proxy = ProxySection {
            http: Some("not a url with secret:pw".into()),
            ..Default::default()
        };
        let err = match AlpacaClient::with_proxy(paper_config("http://x".into()), &proxy) {
            Ok(_) => panic!("an invalid proxy must be refused"),
            Err(e) => e,
        };
        assert!(matches!(&err, Error::Config(m) if m == "invalid proxy URL in preferences"));
        assert!(!err.to_string().contains("secret"));
    }

    // ── retry ────────────────────────────────────────────────────────────────

    /// Three attempts with waits short enough for tests.
    fn fast() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
        }
    }

    fn retrying_client(server: &MockServer) -> AlpacaClient {
        AlpacaClient::new(paper_config(server.uri())).with_retry_policy(fast())
    }

    fn account_ok() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "status": "ACTIVE", "equity": "1", "buying_power": "1", "cash": "1",
            "long_market_value": "0", "currency": "USD"
        }))
    }

    /// Answer the first `n` requests with `first`, then every later one with `then`.
    async fn flaky(
        server: &MockServer,
        route: &str,
        verb: &str,
        n: u64,
        first: ResponseTemplate,
        then: ResponseTemplate,
    ) {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(first)
            .up_to_n_times(n)
            .mount(server)
            .await;
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(then)
            .mount(server)
            .await;
    }

    async fn requests_seen(server: &MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    #[tokio::test]
    async fn a_5xx_is_retried_until_it_succeeds() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            2,
            ResponseTemplate::new(503),
            account_ok(),
        )
        .await;
        let acct = retrying_client(&server).get_account().await.unwrap();
        assert_eq!(acct.status, "ACTIVE");
        assert_eq!(requests_seen(&server).await, 3);
    }

    #[tokio::test]
    async fn a_429_is_retried_and_its_retry_after_is_honoured() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            1,
            ResponseTemplate::new(429).insert_header("Retry-After", "0"),
            account_ok(),
        )
        .await;
        retrying_client(&server).get_account().await.unwrap();
        assert_eq!(requests_seen(&server).await, 2);
    }

    #[tokio::test]
    async fn a_429_without_retry_after_still_backs_off_and_retries() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            1,
            ResponseTemplate::new(429),
            account_ok(),
        )
        .await;
        retrying_client(&server).get_account().await.unwrap();
        assert_eq!(requests_seen(&server).await, 2);
    }

    #[tokio::test]
    async fn an_exhausted_5xx_budget_returns_the_last_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(alpaca_error(502, "still down"))
            .mount(&server)
            .await;
        let err = retrying_client(&server).get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::Api { status: 502, message } if message == "still down"),
            "{err:?}"
        );
        assert_eq!(
            requests_seen(&server).await,
            3,
            "exactly the attempt budget"
        );
    }

    #[tokio::test]
    async fn an_exhausted_429_budget_returns_rate_limited_with_the_last_wait() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
            .mount(&server)
            .await;
        let err = retrying_client(&server).get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::RateLimited { retry_after: Some(d) } if d.is_zero()),
            "{err:?}"
        );
        assert_eq!(requests_seen(&server).await, 3);
    }

    #[tokio::test]
    async fn auth_and_validation_failures_are_never_retried() {
        for status in [400u16, 401, 403, 404, 422] {
            let server = MockServer::start().await;
            Mock::given(wiremock::matchers::any())
                .respond_with(alpaca_error(status, "no"))
                .mount(&server)
                .await;
            let err = retrying_client(&server).get_account().await.unwrap_err();
            assert_eq!(err.status(), Some(status));
            assert_eq!(
                requests_seen(&server).await,
                1,
                "HTTP {status} must not retry"
            );
        }
    }

    #[tokio::test]
    async fn network_failures_are_not_retried() {
        // Nothing listens on port 1. How long a refused connection takes to
        // report varies a lot by platform, so check the decision, not the clock.
        let client =
            AlpacaClient::new(paper_config("http://127.0.0.1:1".into())).with_retry_policy(fast());
        let err = client.get_account().await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
        for retry in 0..3 {
            assert_eq!(
                client.retry_delay(&Method::GET, &err, retry, u64::MAX),
                None,
                "a network failure must not be retried (retry {retry})"
            );
        }
    }

    #[tokio::test]
    async fn a_post_is_retried_on_429_because_it_was_not_processed() {
        let server = MockServer::start().await;
        let order = ResponseTemplate::new(200).set_body_json(json!({
            "id": crate::types::fixture_uuid("o1"), "symbol": "AAPL", "side": "buy", "order_type": "market",
            "status": "accepted", "filled_qty": "0", "time_in_force": "day"
        }));
        flaky(
            &server,
            "/orders",
            "POST",
            1,
            ResponseTemplate::new(429).insert_header("Retry-After", "0"),
            order,
        )
        .await;
        let req = crate::types::OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(1)),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            ..Default::default()
        };
        retrying_client(&server).submit_order(&req).await.unwrap();
        assert_eq!(requests_seen(&server).await, 2);
    }

    #[tokio::test]
    async fn a_post_is_not_retried_on_5xx_so_an_order_cannot_be_placed_twice() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let req = crate::types::OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(1)),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            ..Default::default()
        };
        let err = retrying_client(&server)
            .submit_order(&req)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Api { status: 503, .. }), "{err:?}");
        assert_eq!(requests_seen(&server).await, 1);
    }

    #[tokio::test]
    async fn watchlist_posts_follow_the_same_no_5xx_retry_rule() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("w1")
            )))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        assert!(retrying_client(&server)
            .add_to_watchlist(WatchlistId::from_name("w1"), "AAPL")
            .await
            .is_err());
        assert_eq!(requests_seen(&server).await, 1);
    }

    #[tokio::test]
    async fn deletes_and_puts_are_retried_on_5xx() {
        let server = MockServer::start().await;
        flaky(
            &server,
            &format!("/orders/{}", crate::types::fixture_uuid("o1")),
            "DELETE",
            1,
            ResponseTemplate::new(500),
            ResponseTemplate::new(204),
        )
        .await;
        retrying_client(&server)
            .cancel_order(OrderId::from_name("o1"))
            .await
            .unwrap();
        assert_eq!(requests_seen(&server).await, 2);

        let server = MockServer::start().await;
        let wl = ResponseTemplate::new(200).set_body_json(
            json!({"id": crate::types::fixture_uuid("w1"), "name": "n", "assets": []}),
        );
        flaky(
            &server,
            &format!("/watchlists/{}", crate::types::fixture_uuid("w1")),
            "PUT",
            1,
            ResponseTemplate::new(502),
            wl,
        )
        .await;
        retrying_client(&server)
            .replace_watchlist(WatchlistId::from_name("w1"), None, &[])
            .await
            .unwrap();
        assert_eq!(requests_seen(&server).await, 2);
    }

    #[tokio::test]
    async fn retry_after_longer_than_the_cap_is_cut_to_the_cap() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            1,
            ResponseTemplate::new(429).insert_header("Retry-After", "3600"),
            account_ok(),
        )
        .await;
        let started = std::time::Instant::now();
        retrying_client(&server).get_account().await.unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "an hour-long Retry-After must be capped at max_delay"
        );
    }

    #[tokio::test]
    async fn a_retry_waits_at_least_half_the_base_delay() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            1,
            ResponseTemplate::new(500),
            account_ok(),
        )
        .await;
        let started = std::time::Instant::now();
        retrying_client(&server).get_account().await.unwrap();
        // Jitter scales the 20 ms base between 10 ms and 20 ms.
        assert!(started.elapsed() >= Duration::from_millis(10));
    }

    #[tokio::test]
    async fn a_single_attempt_policy_never_retries() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let client =
            AlpacaClient::new(paper_config(server.uri())).with_retry_policy(RetryPolicy::none());
        assert!(client.get_account().await.is_err());
        assert_eq!(requests_seen(&server).await, 1);
    }

    #[tokio::test]
    async fn a_larger_budget_is_honoured() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/account",
            "GET",
            4,
            ResponseTemplate::new(500),
            account_ok(),
        )
        .await;
        let client = AlpacaClient::new(paper_config(server.uri())).with_retry_policy(RetryPolicy {
            max_attempts: 5,
            ..fast()
        });
        client.get_account().await.unwrap();
        assert_eq!(requests_seen(&server).await, 5);
    }

    #[tokio::test]
    async fn the_default_policy_makes_three_attempts() {
        let server = MockServer::start().await;
        flaky(
            &server,
            "/clock",
            "GET",
            2,
            ResponseTemplate::new(500),
            ResponseTemplate::new(200).set_body_json(json!({
                "is_open": true, "timestamp": "t", "next_open": "o", "next_close": "c"
            })),
        )
        .await;
        // Default delays are 250 ms and 500 ms before jitter, so this is quick
        // enough to run for real.
        AlpacaClient::new(paper_config(server.uri()))
            .get_clock()
            .await
            .unwrap();
        assert_eq!(requests_seen(&server).await, 3);
    }

    #[tokio::test]
    async fn each_page_of_a_paged_call_is_retried_on_its_own() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AAPL/bars"))
            .and(wiremock::matchers::query_param_is_missing("page_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [{"c": 1.0}], "next_page_token": "p2"
            })))
            .mount(&server)
            .await;
        flaky(
            &server,
            "/stocks/AAPL/bars",
            "GET",
            1,
            ResponseTemplate::new(500),
            ResponseTemplate::new(200).set_body_json(json!({"bars": [{"c": 2.0}]})),
        )
        .await;
        // The second page's first attempt hits the 500; the page-1 mock above
        // only matches requests with no page_token.
        let bars = retrying_client(&server)
            .get_intraday_bars("AAPL")
            .await
            .unwrap();
        assert_eq!(bars.len(), 2);
    }

    // ── retry_delay (the decision, without sleeping) ─────────────────────────

    fn decide(method: Method, err: &Error, retry: u32) -> Option<Duration> {
        let c = AlpacaClient::new(paper_config("http://x".into())).with_retry_policy(RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(5),
        });
        c.retry_delay(&method, err, retry, u64::MAX)
    }

    fn api(status: u16) -> Error {
        Error::Api {
            status,
            message: String::new(),
        }
    }

    #[test]
    fn only_429_and_5xx_are_retryable() {
        assert!(decide(Method::GET, &api(500), 0).is_some());
        assert!(decide(Method::GET, &api(599), 0).is_some());
        assert!(decide(Method::GET, &Error::RateLimited { retry_after: None }, 0).is_some());
        assert!(decide(Method::GET, &api(499), 0).is_none());
        assert!(decide(Method::GET, &api(422), 0).is_none());
        assert!(decide(Method::GET, &Error::Config("x".into()), 0).is_none());
        let auth = Error::Auth {
            status: 401,
            message: String::new(),
        };
        assert!(decide(Method::GET, &auth, 0).is_none());
    }

    #[test]
    fn the_last_attempt_is_not_followed_by_a_retry() {
        // max_attempts is 3, so retries 0 and 1 happen and 2 does not.
        assert!(decide(Method::GET, &api(500), 1).is_some());
        assert!(decide(Method::GET, &api(500), 2).is_none());
    }

    #[test]
    fn the_wait_grows_with_each_retry_and_retry_after_overrides_it() {
        assert_eq!(
            decide(Method::GET, &api(500), 0),
            Some(Duration::from_millis(100))
        );
        assert_eq!(
            decide(Method::GET, &api(500), 1),
            Some(Duration::from_millis(200))
        );
        let limited = Error::RateLimited {
            retry_after: Some(Duration::from_secs(3)),
        };
        assert_eq!(
            decide(Method::GET, &limited, 0),
            Some(Duration::from_secs(3))
        );
        let huge = Error::RateLimited {
            retry_after: Some(Duration::from_secs(900)),
        };
        assert_eq!(decide(Method::GET, &huge, 0), Some(Duration::from_secs(5)));
    }

    #[test]
    fn post_is_retried_for_429_only() {
        assert!(decide(Method::POST, &Error::RateLimited { retry_after: None }, 0).is_some());
        assert!(decide(Method::POST, &api(500), 0).is_none());
        assert!(decide(Method::POST, &api(503), 0).is_none());
        assert!(decide(Method::PUT, &api(503), 0).is_some());
        assert!(decide(Method::DELETE, &api(503), 0).is_some());
    }

    // ── Error paths shared by every endpoint ──────────────────────────────────

    /// Call every public endpoint once, discarding the success values.
    async fn call_every_endpoint(client: &AlpacaClient) -> Vec<(&'static str, Result<()>)> {
        use crate::types::OrderRequest;
        let order = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(1)),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            ..Default::default()
        };
        vec![
            ("get_account", client.get_account().await.map(drop)),
            ("get_positions", client.get_positions().await.map(drop)),
            ("get_orders", client.get_orders("all").await.map(drop)),
            (
                "get_closed_orders",
                client.get_closed_orders(2, 2).await.map(drop),
            ),
            ("submit_order", client.submit_order(&order).await.map(drop)),
            (
                "cancel_order",
                client.cancel_order(OrderId::from_name("o1")).await,
            ),
            (
                "get_order",
                client.get_order(OrderId::from_name("o1")).await.map(drop),
            ),
            ("get_clock", client.get_clock().await.map(drop)),
            ("list_watchlists", client.list_watchlists().await.map(drop)),
            (
                "get_watchlist",
                client
                    .get_watchlist(WatchlistId::from_name("w1"))
                    .await
                    .map(drop),
            ),
            (
                "add_to_watchlist",
                client
                    .add_to_watchlist(WatchlistId::from_name("w1"), "AAPL")
                    .await
                    .map(drop),
            ),
            (
                "remove_from_watchlist",
                client
                    .remove_from_watchlist(WatchlistId::from_name("w1"), "AAPL")
                    .await
                    .map(drop),
            ),
            ("get_asset", client.get_asset("AAPL").await.map(drop)),
            (
                "list_assets",
                client.list_assets(None, None).await.map(drop),
            ),
            (
                "replace_watchlist",
                client
                    .replace_watchlist(WatchlistId::from_name("w1"), Some("n"), &["AAPL"])
                    .await
                    .map(drop),
            ),
            (
                "get_watchlist_by_name",
                client.get_watchlist_by_name("n").await.map(drop),
            ),
            (
                "get_portfolio_history",
                client.get_portfolio_history("1D", "1Min").await.map(drop),
            ),
            (
                "get_snapshots",
                client.get_snapshots(&["AAPL".to_string()]).await.map(drop),
            ),
            (
                "get_intraday_bars",
                client.get_intraday_bars("AAPL").await.map(drop),
            ),
            (
                "get_historical_bars",
                client
                    .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
                    .await
                    .map(drop),
            ),
        ]
    }

    #[tokio::test]
    async fn every_endpoint_reports_request_failure_when_unreachable() {
        // Nothing listens on port 1, so send() fails for every call.
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        for (name, result) in call_every_endpoint(&client).await {
            let err = result.expect_err(name);
            assert!(
                matches!(err, Error::Network(_)),
                "{name}: unexpected error {err:#}"
            );
        }
    }

    #[tokio::test]
    async fn every_endpoint_rejects_credentials_with_invalid_header_characters() {
        let mut cfg = paper_config("http://127.0.0.1:1".into());
        cfg.key = "bad\nkey".into();
        let client = AlpacaClient::new(cfg);
        for (name, result) in call_every_endpoint(&client).await {
            let err = result.expect_err(name);
            assert!(
                matches!(&err, Error::Config(m) if m.contains("invalid header characters")),
                "{name}: unexpected error {err:#}"
            );
        }
    }

    #[tokio::test]
    async fn every_endpoint_rejects_secret_with_invalid_header_characters() {
        let mut cfg = paper_config("http://127.0.0.1:1".into());
        cfg.secret = "bad\nsecret".into();
        let client = AlpacaClient::new(cfg);
        let (name, result) = call_every_endpoint(&client).await.remove(0);
        let err = result.expect_err(name);
        assert!(err.to_string().contains("API secret"), "{err:#}");
    }

    #[test]
    fn news_url_uses_v1beta1_on_data_host_for_production() {
        let config = AlpacaConfig {
            base_url: "https://paper-api.alpaca.markets".into(),
            key: "k".into(),
            secret: "s".into(),
            env: AlpacaEnv::Paper,
            dry_run: false,
            data_feed: Default::default(),
        };
        let client = AlpacaClient::new(config);
        assert_eq!(
            client.news_url(),
            "https://data.alpaca.markets/v1beta1/news"
        );
    }

    #[test]
    fn news_url_uses_base_url_for_non_production() {
        let client = AlpacaClient::new(paper_config("http://localhost:9999".into()));
        assert_eq!(client.news_url(), "http://localhost:9999/v1beta1/news");
    }

    #[tokio::test]
    async fn an_unreadable_amount_is_a_decode_error_naming_the_endpoint() {
        let (_s, c) = client_serving(
            "/account",
            json!({"status": "ACTIVE", "equity": "N/A", "buying_power": "1", "cash": "1",
                   "long_market_value": "0", "currency": "USD"}),
        )
        .await;
        let err = c.get_account().await.unwrap_err();
        assert!(
            matches!(&err, Error::Decode { endpoint, source }
                if endpoint == "GET /account" && source.to_string().contains("'N/A' is not a valid amount")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn positions_keep_the_exact_amounts_the_server_sent() {
        let (_s, c) = client_serving(
            "/positions",
            json!([{
                "symbol": "AAPL", "qty": "0.5", "avg_entry_price": "150.10",
                "current_price": "151.00", "market_value": "75.50",
                "unrealized_pl": "0.45", "unrealized_plpc": "0.006", "side": "long"
            }]),
        )
        .await;
        let p = &c.get_positions().await.unwrap()[0];
        assert_eq!(p.avg_entry_price.to_string(), "150.10");
        assert_eq!(p.qty * p.avg_entry_price, dec!(75.050));
    }

    #[tokio::test]
    async fn a_submitted_order_sends_its_amounts_as_strings() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .and(wiremock::matchers::body_json(json!({
                "symbol": "AAPL", "qty": "2.5", "side": "buy", "type": "limit",
                "time_in_force": "day", "limit_price": "150.10"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("o1"), "symbol": "AAPL", "side": "buy", "order_type": "limit",
                "status": "accepted", "filled_qty": "0", "time_in_force": "day"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let req = crate::types::OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(2.5)),
            side: "buy".into(),
            order_type: "limit".into(),
            time_in_force: "day".into(),
            limit_price: Some(dec!(150.10)),
            ..Default::default()
        };
        AlpacaClient::new(paper_config(server.uri()))
            .submit_order(&req)
            .await
            .unwrap();
    }
}
