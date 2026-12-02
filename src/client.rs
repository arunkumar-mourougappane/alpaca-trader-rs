//! Async HTTP client wrapping the Alpaca Markets REST API.
use std::collections::HashMap;

use anyhow::{Context, Result};
use reqwest::header::{HeaderMap, HeaderValue};

use crate::config::{AlpacaConfig, AlpacaEnv};
use crate::prefs::ProxySection;
use crate::types::{
    AccountInfo, Asset, BarsResponse, HistoricalBar, HistoricalBarsResponse, MarketClock,
    MinuteBar, NewsArticle, NewsResponse, Order, OrderRequest, PortfolioHistory, Position,
    Snapshot, Watchlist, WatchlistSummary,
};

/// Async HTTP client for the Alpaca Markets REST API.
///
/// All methods require valid credentials in the [`AlpacaConfig`] provided at
/// construction time. Each call sets the `APCA-API-KEY-ID` and
/// `APCA-API-SECRET-KEY` request headers automatically.
pub struct AlpacaClient {
    http: reqwest::Client,
    config: AlpacaConfig,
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
    let proxy = reqwest::Proxy::all(url.trim()).context("invalid proxy URL in preferences")?;
    let no_proxy = non_empty(&cfg.no_proxy).and_then(|list| reqwest::NoProxy::from_string(&list));
    Ok(Some(proxy.no_proxy(no_proxy)))
}

impl AlpacaClient {
    /// Create a new client using the given configuration.
    ///
    /// Uses reqwest's defaults, so `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY`
    /// are honoured. Use [`AlpacaClient::with_proxy`] to apply saved preferences.
    pub fn new(config: AlpacaConfig) -> Self {
        Self {
            http: reqwest::Client::new(),
            config,
        }
    }

    /// Create a client that routes REST traffic through the proxy in `proxy`.
    ///
    /// Priority: `[proxy]` preferences, then the `HTTP_PROXY` / `HTTPS_PROXY`
    /// environment variables, then a direct connection. Fails if the configured
    /// proxy URL is invalid rather than silently connecting directly.
    pub fn with_proxy(config: AlpacaConfig, proxy: &ProxySection) -> Result<Self> {
        let mut builder = reqwest::Client::builder();
        if let Some(p) = proxy_from_prefs(proxy)? {
            builder = builder.proxy(p);
        }
        Ok(Self {
            http: builder.build().context("failed to build HTTP client")?,
            config,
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
                .context("API key contains invalid header characters")?,
        );
        headers.insert(
            "APCA-API-SECRET-KEY",
            HeaderValue::from_str(&self.config.secret)
                .context("API secret contains invalid header characters")?,
        );
        Ok(headers)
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

    /// `params` plus the configured `feed` parameter.
    fn feed_params(&self, mut params: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
        self.add_feed(&mut params);
        params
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
        self.http
            .get(self.url("/account"))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /account request failed")?
            .error_for_status()
            .context("GET /account returned an error status")?
            .json::<AccountInfo>()
            .await
            .context("GET /account parse failed")
    }

    /// Fetch all current open positions (`GET /positions`).
    pub async fn get_positions(&self) -> Result<Vec<Position>> {
        self.http
            .get(self.url("/positions"))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /positions request failed")?
            .json::<Option<Vec<Position>>>()
            .await
            .context("GET /positions parse failed")
            .map(Option::unwrap_or_default)
    }

    /// Fetch orders filtered by `status` (`GET /orders?status=<status>&limit=100`).
    ///
    /// Common values for `status`: `"open"`, `"closed"`, `"all"`.
    pub async fn get_orders(&self, status: &str) -> Result<Vec<Order>> {
        self.http
            .get(self.url("/orders"))
            .query(&[("status", status), ("limit", "100")])
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /orders request failed")?
            .json::<Option<Vec<Order>>>()
            .await
            .context("GET /orders parse failed")
            .map(Option::unwrap_or_default)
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
        let limit = page_size.to_string();
        let mut orders: Vec<Order> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut until: Option<String> = None;

        for _ in 0..max_pages {
            let mut query = vec![
                ("status", "closed"),
                ("direction", "desc"),
                ("limit", limit.as_str()),
            ];
            if let Some(u) = until.as_deref() {
                query.push(("until", u));
            }
            let page = self
                .http
                .get(self.url("/orders"))
                .query(&query)
                .headers(self.auth_headers()?)
                .send()
                .await
                .context("GET /orders (closed) request failed")?
                .error_for_status()
                .context("GET /orders (closed) was rejected")?
                .json::<Option<Vec<Order>>>()
                .await
                .context("GET /orders (closed) parse failed")?
                .unwrap_or_default();

            let full = page.len() >= page_size as usize;
            let oldest = page
                .iter()
                .filter_map(|o| o.submitted_at.clone())
                .next_back();
            let before = orders.len();
            for order in page {
                if seen.insert(order.id.clone()) {
                    orders.push(order);
                }
            }
            if !full {
                return Ok((orders, false));
            }
            // A full page that moved the cursor nowhere would loop forever.
            match oldest {
                Some(o) if orders.len() > before && until.as_deref() != Some(o.as_str()) => {
                    until = Some(o)
                }
                _ => return Ok((orders, false)),
            }
        }
        Ok((orders, true))
    }

    /// Submit a new order (`POST /orders`).
    ///
    /// Returns the created [`Order`] with its assigned `id` and initial status.
    pub async fn submit_order(&self, req: &OrderRequest) -> Result<Order> {
        self.http
            .post(self.url("/orders"))
            .headers(self.auth_headers()?)
            .json(req)
            .send()
            .await
            .context("POST /orders request failed")?
            .json::<Order>()
            .await
            .context("POST /orders parse failed")
    }

    /// Cancel an open order by its ID (`DELETE /orders/{id}`).
    pub async fn cancel_order(&self, id: &str) -> Result<()> {
        self.http
            .delete(self.url(&format!("/orders/{}", id)))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("DELETE /orders/{id} request failed")?;
        Ok(())
    }

    /// Fetch a single order by its Alpaca order ID (`GET /orders/{id}`).
    ///
    /// Returns the current state of the order including fill details.
    pub async fn get_order(&self, id: &str) -> Result<Order> {
        self.http
            .get(self.url(&format!("/orders/{}", id)))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /orders/{id} request failed")?
            .json::<Order>()
            .await
            .context("GET /orders/{id} parse failed")
    }

    /// Fetch the current market clock (`GET /clock`).
    ///
    /// Returns whether the market is open and the next open/close times.
    pub async fn get_clock(&self) -> Result<MarketClock> {
        self.http
            .get(self.url("/clock"))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /clock request failed")?
            .json::<MarketClock>()
            .await
            .context("GET /clock parse failed")
    }

    /// List all watchlists for the account (`GET /watchlists`).
    ///
    /// Returns summaries (id + name only). Use [`get_watchlist`] to fetch full asset lists.
    ///
    /// [`get_watchlist`]: AlpacaClient::get_watchlist
    pub async fn list_watchlists(&self) -> Result<Vec<WatchlistSummary>> {
        self.http
            .get(self.url("/watchlists"))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /watchlists request failed")?
            .json::<Option<Vec<WatchlistSummary>>>()
            .await
            .context("GET /watchlists parse failed")
            .map(Option::unwrap_or_default)
    }

    /// Fetch a watchlist including its full asset list (`GET /watchlists/{id}`).
    pub async fn get_watchlist(&self, id: &str) -> Result<Watchlist> {
        self.http
            .get(self.url(&format!("/watchlists/{}", id)))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /watchlists/{id} request failed")?
            .json::<Watchlist>()
            .await
            .context("GET /watchlists/{id} parse failed")
    }

    /// Add a symbol to a watchlist (`POST /watchlists/{id}`).
    ///
    /// Returns the updated [`Watchlist`] with the new symbol included.
    pub async fn add_to_watchlist(&self, id: &str, symbol: &str) -> Result<Watchlist> {
        let body = serde_json::json!({ "symbol": symbol });
        self.http
            .post(self.url(&format!("/watchlists/{}", id)))
            .headers(self.auth_headers()?)
            .json(&body)
            .send()
            .await
            .context("POST /watchlists/{id} request failed")?
            .json::<Watchlist>()
            .await
            .context("POST /watchlists/{id} parse failed")
    }

    /// Remove a symbol from a watchlist (`DELETE /watchlists/{id}/{symbol}`).
    ///
    /// Returns the updated [`Watchlist`] with the symbol removed.
    pub async fn remove_from_watchlist(&self, id: &str, symbol: &str) -> Result<Watchlist> {
        self.http
            .delete(self.url(&format!("/watchlists/{}/{}", id, symbol)))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("DELETE /watchlists/{id}/{symbol} request failed")?
            .json::<Watchlist>()
            .await
            .context("DELETE /watchlists/{id}/{symbol} parse failed")
    }

    /// Fetch a single asset by symbol or asset ID (`GET /assets/{symbol_or_id}`).
    ///
    /// Returns full asset details including tradability and fractionability flags.
    pub async fn get_asset(&self, symbol: &str) -> Result<Asset> {
        self.http
            .get(self.url(&format!("/assets/{}", symbol)))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /assets/{symbol} request failed")?
            .json::<Asset>()
            .await
            .context("GET /assets/{symbol} parse failed")
    }

    /// Replace the entire contents of a watchlist (`PUT /watchlists/{id}`).
    ///
    /// All existing symbols are replaced with `symbols`. To rename the watchlist
    /// at the same time, pass `name`; pass `None` to keep the existing name.
    ///
    /// Returns the updated [`Watchlist`].
    pub async fn replace_watchlist(
        &self,
        id: &str,
        name: Option<&str>,
        symbols: &[&str],
    ) -> Result<Watchlist> {
        let mut body = serde_json::json!({ "symbols": symbols });
        if let Some(n) = name {
            body["name"] = serde_json::Value::String(n.to_owned());
        }
        self.http
            .put(self.url(&format!("/watchlists/{}", id)))
            .headers(self.auth_headers()?)
            .json(&body)
            .send()
            .await
            .context("PUT /watchlists/{id} request failed")?
            .json::<Watchlist>()
            .await
            .context("PUT /watchlists/{id} parse failed")
    }

    /// Look up a watchlist by name (`GET /watchlists:by_name?name={name}`).
    ///
    /// Useful when only the human-readable name is known and the UUID is not
    /// cached locally. Returns the full [`Watchlist`] including its assets.
    pub async fn get_watchlist_by_name(&self, name: &str) -> Result<Watchlist> {
        self.http
            .get(self.url("/watchlists:by_name"))
            .query(&[("name", name)])
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /watchlists:by_name request failed")?
            .json::<Watchlist>()
            .await
            .context("GET /watchlists:by_name parse failed")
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
        self.http
            .get(self.url("/account/portfolio/history"))
            .query(&[("timeframe", timeframe), ("period", period)])
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /account/portfolio/history request failed")?
            .error_for_status()
            .context("GET /account/portfolio/history was rejected")?
            .json::<PortfolioHistory>()
            .await
            .context("GET /account/portfolio/history parse failed")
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
        let symbols_param = symbols.join(",");
        self.http
            .get(self.data_url("/stocks/snapshots"))
            .query(&self.feed_params(vec![("symbols", symbols_param)]))
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /stocks/snapshots request failed")?
            .json::<Option<HashMap<String, Snapshot>>>()
            .await
            .context("GET /stocks/snapshots parse failed")
            .map(Option::unwrap_or_default)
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
        Ok(self
            .http
            .get(self.news_url())
            .query(&[("symbols", symbol), ("limit", limit.as_str())])
            .headers(self.auth_headers()?)
            .send()
            .await
            .context("GET /v1beta1/news request failed")?
            .json::<NewsResponse>()
            .await
            .context("GET /v1beta1/news parse failed")?
            .news)
    }

    /// Fetch intraday 1-minute bars for a single symbol from the data API.
    ///
    /// Returns every bar for the current UTC calendar date, IEX feed, oldest
    /// first, following `next_page_token` until the API has no more. Pre-market
    /// and after-hours bars are included, so an active symbol exceeds a single
    /// page. The caller converts the raw bars to sparkline-ready `u64` cent
    /// values.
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
            let resp = self
                .http
                .get(self.data_url(&format!("/stocks/{symbol}/bars")))
                .query(&params)
                .headers(self.auth_headers()?)
                .send()
                .await
                .context("GET /stocks/{symbol}/bars request failed")?
                .json::<BarsResponse>()
                .await
                .context("GET /stocks/{symbol}/bars parse failed")?;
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
    pub async fn get_historical_bars(
        &self,
        symbol: &str,
        timeframe: &str,
        start: &str,
        end: &str,
    ) -> Result<Vec<HistoricalBar>> {
        let mut all_bars: Vec<HistoricalBar> = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut params: Vec<(&'static str, String)> = vec![
                ("timeframe", timeframe.to_string()),
                ("start", start.to_string()),
                ("end", end.to_string()),
                ("limit", "1000".to_string()),
            ];
            self.add_feed(&mut params);
            if let Some(ref token) = page_token {
                params.push(("page_token", token.clone()));
            }
            let resp = self
                .http
                .get(self.data_url(&format!("/stocks/{symbol}/bars")))
                .query(&params)
                .headers(self.auth_headers()?)
                .send()
                .await
                .context("GET /stocks/{symbol}/bars request failed")?
                .json::<HistoricalBarsResponse>()
                .await
                .context("GET /stocks/{symbol}/bars parse failed")?;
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
    use serde_json::json;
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
        assert_eq!(acct.equity, "100000");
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
        assert!(err.to_string().contains("parse failed"));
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
        assert!(err.to_string().contains("error status"));
        assert!(format!("{err:#}").contains("401"));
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
                "id": "ord-1", "symbol": "AAPL", "side": "buy",
                "order_type": "market", "status": "accepted",
                "filled_qty": "0", "time_in_force": "day"
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let req = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some("1".into()),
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
            .and(path("/orders/order-abc"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        client.cancel_order("order-abc").await.unwrap();
    }

    #[tokio::test]
    async fn get_order_returns_order_with_fill_details() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders/ord-fill-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "ord-fill-1",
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
        let order = client.get_order("ord-fill-1").await.unwrap();

        assert_eq!(order.id, "ord-fill-1");
        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "filled");
        assert_eq!(order.filled_qty, "10");
        assert_eq!(order.filled_avg_price.as_deref(), Some("185.50"));
        assert_eq!(order.filled_at.as_deref(), Some("2024-01-02T14:30:00Z"));
    }

    #[tokio::test]
    async fn get_order_hits_correct_path() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders/specific-order-id"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "specific-order-id",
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
        let order = client.get_order("specific-order-id").await.unwrap();
        assert_eq!(order.id, "specific-order-id");
    }

    #[tokio::test]
    async fn get_order_returns_error_on_bad_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders/ord-bad"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(paper_config(server.uri()));
        let err = client.get_order("ord-bad").await.unwrap_err();
        assert!(err.to_string().contains("parse failed"));
    }

    #[tokio::test]
    async fn get_order_returns_error_on_request_failure() {
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        let err = client.get_order("ord-x").await.unwrap_err();
        assert!(err.to_string().contains("request failed"));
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
                {"id": "wl-1", "name": "My List"}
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
            .and(path("/watchlists/wl-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wl-1", "name": "My List", "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client.get_watchlist("wl-1").await.unwrap();
        assert_eq!(wl.name, "My List");
        assert!(wl.assets.is_empty());
    }

    #[tokio::test]
    async fn add_to_watchlist_returns_updated_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/watchlists/wl-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wl-1", "name": "My List",
                "assets": [{
                    "id": "a-1", "symbol": "AAPL", "name": "Apple Inc.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": true, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client.add_to_watchlist("wl-1", "AAPL").await.unwrap();
        assert_eq!(wl.assets.len(), 1);
        assert_eq!(wl.assets[0].symbol, "AAPL");
    }

    #[tokio::test]
    async fn remove_from_watchlist_returns_updated_watchlist() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/watchlists/wl-1/AAPL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wl-1", "name": "My List", "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client.remove_from_watchlist("wl-1", "AAPL").await.unwrap();
        assert!(wl.assets.is_empty());
    }

    #[tokio::test]
    async fn get_asset_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/assets/AAPL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "asset-1", "symbol": "AAPL", "name": "Apple Inc.",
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
            .and(path("/watchlists/wl-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wl-1", "name": "My List",
                "assets": [{
                    "id": "a-1", "symbol": "TSLA", "name": "Tesla Inc.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": false, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .replace_watchlist("wl-1", None, &["TSLA"])
            .await
            .unwrap();
        assert_eq!(wl.assets.len(), 1);
        assert_eq!(wl.assets[0].symbol, "TSLA");
    }

    #[tokio::test]
    async fn replace_watchlist_with_name_sends_name_field() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/watchlists/wl-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wl-1", "name": "Renamed",
                "assets": []
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client
            .replace_watchlist("wl-1", Some("Renamed"), &[])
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
                "id": "wl-42", "name": "Tech Stocks",
                "assets": [{
                    "id": "a-2", "symbol": "MSFT", "name": "Microsoft Corp.",
                    "exchange": "NASDAQ", "class": "us_equity",
                    "tradable": true, "shortable": true, "fractionable": true
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(live_config(server.uri()));
        let wl = client.get_watchlist_by_name("Tech Stocks").await.unwrap();
        assert_eq!(wl.id, "wl-42");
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
        assert!(err.to_string().contains("parse failed"), "{err:#}");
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

        assert!(err.to_string().contains("parse failed"));
    }

    #[tokio::test]
    async fn get_historical_bars_returns_error_on_request_failure() {
        // Point the client at a port with nothing listening so send() fails.
        let client = AlpacaClient::new(paper_config("http://127.0.0.1:1".into()));
        let err = client
            .get_historical_bars("AAPL", "1Day", "2024-01-02", "2024-01-03")
            .await
            .unwrap_err();

        assert!(err.to_string().contains("request failed"));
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
            "id": id, "symbol": "AAPL", "side": "buy", "order_type": "market",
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
        let ids: Vec<_> = orders.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["o5", "o4", "o3", "o2", "o1"]);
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
        let ids: Vec<_> = orders.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["o3", "o2", "o1"]);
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
                "id": id, "symbol": "AAPL", "side": "buy", "order_type": "market",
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
        assert!(format!("{err:#}").contains("429"), "{err:#}");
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
        let msg = format!("{err:#}");
        assert!(msg.contains("was rejected") && msg.contains("422"), "{msg}");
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
            "/watchlists/w1",
            json!({"id": "w1", "name": "Empty", "assets": null}),
        )
        .await;
        let w = c.get_watchlist("w1").await.unwrap();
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
            "/watchlists/w1",
            json!({"id": "w1", "name": "W", "assets": [{
                "id": "a1", "class": "us_equity", "exchange": "NASDAQ",
                "symbol": "AAPL", "name": "Apple", "tradable": true,
                "shortable": true, "fractionable": true
            }]}),
        )
        .await;
        assert_eq!(c.get_watchlist("w1").await.unwrap().assets.len(), 1);
    }

    // ── Error paths shared by every endpoint ──────────────────────────────────

    /// Call every public endpoint once, discarding the success values.
    async fn call_every_endpoint(client: &AlpacaClient) -> Vec<(&'static str, Result<()>)> {
        use crate::types::OrderRequest;
        let order = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some("1".into()),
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
            ("cancel_order", client.cancel_order("o1").await),
            ("get_order", client.get_order("o1").await.map(drop)),
            ("get_clock", client.get_clock().await.map(drop)),
            ("list_watchlists", client.list_watchlists().await.map(drop)),
            ("get_watchlist", client.get_watchlist("w1").await.map(drop)),
            (
                "add_to_watchlist",
                client.add_to_watchlist("w1", "AAPL").await.map(drop),
            ),
            (
                "remove_from_watchlist",
                client.remove_from_watchlist("w1", "AAPL").await.map(drop),
            ),
            ("get_asset", client.get_asset("AAPL").await.map(drop)),
            (
                "replace_watchlist",
                client
                    .replace_watchlist("w1", Some("n"), &["AAPL"])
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
                err.to_string().contains("request failed"),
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
                err.to_string().contains("invalid header characters"),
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
}
