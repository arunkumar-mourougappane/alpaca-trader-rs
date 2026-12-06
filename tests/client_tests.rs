use alpaca_trader_rs::{
    client::{AlpacaClient, Timeouts},
    config::{AlpacaConfig, AlpacaEnv},
    error::Error,
    prefs::ProxySection,
    retry::RetryPolicy,
    types::{OrderId, OrderRequest, WatchlistId},
};
use rust_decimal_macros::dec;
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wiremock::{
    matchers::{header, method, path, query_param},
    Mock, MockServer, ResponseTemplate,
};

fn test_config(base_url: String) -> AlpacaConfig {
    AlpacaConfig {
        base_url,
        key: "PKTEST000".into(),
        secret: "secret000".into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    }
}

fn account_json() -> serde_json::Value {
    json!({
        "status": "ACTIVE",
        "equity": "100000",
        "buying_power": "200000",
        "cash": "100000",
        "long_market_value": "0",
        "daytrade_count": 0,
        "pattern_day_trader": false,
        "currency": "USD"
    })
}

fn order_json(id: &str) -> serde_json::Value {
    json!({
        "id": alpaca_trader_rs::types::fixture_uuid(id),
        "symbol": "AAPL",
        "side": "buy",
        "qty": "10",
        "order_type": "limit",
        "limit_price": "185.00",
        "status": "accepted",
        "submitted_at": "2026-05-09T10:00:00Z",
        "filled_qty": "0",
        "time_in_force": "day"
    })
}

fn watchlist_json(id: &str) -> serde_json::Value {
    json!({
        "id": alpaca_trader_rs::types::fixture_uuid(id),
        "name": "Primary",
        "assets": [{
            "id": alpaca_trader_rs::types::fixture_uuid("asset-1"),
            "symbol": "AAPL",
            "name": "Apple Inc.",
            "exchange": "NASDAQ",
            "class": "us_equity",
            "tradable": true,
            "shortable": true,
            "fractionable": true,
            "easy_to_borrow": true
        }]
    })
}

// ── auth_headers – invalid credentials (regression for issue #5) ─────────────
//
// Before the fix, HeaderValue::from_str().unwrap() would panic on any key or
// secret that contains non-ASCII, whitespace, or control characters.  Each
// test below constructs a client with a bad credential and asserts that the
// first call returns Err (with a descriptive message) rather than panicking.

fn bad_key_config(base_url: String, key: &str) -> AlpacaConfig {
    AlpacaConfig {
        base_url,
        key: key.into(),
        secret: "good-secret".into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    }
}

fn bad_secret_config(base_url: String, secret: &str) -> AlpacaConfig {
    AlpacaConfig {
        base_url,
        key: "PKTEST000".into(),
        secret: secret.into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    }
}

#[tokio::test]
async fn key_with_trailing_newline_returns_err_not_panic() {
    // Trailing newline is the most common copy-paste mistake.
    let client = AlpacaClient::new(bad_key_config("http://localhost".into(), "PKTEST\n"));
    let result = client.get_account().await;
    assert!(
        result.is_err(),
        "expected Err for key with trailing newline, got Ok"
    );
    let msg = format!("{:#}", result.unwrap_err());
    assert!(
        msg.contains("API key"),
        "error message should mention 'API key', got: {msg}"
    );
}

#[tokio::test]
async fn secret_with_trailing_newline_returns_err_not_panic() {
    let client = AlpacaClient::new(bad_secret_config("http://localhost".into(), "mysecret\n"));
    let result = client.get_account().await;
    assert!(
        result.is_err(),
        "expected Err for secret with trailing newline, got Ok"
    );
    let msg = format!("{:#}", result.unwrap_err());
    assert!(
        msg.contains("API secret"),
        "error message should mention 'API secret', got: {msg}"
    );
}

#[tokio::test]
async fn key_with_non_ascii_returns_err_not_panic() {
    let client = AlpacaClient::new(bad_key_config("http://localhost".into(), "PK\u{00e9}TEST"));
    let result = client.get_account().await;
    assert!(
        result.is_err(),
        "expected Err for key with non-ASCII char, got Ok"
    );
}

#[tokio::test]
async fn key_with_control_character_returns_err_not_panic() {
    // ASCII control character (DEL = 0x7f) is also invalid in an HTTP header.
    let client = AlpacaClient::new(bad_key_config("http://localhost".into(), "PK\x7fTEST"));
    let result = client.get_account().await;
    assert!(
        result.is_err(),
        "expected Err for key with control character, got Ok"
    );
}

#[tokio::test]
async fn key_with_embedded_space_returns_err_not_panic() {
    let client = AlpacaClient::new(bad_key_config("http://localhost".into(), "PK TEST 000"));
    let result = client.get_account().await;
    assert!(
        result.is_err(),
        "expected Err for key with embedded space, got Ok"
    );
}

// ── Auth headers ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn auth_headers_present_on_every_request() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/account"))
        .and(header("APCA-API-KEY-ID", "PKTEST000"))
        .and(header("APCA-API-SECRET-KEY", "secret000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(account_json()))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let result = client.get_account().await;
    assert!(result.is_ok(), "request failed: {:?}", result.err());
}

// ── get_account ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_account_deserializes_all_fields() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/account"))
        .respond_with(ResponseTemplate::new(200).set_body_json(account_json()))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let acc = client.get_account().await.unwrap();

    assert_eq!(acc.status, "ACTIVE");
    assert_eq!(acc.equity, dec!(100000));
    assert_eq!(acc.buying_power, dec!(200000));
    assert_eq!(acc.daytrade_count, Some(0));
    assert_eq!(acc.pattern_day_trader, Some(false));
}

#[tokio::test]
async fn get_account_500_returns_err() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/account"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    assert!(client.get_account().await.is_err());
}

// ── get_positions ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_positions_empty_returns_vec() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/positions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let positions = client.get_positions().await.unwrap();
    assert!(positions.is_empty());
}

#[tokio::test]
async fn get_positions_populated_deserializes() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/positions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "symbol": "AAPL",
            "qty": "10",
            "avg_entry_price": "170.00",
            "current_price": "185.00",
            "market_value": "1850.00",
            "unrealized_pl": "150.00",
            "unrealized_plpc": "0.0882",
            "side": "long"
        }])))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let positions = client.get_positions().await.unwrap();
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].symbol, "AAPL");
    assert_eq!(positions[0].qty, dec!(10));
}

// ── get_orders ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_orders_sends_status_query_param() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/orders"))
        .and(query_param("status", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let result = client.get_orders("all").await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn get_orders_notional_order_qty_is_none() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": alpaca_trader_rs::types::fixture_uuid("o1"),
            "symbol": "AAPL",
            "side": "buy",
            "qty": null,
            "notional": "500",
            "order_type": "market",
            "status": "accepted",
            "filled_qty": "0",
            "time_in_force": "day"
        }])))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let orders = client.get_orders("all").await.unwrap();
    assert!(orders[0].qty.is_none());
    assert_eq!(orders[0].notional, Some(dec!(500)));
}

// ── submit_order ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn submit_order_posts_to_correct_path() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(order_json("new-order-id")))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let req = OrderRequest {
        symbol: "AAPL".into(),
        qty: Some(dec!(10)),
        notional: None,
        side: "buy".into(),
        order_type: "limit".into(),
        time_in_force: "day".into(),
        limit_price: Some(dec!(185.00)),
        ..Default::default()
    };
    let order = client.submit_order(&req).await.unwrap();
    assert_eq!(order.id, OrderId::from_name("new-order-id"));
    assert_eq!(order.symbol, "AAPL");
}

// ── cancel_order ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn cancel_order_sends_delete_to_correct_path() {
    let server = MockServer::start().await;

    Mock::given(method("DELETE"))
        .and(path(format!(
            "/orders/{}",
            alpaca_trader_rs::types::fixture_uuid("order-abc-123")
        )))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let result = client
        .cancel_order(OrderId::from_name("order-abc-123"))
        .await;
    assert!(result.is_ok());
}

// ── get_clock ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_clock_parses_is_open_false() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/clock"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "is_open": false,
            "next_open": "2026-05-12T13:30:00Z",
            "next_close": "2026-05-12T20:00:00Z",
            "timestamp": "2026-05-11T12:00:00Z"
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let clock = client.get_clock().await.unwrap();
    assert!(!clock.is_open);
    assert_eq!(clock.next_open, "2026-05-12T13:30:00Z");
}

// ── list_watchlists ───────────────────────────────────────────────────────────

#[tokio::test]
async fn list_watchlists_returns_summaries_without_assets() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/watchlists"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": alpaca_trader_rs::types::fixture_uuid("wl-1"), "name": "Primary"},
            {"id": alpaca_trader_rs::types::fixture_uuid("wl-2"), "name": "Tech"}
        ])))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let summaries = client.list_watchlists().await.unwrap();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].id, WatchlistId::from_name("wl-1"));
    assert_eq!(summaries[1].name, "Tech");
}

// ── get_watchlist ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_watchlist_returns_full_asset_list() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(format!(
            "/watchlists/{}",
            alpaca_trader_rs::types::fixture_uuid("wl-1")
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(watchlist_json("wl-1")))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let wl = client
        .get_watchlist(WatchlistId::from_name("wl-1"))
        .await
        .unwrap();
    assert_eq!(wl.id, WatchlistId::from_name("wl-1"));
    assert_eq!(wl.assets.len(), 1);
    assert_eq!(wl.assets[0].symbol, "AAPL");
    assert!(wl.assets[0].tradable);
}

// ── add_to_watchlist ──────────────────────────────────────────────────────────

#[tokio::test]
async fn add_to_watchlist_posts_to_correct_path() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path(format!(
            "/watchlists/{}",
            alpaca_trader_rs::types::fixture_uuid("wl-1")
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(watchlist_json("wl-1")))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let wl = client
        .add_to_watchlist(WatchlistId::from_name("wl-1"), "AAPL")
        .await
        .unwrap();
    assert_eq!(wl.id, WatchlistId::from_name("wl-1"));
}

// ── remove_from_watchlist ─────────────────────────────────────────────────────

#[tokio::test]
async fn remove_from_watchlist_deletes_correct_path() {
    let server = MockServer::start().await;

    Mock::given(method("DELETE"))
        .and(path(format!(
            "/watchlists/{}/AAPL",
            alpaca_trader_rs::types::fixture_uuid("wl-1")
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": alpaca_trader_rs::types::fixture_uuid("wl-1"),
            "name": "Primary",
            "assets": []
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let wl = client
        .remove_from_watchlist(WatchlistId::from_name("wl-1"), "AAPL")
        .await
        .unwrap();
    assert!(wl.assets.is_empty());
}

// ── get_snapshots ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_snapshots_returns_snapshot_map() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/stocks/snapshots"))
        .and(query_param("symbols", "AAPL,TSLA"))
        .and(query_param("feed", "iex"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "AAPL": {
                "dailyBar":     { "c": 175.5, "v": 1234567.0 },
                "prevDailyBar": { "c": 170.0, "v":  987654.0 }
            },
            "TSLA": {
                "dailyBar":     { "c": 250.0, "v": 9876543.0 },
                "prevDailyBar": { "c": 245.0, "v": 8765432.0 }
            }
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let symbols = vec!["AAPL".to_string(), "TSLA".to_string()];
    let snapshots = client.get_snapshots(&symbols).await.unwrap();

    assert_eq!(snapshots.len(), 2);

    let aapl = &snapshots["AAPL"];
    let daily = aapl.daily_bar.as_ref().expect("AAPL dailyBar expected");
    assert!((daily.c - 175.5).abs() < 0.01);
    assert!((daily.v - 1_234_567.0).abs() < 1.0);
    let prev = aapl
        .prev_daily_bar
        .as_ref()
        .expect("AAPL prevDailyBar expected");
    assert!((prev.c - 170.0).abs() < 0.01);

    let tsla = &snapshots["TSLA"];
    let tsla_daily = tsla.daily_bar.as_ref().expect("TSLA dailyBar expected");
    assert!((tsla_daily.c - 250.0).abs() < 0.01);
}

#[tokio::test]
async fn get_snapshots_empty_symbols_returns_empty_map() {
    // No HTTP calls should be made when symbols slice is empty
    let server = MockServer::start().await;
    let client = AlpacaClient::new(test_config(server.uri()));
    let result = client.get_snapshots(&[]).await.unwrap();
    assert!(result.is_empty());
}

#[tokio::test]
async fn get_intraday_bars_returns_close_prices() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/stocks/AMD/bars"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "bars": [
                {"t": "2026-05-12T13:30:00Z", "o": 141.10, "h": 143.20, "l": 140.85, "c": 142.85, "v": 28700000},
                {"t": "2026-05-12T13:31:00Z", "o": 142.85, "h": 144.00, "l": 142.50, "c": 143.50, "v": 15000000}
            ],
            "symbol": "AMD",
            "next_page_token": null
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let bars = client.get_intraday_bars("AMD").await.unwrap();

    assert_eq!(bars.len(), 2);
    assert!((bars[0].c - 142.85).abs() < 0.01);
    assert!((bars[1].c - 143.50).abs() < 0.01);
}

#[tokio::test]
async fn get_intraday_bars_empty_returns_empty_vec() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/stocks/UNKNOWN/bars"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "bars": [],
            "symbol": "UNKNOWN",
            "next_page_token": null
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let bars = client.get_intraday_bars("UNKNOWN").await.unwrap();
    assert!(bars.is_empty());
}

// ── is_paper ──────────────────────────────────────────────────────────────────

#[tokio::test]
async fn is_paper_returns_true_for_paper_env() {
    let client = AlpacaClient::new(AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    });
    assert!(client.is_paper());
}

#[tokio::test]
async fn is_paper_returns_false_for_live_env() {
    let client = AlpacaClient::new(AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Live,
        dry_run: false,
        data_feed: Default::default(),
    });
    assert!(!client.is_paper());
}

// ── is_dry_run ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn is_dry_run_returns_true_when_set() {
    let client = AlpacaClient::new(AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Paper,
        dry_run: true,
        data_feed: Default::default(),
    });
    assert!(client.is_dry_run());
}

#[tokio::test]
async fn is_dry_run_returns_false_by_default() {
    let client = AlpacaClient::new(AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    });
    assert!(!client.is_dry_run());
}

#[test]
fn with_dry_run_builder_sets_flag() {
    let config = AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Paper,
        dry_run: false,
        data_feed: Default::default(),
    }
    .with_dry_run(true);
    assert!(config.dry_run, "with_dry_run(true) should set dry_run");
}

#[test]
fn with_dry_run_builder_can_unset_flag() {
    let config = AlpacaConfig {
        base_url: "http://localhost".into(),
        key: "k".into(),
        secret: "s".into(),
        env: AlpacaEnv::Paper,
        dry_run: true,
        data_feed: Default::default(),
    }
    .with_dry_run(false);
    assert!(!config.dry_run, "with_dry_run(false) should clear dry_run");
}

// ── get_news ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn get_news_returns_articles_and_sends_symbol_and_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta1/news"))
        .and(query_param("symbols", "AAPL"))
        .and(query_param("limit", "10"))
        .and(header("APCA-API-KEY-ID", "PKTEST000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "news": [
                {
                    "id": 1,
                    "headline": "Apple beats Q2 earnings estimates",
                    "source": "reuters",
                    "created_at": "2026-05-12T13:30:00Z",
                    "url": "https://example.com/a",
                    "symbols": ["AAPL"]
                },
                {
                    "id": 2,
                    "headline": "iPhone supply chain update",
                    "source": "bloomberg",
                    "created_at": "2026-05-12T11:30:00Z",
                    "url": "https://example.com/b",
                    "symbols": ["AAPL"]
                }
            ],
            "next_page_token": null
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let articles = client.get_news("AAPL", 10).await.unwrap();

    assert_eq!(articles.len(), 2);
    assert_eq!(articles[0].headline, "Apple beats Q2 earnings estimates");
    assert_eq!(articles[0].source, "reuters");
    assert_eq!(articles[0].created_at, "2026-05-12T13:30:00Z");
    assert_eq!(articles[0].url.as_deref(), Some("https://example.com/a"));
}

#[tokio::test]
async fn get_news_tolerates_missing_source_and_url() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta1/news"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "news": [
                {"headline": "Bare article", "created_at": "2026-05-12T13:30:00Z", "url": null}
            ]
        })))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    let articles = client.get_news("AAPL", 5).await.unwrap();

    assert_eq!(articles.len(), 1);
    assert_eq!(articles[0].source, "");
    assert_eq!(articles[0].url, None);
}

#[tokio::test]
async fn get_news_empty_returns_empty_vec() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta1/news"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"news": []})))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    assert!(client.get_news("ZZZZ", 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn get_news_server_error_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta1/news"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let client = AlpacaClient::new(test_config(server.uri()));
    assert!(client.get_news("AAPL", 10).await.is_err());
}

// ── Timeouts ─────────────────────────────────────────────────────────────────

/// Short enough to keep the tests quick, long enough for a local reply.
const SHORT: Timeouts = Timeouts {
    connect: Duration::from_millis(500),
    request: Duration::from_millis(500),
};

fn fast_retries() -> RetryPolicy {
    RetryPolicy {
        base_delay: Duration::from_millis(1),
        ..RetryPolicy::default()
    }
}

fn short_client(base_url: String) -> AlpacaClient {
    AlpacaClient::new(test_config(base_url))
        .with_retry_policy(fast_retries())
        .with_timeouts(SHORT)
        .unwrap()
}

fn stalled() -> ResponseTemplate {
    ResponseTemplate::new(200).set_delay(Duration::from_secs(5))
}

async fn requests_seen(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[test]
fn default_timeouts_are_finite() {
    let t = Timeouts::default();
    assert_eq!(t.connect, Duration::from_secs(10));
    assert_eq!(t.request, Duration::from_secs(30));
}

#[tokio::test]
async fn a_stalled_get_is_retried_then_reported_as_a_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(stalled())
        .mount(&server)
        .await;

    let err = short_client(server.uri()).get_account().await.unwrap_err();

    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
    assert!(err.is_transient());
    assert_eq!(err.status(), None);
    assert!(std::error::Error::source(&err).is_some());
    assert!(err.to_string().starts_with("request timed out"), "{err}");
    assert_eq!(requests_seen(&server).await, 3);
}

#[tokio::test]
async fn a_get_that_stalls_once_succeeds_on_retry() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(stalled())
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(account_json()))
        .mount(&server)
        .await;

    short_client(server.uri()).get_account().await.unwrap();

    assert_eq!(requests_seen(&server).await, 2);
}

#[tokio::test]
async fn a_timed_out_order_submission_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/orders"))
        .respond_with(stalled())
        .mount(&server)
        .await;
    let order = OrderRequest {
        symbol: "AAPL".into(),
        qty: Some(dec!(1)),
        side: "buy".into(),
        order_type: "market".into(),
        time_in_force: "day".into(),
        ..Default::default()
    };

    let err = short_client(server.uri())
        .submit_order(&order)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
    assert_eq!(requests_seen(&server).await, 1);
}

#[tokio::test]
async fn a_timed_out_cancel_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .respond_with(stalled())
        .mount(&server)
        .await;

    let err = short_client(server.uri())
        .cancel_order(OrderId::from_name("order-1"))
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
    assert_eq!(requests_seen(&server).await, 1);
}

#[tokio::test]
async fn a_body_that_stalls_is_a_timeout() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let _ = tcp.read(&mut [0u8; 1024]).await;
        tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let client = short_client(url).with_retry_policy(RetryPolicy::none());

    let err = client.get_account().await.unwrap_err();

    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
}

#[tokio::test]
async fn a_stalled_tls_handshake_hits_the_connect_timeout() {
    // Connections queue on the listener but nothing ever answers them.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let client = AlpacaClient::new(test_config(url))
        .with_retry_policy(RetryPolicy::none())
        .with_timeouts(Timeouts {
            connect: Duration::from_millis(250),
            request: Duration::from_secs(60),
        })
        .unwrap();

    let err = tokio::time::timeout(Duration::from_secs(5), client.get_account())
        .await
        .expect("the connect timeout should fire first")
        .unwrap_err();

    match err {
        Error::Timeout(source) => assert!(source.is_connect(), "{source:?}"),
        other => unreachable!("expected a timeout, got {other:?}"),
    }
}

#[tokio::test]
async fn with_timeouts_keeps_the_proxy() {
    let proxy = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(account_json()))
        .mount(&proxy)
        .await;
    let prefs = ProxySection {
        http: Some(proxy.uri()),
        ..ProxySection::default()
    };

    AlpacaClient::with_proxy(test_config("http://alpaca.test".into()), &prefs)
        .unwrap()
        .with_timeouts(Timeouts::default())
        .unwrap()
        .get_account()
        .await
        .unwrap();

    assert_eq!(requests_seen(&proxy).await, 1);
}

// ── client_order_id ──────────────────────────────────────────────────────────

#[test]
fn client_order_id_is_sent_only_when_set() {
    let unset = serde_json::to_value(OrderRequest::default()).unwrap();
    assert!(unset.get("client_order_id").is_none(), "{unset}");

    let set = serde_json::to_value(OrderRequest {
        client_order_id: Some("rebalance-42".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(set["client_order_id"], "rebalance-42");
}

#[tokio::test]
async fn get_order_by_client_order_id_queries_and_decodes() {
    let server = MockServer::start().await;
    let mut body = order_json("order-1");
    // Characters that must be escaped in a query string.
    body["client_order_id"] = json!("a b&c=1");
    Mock::given(method("GET"))
        .and(path("/orders:by_client_order_id"))
        .and(query_param("client_order_id", "a b&c=1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;

    let order = AlpacaClient::new(test_config(server.uri()))
        .get_order_by_client_order_id("a b&c=1")
        .await
        .unwrap();

    assert_eq!(order.id, OrderId::from_name("order-1"));
    assert_eq!(order.client_order_id.as_deref(), Some("a b&c=1"));
}

#[tokio::test]
async fn get_order_by_client_order_id_reports_a_missing_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"message": "order not found"})),
        )
        .mount(&server)
        .await;

    let err = AlpacaClient::new(test_config(server.uri()))
        .get_order_by_client_order_id("nope")
        .await
        .unwrap_err();

    assert_eq!(err.status(), Some(404));
}
