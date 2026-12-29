use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

use alpaca_trader_rs::error::Result;
use chrono::DateTime;

use tokio::sync::{mpsc::Sender, Notify};
use tokio_util::sync::CancellationToken;

use crate::app::WatchlistSelection;
use crate::client::AlpacaClient;
use crate::events::Event;
use crate::prefs::AppPrefs;
use crate::types::Order;

/// How many of the newest closed orders the Orders panel shows.
const RECENT_CLOSED_ORDERS: u32 = 100;

pub async fn run(
    tx: Sender<Event>,
    cancel: CancellationToken,
    client: Arc<AlpacaClient>,
    refresh_notify: Arc<Notify>,
    prefs: AppPrefs,
    selection: WatchlistSelection,
) {
    let mut interval = tokio::time::interval(prefs.refresh_interval());
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = interval.tick() => {
                poll_all(&client, &tx, &selection).await;
            }
            _ = refresh_notify.notified() => {
                poll_all(&client, &tx, &selection).await;
                let _ = tx.send(Event::StatusMsg(String::new())).await;
            }
            _ = cancel.cancelled() => break,
        }
    }
}

pub async fn poll_once(
    tx: Sender<Event>,
    client: Arc<AlpacaClient>,
    selection: WatchlistSelection,
) {
    tokio::join!(poll_all(&client, &tx, &selection), async {
        let _ = tx.send(Event::FetchStarted).await;
        poll_portfolio_history(&client, &tx).await;
        let _ = tx.send(Event::FetchComplete).await;
    },);
}

async fn poll_all(client: &AlpacaClient, tx: &Sender<Event>, selection: &WatchlistSelection) {
    tokio::join!(
        async {
            let _ = tx.send(Event::FetchStarted).await;
            poll_account(client, tx).await;
            let _ = tx.send(Event::FetchComplete).await;
        },
        async {
            let _ = tx.send(Event::FetchStarted).await;
            poll_positions(client, tx).await;
            let _ = tx.send(Event::FetchComplete).await;
        },
        async {
            let _ = tx.send(Event::FetchStarted).await;
            poll_orders(client, tx).await;
            let _ = tx.send(Event::FetchComplete).await;
        },
        async {
            let _ = tx.send(Event::FetchStarted).await;
            poll_clock(client, tx).await;
            let _ = tx.send(Event::FetchComplete).await;
        },
        async {
            let _ = tx.send(Event::FetchStarted).await;
            poll_watchlist(client, tx, selection).await;
            let _ = tx.send(Event::FetchComplete).await;
        },
    );
}

async fn poll_account(client: &AlpacaClient, tx: &Sender<Event>) {
    match client.get_account().await {
        Ok(a) => {
            let _ = tx.send(Event::AccountUpdated(a)).await;
        }
        Err(e) => {
            tracing::warn!("Account poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!("Account error: {}", e)))
                .await;
        }
    }
}

async fn poll_positions(client: &AlpacaClient, tx: &Sender<Event>) {
    match client.get_positions().await {
        Ok(p) => {
            let _ = tx.send(Event::PositionsUpdated(p)).await;
        }
        Err(e) => {
            tracing::warn!("Positions poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!("Positions error: {}", e)))
                .await;
        }
    }
}

/// Every open order and the most recently closed ones, newest first. Reading all
/// of `"all"` would fetch the whole order history on each refresh.
async fn fetch_orders(client: &AlpacaClient) -> Result<Vec<Order>> {
    let open = client.get_orders("open").await?;
    // Asked second, so an order that closes in between appears in both.
    let (mut orders, _) = client.get_closed_orders(RECENT_CLOSED_ORDERS, 1).await?;
    let closed: HashSet<_> = orders.iter().map(|o| o.id).collect();
    orders.extend(open.into_iter().filter(|o| !closed.contains(&o.id)));
    orders.sort_by_key(|o| {
        Reverse(
            o.submitted_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok()),
        )
    });
    Ok(orders)
}

async fn poll_orders(client: &AlpacaClient, tx: &Sender<Event>) {
    match fetch_orders(client).await {
        Ok(o) => {
            let _ = tx.send(Event::OrdersUpdated(o)).await;
        }
        Err(e) => {
            tracing::warn!("Orders poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!("Orders error: {}", e)))
                .await;
        }
    }
}

async fn poll_clock(client: &AlpacaClient, tx: &Sender<Event>) {
    match client.get_clock().await {
        Ok(c) => {
            let _ = tx.send(Event::ClockUpdated(c)).await;
        }
        Err(e) => {
            tracing::warn!("Clock poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!(
                    "Clock error, session may be stale: {}",
                    e
                )))
                .await;
        }
    }
}

/// Fetch the watchlist the user has selected (the first one when none is
/// selected or the selection no longer exists), after reporting every list so
/// the UI can cycle between them.
async fn poll_watchlist(client: &AlpacaClient, tx: &Sender<Event>, selection: &WatchlistSelection) {
    if client.is_paper() {
        let _ = tx.send(Event::WatchlistUnavailable).await;
        return;
    }
    let summaries = match client.list_watchlists().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("Watchlist list poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!("Watchlist error: {}", e)))
                .await;
            return;
        }
    };
    let _ = tx.send(Event::WatchlistsListed(summaries.clone())).await;
    let wanted = selection.get();
    let Some(target) = wanted
        .and_then(|id| summaries.iter().find(|s| s.id == id))
        .or_else(|| summaries.first())
    else {
        return;
    };
    match client.get_watchlist(target.id).await {
        Ok(w) => {
            let symbols: Vec<String> = w.assets.iter().map(|a| a.symbol.clone()).collect();
            let _ = tx.send(Event::WatchlistUpdated(w)).await;
            poll_snapshots(client, tx, &symbols).await;
        }
        Err(e) => {
            tracing::warn!("Watchlist poll failed: {:#}", e);
            let _ = tx
                .send(Event::StatusMsg(format!("Watchlist error: {}", e)))
                .await;
        }
    }
}

async fn poll_snapshots(client: &AlpacaClient, tx: &Sender<Event>, symbols: &[String]) {
    if symbols.is_empty() {
        return;
    }
    match client.get_snapshots(symbols).await {
        Ok(snapshots) => {
            let _ = tx.send(Event::SnapshotsUpdated(snapshots)).await;
        }
        Err(e) => {
            tracing::warn!("Snapshots unavailable: {}", e);
        }
    }
}

async fn poll_portfolio_history(client: &AlpacaClient, tx: &Sender<Event>) {
    match client.get_portfolio_history("1D", "1Min").await {
        Ok(h) => {
            let data: Vec<f64> = h.equity.into_iter().flatten().collect();
            if !data.is_empty() {
                let _ = tx.send(Event::PortfolioHistoryLoaded(data)).await;
            }
        }
        Err(e) => {
            tracing::warn!("Portfolio history unavailable: {}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::AlpacaClient;
    use crate::config::{AlpacaConfig, AlpacaEnv};
    use crate::events::Event;
    use crate::types::WatchlistId;
    use serde_json::json;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_config(base_url: String) -> AlpacaConfig {
        AlpacaConfig {
            base_url,
            key: "PKTEST".into(),
            secret: "secret".into(),
            env: AlpacaEnv::Paper,
            dry_run: false,
            data_feed: Default::default(),
        }
    }

    fn live_test_config(base_url: String) -> AlpacaConfig {
        AlpacaConfig {
            base_url,
            key: "AKTEST".into(),
            secret: "secret".into(),
            env: AlpacaEnv::Live,
            dry_run: false,
            data_feed: Default::default(),
        }
    }

    async fn mount_all(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "100000", "buying_power": "200000",
                "cash": "100000", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false,
                "next_open": "2026-05-12T13:30:00Z",
                "next_close": "2026-05-12T20:00:00Z",
                "timestamp": "2026-05-11T12:00:00Z"
            })))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-id-1"), "name": "Primary"}
            ])))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-id-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-id-1"), "name": "Primary", "assets": []
            })))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/stocks/snapshots"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "equity": [100000.0, 100100.5, null, 100200.0],
                "timestamp": [1000, 1060, 1120, 1180],
                "profit_loss": [0.0, 100.5, null, 200.0],
                "profit_loss_pct": [0.0, 0.001, null, 0.002],
                "base_value": 100000.0,
                "timeframe": "1Min"
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn poll_once_sends_all_five_event_types() {
        let server = MockServer::start().await;
        mount_all(&server).await;

        // Use live config so the watchlist API call is made (paper mode skips it).
        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let mut events = vec![];
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }

        assert!(
            events.iter().any(|e| matches!(e, Event::AccountUpdated(_))),
            "missing AccountUpdated"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::PositionsUpdated(_))),
            "missing PositionsUpdated"
        );
        assert!(
            events.iter().any(|e| matches!(e, Event::OrdersUpdated(_))),
            "missing OrdersUpdated"
        );
        assert!(
            events.iter().any(|e| matches!(e, Event::ClockUpdated(_))),
            "missing ClockUpdated"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "missing WatchlistUpdated"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::PortfolioHistoryLoaded(_))),
            "missing PortfolioHistoryLoaded"
        );
    }

    #[tokio::test]
    async fn poll_once_account_error_sends_status_msg() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Account error"))));
    }

    #[tokio::test]
    async fn poll_once_empty_watchlist_list_skips_watchlist_fetch() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "0", "buying_power": "0",
                "cash": "0", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false, "next_open": "", "next_close": "", "timestamp": ""
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(!events
            .iter()
            .any(|e| matches!(e, Event::WatchlistUpdated(_))));
    }

    #[tokio::test]
    async fn run_cancels_cleanly() {
        let server = MockServer::start().await;
        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, _rx) = mpsc::channel(32);
        let cancel = CancellationToken::new();
        let notify = Arc::new(Notify::new());

        let cancel_clone = cancel.clone();
        let handle = tokio::spawn(run(
            tx,
            cancel_clone,
            client,
            notify,
            AppPrefs::default(),
            WatchlistSelection::default(),
        ));

        // Cancel immediately and wait — should not hang
        cancel.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("run() did not exit within 2 seconds")
            .unwrap();
    }

    #[tokio::test]
    async fn poll_once_sends_portfolio_history_with_nulls_filtered() {
        let server = MockServer::start().await;
        mount_all(&server).await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let history_event = events
            .iter()
            .find_map(|e| {
                if let Event::PortfolioHistoryLoaded(data) = e {
                    Some(data)
                } else {
                    None
                }
            })
            .expect("PortfolioHistoryLoaded should be emitted");

        // mount_all provides [100000.0, 100100.5, null, 100200.0]
        // null is filtered out → 3 values
        assert_eq!(history_event.len(), 3);
        assert!((history_event[0] - 100000.0).abs() < 0.01);
        assert!((history_event[1] - 100100.5).abs() < 0.01);
        assert!((history_event[2] - 100200.0).abs() < 0.01);
    }

    #[tokio::test]
    async fn poll_once_portfolio_history_error_is_silently_ignored() {
        let server = MockServer::start().await;
        mount_all(&server).await;

        // Override portfolio history with a 500 error by pointing at a fresh server
        // that has no mocks (all unmocked paths → wiremock returns 404).
        // We only need to confirm no PortfolioHistoryLoaded arrives when the call fails.
        let err_server = MockServer::start().await;
        // Mount all except portfolio history on err_server so other events arrive.
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "100000", "buying_power": "200000",
                "cash": "100000", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&err_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&err_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&err_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false, "next_open": "", "next_close": "", "timestamp": ""
            })))
            .mount(&err_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&err_server)
            .await;
        // No mock for /account/portfolio/history → wiremock returns 500-ish

        let client = Arc::new(AlpacaClient::new(test_config(err_server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::PortfolioHistoryLoaded(_))),
            "portfolio history error must not emit PortfolioHistoryLoaded"
        );
    }

    #[tokio::test]
    async fn poll_once_portfolio_history_all_null_does_not_emit_event() {
        let server = MockServer::start().await;

        // Minimal mocks so poll_all doesn't fail loudly
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "0", "buying_power": "0",
                "cash": "0", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false, "next_open": "", "next_close": "", "timestamp": ""
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        // All equity values are null (market closed all day)
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "equity": [null, null, null],
                "timestamp": [1000, 1060, 1120],
                "profit_loss": [null, null, null],
                "profit_loss_pct": [null, null, null],
                "base_value": 0.0,
                "timeframe": "1Min"
            })))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::PortfolioHistoryLoaded(_))),
            "all-null equity must not emit PortfolioHistoryLoaded"
        );
    }

    #[tokio::test]
    async fn poll_watchlist_with_symbols_emits_snapshots_updated() {
        use wiremock::matchers::query_param;

        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-snap-1"), "name": "Snap Test"}
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-snap-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-snap-1"),
                "name": "Snap Test",
                "assets": [
                    {
                        "id": crate::types::fixture_uuid("asset-aapl"),
                        "symbol": "AAPL",
                        "name": "Apple Inc",
                        "exchange": "NASDAQ",
                        "class": "us_equity",
                        "tradable": true,
                        "shortable": true,
                        "fractionable": true,
                        "easy_to_borrow": true
                    }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/stocks/snapshots"))
            .and(query_param("symbols", "AAPL"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "AAPL": {
                    "dailyBar": { "c": 175.5, "v": 1234567.0 },
                    "prevDailyBar": { "c": 170.0, "v": 987654.0 }
                }
            })))
            .mount(&server)
            .await;

        // Use live config so the watchlist API call is actually made.
        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();

        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "must emit WatchlistUpdated"
        );
        let snap_event = events
            .iter()
            .find_map(|e| {
                if let Event::SnapshotsUpdated(s) = e {
                    Some(s)
                } else {
                    None
                }
            })
            .expect("must emit SnapshotsUpdated");

        let aapl = snap_event.get("AAPL").expect("AAPL snapshot expected");
        let daily = aapl.daily_bar.as_ref().expect("dailyBar expected");
        assert!((daily.v - 1_234_567.0).abs() < 1.0);
        let prev = aapl.prev_daily_bar.as_ref().expect("prevDailyBar expected");
        assert!((prev.c - 170.0).abs() < 0.01);
    }

    #[tokio::test]
    async fn poll_watchlist_in_paper_mode_emits_unavailable_without_http_call() {
        // The mock server has no mounts — any HTTP hit would be an unexpected request.
        let server = MockServer::start().await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();

        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUnavailable)),
            "paper mode must emit WatchlistUnavailable"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "paper mode must not emit WatchlistUpdated"
        );

        // No HTTP calls should have been made — wiremock records unexpected requests.
        let unexpected = server.received_requests().await.unwrap();
        assert!(
            unexpected.is_empty(),
            "paper mode must not make any HTTP requests, got: {unexpected:?}"
        );
    }

    // ── Error-path tests ──────────────────────────────────────────────────────

    #[tokio::test]
    async fn poll_positions_error_emits_status_msg() {
        let server = MockServer::start().await;

        // Override positions with 500 — must be mounted before generic success mocks.
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        // Remaining endpoints succeed so poll_all doesn't blow up on other calls.
        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "0", "buying_power": "0",
                "cash": "0", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false, "next_open": "", "next_close": "", "timestamp": ""
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "equity": [], "timestamp": [], "profit_loss": [],
                "profit_loss_pct": [], "base_value": 0.0, "timeframe": "1Min"
            })))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Positions error"))),
            "HTTP 500 on /positions must emit StatusMsg containing 'Positions error'; got: {events:?}"
        );
    }

    #[tokio::test]
    async fn poll_clock_error_emits_status_msg() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(4);
        poll_clock(&client, &tx).await;

        let event = rx.try_recv();
        assert!(
            matches!(&event, Ok(Event::StatusMsg(m)) if m.contains("session may be stale")),
            "got: {event:?}"
        );
    }

    #[tokio::test]
    async fn poll_orders_error_emits_status_msg() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE", "equity": "0", "buying_power": "0",
                "cash": "0", "long_market_value": "0",
                "daytrade_count": 0, "pattern_day_trader": false, "currency": "USD"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/positions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/clock"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_open": false, "next_open": "", "next_close": "", "timestamp": ""
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "equity": [], "timestamp": [], "profit_loss": [],
                "profit_loss_pct": [], "base_value": 0.0, "timeframe": "1Min"
            })))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_once(tx, client, WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Orders error"))),
            "HTTP 500 on /orders must emit StatusMsg containing 'Orders error'; got: {events:?}"
        );
    }

    #[tokio::test]
    async fn poll_watchlist_list_error_emits_status_msg() {
        let server = MockServer::start().await;

        // Watchlist list endpoint returns 500.
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        // Use live config so poll_watchlist actually calls the API.
        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Watchlist error"))),
            "HTTP 500 on /watchlists list must emit StatusMsg containing 'Watchlist error'; got: {events:?}"
        );
    }

    #[tokio::test]
    async fn poll_watchlist_empty_list_returns_early_without_get_call() {
        let server = MockServer::start().await;

        // List returns empty array → should return early, never call /watchlists/:id.
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;

        // Use live config so watchlist polling is attempted.
        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        // No WatchlistUpdated (returned early) and no error status.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "empty watchlist list must not emit WatchlistUpdated"
        );
        assert!(
            !events.iter().any(|e| matches!(e, Event::StatusMsg(_))),
            "empty watchlist list must not emit any StatusMsg; got: {events:?}"
        );

        // Confirm no GET /watchlists/:id was made (only the list endpoint was hit).
        let requests = server.received_requests().await.unwrap();
        assert!(
            requests.iter().all(|r| r.url.path() == "/watchlists"),
            "only /watchlists should have been called; got: {requests:?}"
        );
    }

    #[tokio::test]
    async fn poll_watchlist_get_error_emits_status_msg() {
        let server = MockServer::start().await;

        // List returns one watchlist entry …
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-err-1"), "name": "Primary"}
            ])))
            .mount(&server)
            .await;

        // … but fetching the detail returns 500.
        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-err-1")
            )))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Watchlist error"))),
            "HTTP 500 on /watchlists/:id must emit StatusMsg containing 'Watchlist error'; got: {events:?}"
        );
    }

    #[tokio::test]
    async fn poll_snapshots_error_does_not_emit_status_msg_or_panic() {
        let server = MockServer::start().await;

        // Watchlist list and detail succeed and return an asset so snapshots is triggered.
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-snap-err"), "name": "Primary"}
            ])))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-snap-err")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": crate::types::fixture_uuid("wl-snap-err"),
                "name": "Primary",
                "assets": [
                    {
                        "id": crate::types::fixture_uuid("asset-aapl"),
                        "symbol": "AAPL",
                        "name": "Apple Inc",
                        "exchange": "NASDAQ",
                        "class": "us_equity",
                        "tradable": true,
                        "shortable": true,
                        "fractionable": true,
                        "easy_to_borrow": true
                    }
                ]
            })))
            .mount(&server)
            .await;

        // Snapshots endpoint returns 500 — should be silently logged (tracing::warn), no panic.
        Mock::given(method("GET"))
            .and(path("/stocks/snapshots"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = Arc::new(AlpacaClient::new(live_test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, &WatchlistSelection::default()).await;

        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();

        // WatchlistUpdated must still arrive (the snapshot failure is non-fatal).
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "WatchlistUpdated must still be emitted even when snapshots fail; got: {events:?}"
        );
        // No SnapshotsUpdated because the call failed.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::SnapshotsUpdated(_))),
            "SnapshotsUpdated must not be emitted after 500 error; got: {events:?}"
        );
        // No StatusMsg — snapshot errors are only logged, never surfaced to the user.
        assert!(
            !events.iter().any(|e| matches!(e, Event::StatusMsg(_))),
            "snapshots error must not emit any StatusMsg; got: {events:?}"
        );
    }

    // ── multiple watchlists ──────────────────────────────────────────────────

    async fn mount_two_lists(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": crate::types::fixture_uuid("wl-a"), "name": "Alpha"},
                {"id": crate::types::fixture_uuid("wl-b"), "name": "Beta"}
            ])))
            .mount(server)
            .await;
        for (id, name) in [("wl-a", "Alpha"), ("wl-b", "Beta")] {
            Mock::given(method("GET"))
                .and(path(format!(
                    "/watchlists/{}",
                    crate::types::fixture_uuid(id)
                )))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    json!({"id": crate::types::fixture_uuid(id), "name": name, "assets": []}),
                ))
                .mount(server)
                .await;
        }
    }

    /// Run one watchlist poll and return the events plus the paths requested.
    async fn poll_with(
        server: &MockServer,
        selection: &WatchlistSelection,
    ) -> (Vec<Event>, Vec<String>) {
        let client = AlpacaClient::new(live_test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(32);
        poll_watchlist(&client, &tx, selection).await;
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let paths = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.url.path().to_string())
            .collect();
        (events, paths)
    }

    fn updated_id(events: &[Event]) -> Option<WatchlistId> {
        events.iter().find_map(|e| match e {
            Event::WatchlistUpdated(w) => Some(w.id),
            _ => None,
        })
    }

    fn listed_ids(events: &[Event]) -> Option<Vec<WatchlistId>> {
        events.iter().rev().find_map(|e| match e {
            Event::WatchlistsListed(l) => Some(l.iter().map(|s| s.id).collect()),
            _ => None,
        })
    }

    #[tokio::test]
    async fn poll_watchlist_fetches_the_selected_list_and_reports_all_lists() {
        let server = MockServer::start().await;
        mount_two_lists(&server).await;
        let selection = WatchlistSelection::default();
        selection.set(Some(WatchlistId::from_name("wl-b")));

        let (events, paths) = poll_with(&server, &selection).await;

        assert_eq!(
            listed_ids(&events),
            Some(vec![
                WatchlistId::from_name("wl-a"),
                WatchlistId::from_name("wl-b")
            ])
        );
        assert_eq!(updated_id(&events), Some(WatchlistId::from_name("wl-b")));
        assert!(paths.contains(&format!(
            "/watchlists/{}",
            crate::types::fixture_uuid("wl-b")
        )));
        assert!(
            !paths.contains(&format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-a")
            )),
            "only the selected list is fetched; got: {paths:?}"
        );
    }

    #[tokio::test]
    async fn poll_watchlist_without_a_selection_uses_the_first_list() {
        let server = MockServer::start().await;
        mount_two_lists(&server).await;
        let (events, _) = poll_with(&server, &WatchlistSelection::default()).await;
        assert_eq!(updated_id(&events), Some(WatchlistId::from_name("wl-a")));
    }

    #[tokio::test]
    async fn poll_watchlist_falls_back_to_the_first_list_when_the_selection_is_gone() {
        let server = MockServer::start().await;
        mount_two_lists(&server).await;
        let selection = WatchlistSelection::default();
        selection.set(Some(WatchlistId::from_name("deleted-list")));

        let (events, paths) = poll_with(&server, &selection).await;

        assert_eq!(updated_id(&events), Some(WatchlistId::from_name("wl-a")));
        assert!(!paths
            .iter()
            .any(|p| p.contains(&crate::types::fixture_uuid("deleted-list"))));
    }

    #[tokio::test]
    async fn poll_watchlist_with_a_single_list_reports_it_and_fetches_it() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!([{"id": crate::types::fixture_uuid("only"), "name": "Only"}]),
                ),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("only")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id": crate::types::fixture_uuid("only"), "name": "Only", "assets": []}),
            ))
            .mount(&server)
            .await;

        let (events, _) = poll_with(&server, &WatchlistSelection::default()).await;

        assert_eq!(
            listed_ids(&events),
            Some(vec![WatchlistId::from_name("only")])
        );
        assert_eq!(updated_id(&events), Some(WatchlistId::from_name("only")));
    }

    #[tokio::test]
    async fn poll_watchlist_with_no_lists_reports_an_empty_list_and_fetches_nothing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/watchlists"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        let selection = WatchlistSelection::default();
        selection.set(Some(WatchlistId::from_name("wl-a")));

        let (events, paths) = poll_with(&server, &selection).await;

        assert_eq!(listed_ids(&events), Some(vec![]));
        assert_eq!(updated_id(&events), None);
        assert_eq!(paths, vec!["/watchlists".to_string()]);
    }

    /// Wait (up to 5 s) for an event satisfying `want`; panics if none arrives.
    async fn wait_for(rx: &mut mpsc::Receiver<Event>, want: impl Fn(&Event) -> bool) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let event = rx.recv().await.expect("channel closed before the event");
                if want(&event) {
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for the expected event");
    }

    #[tokio::test]
    async fn run_polls_on_start_and_again_when_a_refresh_is_requested() {
        let server = MockServer::start().await;
        mount_all(&server).await;
        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (tx, mut rx) = mpsc::channel(256);
        let cancel = CancellationToken::new();
        let notify = Arc::new(Notify::new());

        let handle = tokio::spawn(run(
            tx,
            cancel.clone(),
            client,
            notify.clone(),
            AppPrefs::default(),
            WatchlistSelection::default(),
        ));

        // The first interval tick polls straight away.
        wait_for(&mut rx, |e| matches!(e, Event::ClockUpdated(_))).await;

        // A refresh request polls again and then clears the status line.
        notify.notify_one();
        wait_for(
            &mut rx,
            |e| matches!(e, Event::StatusMsg(m) if m.is_empty()),
        )
        .await;

        cancel.cancel();
        handle.await.unwrap();
    }

    // ── orders refresh ────────────────────────────────────────────────────

    fn order_body(id: &str, status: &str, submitted_at: &str) -> serde_json::Value {
        json!({
            "id": crate::types::fixture_uuid(id), "symbol": "AAPL", "side": "buy",
            "order_type": "stop", "status": status, "submitted_at": submitted_at,
            "filled_qty": "0", "time_in_force": "gtc"
        })
    }

    async fn mount_orders(server: &MockServer, status: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param("status", status))
            .respond_with(response)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn orders_refresh_merges_open_and_recently_closed_newest_first() {
        let server = MockServer::start().await;
        let open = vec![
            order_body("filled-since", "new", "2026-03-03T10:00:00Z"),
            order_body("old-stop", "new", "2025-01-01T10:00:00Z"),
        ];
        let closed = vec![
            order_body("filled-since", "filled", "2026-03-03T10:00:00Z"),
            order_body("recent", "canceled", "2026-03-02T10:00:00.5Z"),
        ];
        mount_orders(
            &server,
            "open",
            ResponseTemplate::new(200).set_body_json(open),
        )
        .await;
        mount_orders(
            &server,
            "closed",
            ResponseTemplate::new(200).set_body_json(closed),
        )
        .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let orders = fetch_orders(&client).await.unwrap();

        let got: Vec<_> = orders.iter().map(|o| (o.id, o.status.as_str())).collect();
        let id = crate::types::OrderId::from_name;
        assert_eq!(
            got,
            [
                // Closed between the two requests: the newer answer wins.
                (id("filled-since"), "filled"),
                (id("recent"), "canceled"),
                (id("old-stop"), "new"),
            ]
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn orders_refresh_fails_whole_when_either_request_fails() {
        for failing in ["open", "closed"] {
            let server = MockServer::start().await;
            for status in ["open", "closed"] {
                let response = if status == failing {
                    ResponseTemplate::new(422)
                } else {
                    ResponseTemplate::new(200).set_body_json(Vec::<serde_json::Value>::new())
                };
                mount_orders(&server, status, response).await;
            }

            let client = AlpacaClient::new(test_config(server.uri()));
            let err = fetch_orders(&client).await.unwrap_err();

            assert_eq!(err.status(), Some(422), "{failing}");
        }
    }
}
