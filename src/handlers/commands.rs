use std::sync::Arc;

use tokio::sync::{mpsc::Receiver, mpsc::Sender, Notify};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, instrument, warn};

use crate::client::AlpacaClient;
use crate::commands::Command;

use crate::events::Event;
use crate::types::{OrderRequest, StopLossLeg, TakeProfitLeg, TimeInForce};

/// Status text after a bulk import, e.g. `"Added 3 symbols, 1 duplicate skipped"`.
fn import_summary(added: usize, duplicates: usize, invalid: usize) -> String {
    let noun = if added == 1 { "symbol" } else { "symbols" };
    let mut skipped = Vec::new();
    if duplicates > 0 {
        let noun = if duplicates == 1 {
            "duplicate"
        } else {
            "duplicates"
        };
        skipped.push(format!("{duplicates} {noun}"));
    }
    if invalid > 0 {
        skipped.push(format!("{invalid} invalid"));
    }
    if skipped.is_empty() {
        format!("Added {added} {noun}")
    } else {
        format!("Added {added} {noun}, {} skipped", skipped.join(", "))
    }
}

/// Number of headlines requested per symbol.
const NEWS_LIMIT: u32 = 10;

/// Closed orders requested per page; 500 is the most Alpaca allows.
const HISTORY_PAGE_SIZE: u32 = 500;

/// Most pages read for the trade history (10,000 orders), so a very old
/// account cannot keep the request running indefinitely.
const HISTORY_MAX_PAGES: u32 = 20;

/// Exposed for testing — executes a single command without the loop.
#[cfg(test)]
pub(crate) async fn execute_one(
    cmd: Command,
    tx: &Sender<Event>,
    client: &AlpacaClient,
    refresh_notify: &Notify,
) {
    handle(cmd, tx, client, refresh_notify).await;
}

pub async fn run(
    mut rx: Receiver<Command>,
    tx: Sender<Event>,
    client: Arc<AlpacaClient>,
    refresh_notify: Arc<Notify>,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            Some(cmd) = rx.recv() => {
                handle(cmd, &tx, &client, &refresh_notify).await;
            }
            _ = cancel.cancelled() => break,
        }
    }
}

#[instrument(skip(tx, client, refresh_notify))]
async fn handle(cmd: Command, tx: &Sender<Event>, client: &AlpacaClient, refresh_notify: &Notify) {
    match cmd {
        Command::SubmitOrder {
            symbol,
            side,
            order_type,
            qty,
            limit_price,
            stop_price,
            trail_price,
            trail_percent,
            time_in_force,
            extended_hours,
            take_profit_price,
            stop_loss_price,
            stop_loss_limit_price,
        } => {
            if client.is_dry_run() {
                let price_display = limit_price
                    .map(|p| format!(" @ limit ${p}"))
                    .unwrap_or_default();
                let qty_display = qty.map_or_else(|| "?".to_string(), |q| q.to_string());
                let bracket_display = if let Some(tp) = take_profit_price {
                    format!(
                        " [bracket TP:{tp} SL:{}]",
                        stop_loss_price.map(|p| p.to_string()).unwrap_or_default()
                    )
                } else {
                    String::new()
                };
                let msg = format!(
                    "[DRY-RUN] Order NOT sent: {symbol} {side} {qty_display}{price_display}{bracket_display}"
                );
                info!(symbol = %symbol, side = %side, "dry-run: skipping order submission");
                let _ = tx.send(Event::StatusMsg(msg)).await;
                return;
            }
            let tif = match time_in_force.as_str() {
                "gtc" => TimeInForce::Gtc,
                _ => TimeInForce::Day,
            };
            let (order_class, take_profit, stop_loss) =
                if let (Some(tp), Some(sl)) = (take_profit_price, stop_loss_price) {
                    (
                        Some("bracket".into()),
                        Some(TakeProfitLeg { limit_price: tp }),
                        Some(StopLossLeg {
                            stop_price: sl,
                            limit_price: stop_loss_limit_price,
                        }),
                    )
                } else {
                    (None, None, None)
                };
            let req = OrderRequest {
                client_order_id: None,
                symbol: symbol.clone(),
                qty,
                notional: None,
                side,
                order_type,
                time_in_force: tif.as_str().into(),
                limit_price,
                stop_price,
                trail_price,
                trail_percent,
                extended_hours: if extended_hours { Some(true) } else { None },
                order_class,
                take_profit,
                stop_loss,
            };
            info!(symbol = %symbol, "submitting order");
            match client.submit_order(&req).await {
                Ok(o) => {
                    info!(order_id = %o.id, status = %o.status, "order accepted");
                    let _ = tx.send(Event::StatusMsg("Order submitted".into())).await;
                }
                Err(e) => {
                    error!(error = %e, "order submission failed");
                    let _ = tx.send(Event::StatusMsg(format!("Order error: {e}"))).await;
                }
            }
            refresh_notify.notify_one();
        }

        Command::CancelOrder(id) => {
            info!(order_id = %id, "cancelling order");
            match client.cancel_order(id).await {
                Ok(_) => {
                    info!(order_id = %id, "order cancelled");
                    let _ = tx.send(Event::StatusMsg("Order cancelled".into())).await;
                }
                Err(e) => {
                    warn!(error = %e, order_id = %id, "cancel failed (may already be filled)");
                    let _ = tx
                        .send(Event::StatusMsg(format!("Cancel error: {e}")))
                        .await;
                }
            }
            refresh_notify.notify_one();
        }

        Command::AddToWatchlist {
            watchlist_id,
            symbol,
        } => {
            info!(symbol = %symbol, "adding to watchlist");
            match client.add_to_watchlist(watchlist_id, &symbol).await {
                Ok(wl) => {
                    info!(symbol = %symbol, "added to watchlist");
                    let _ = tx.send(Event::WatchlistUpdated(wl)).await;
                    let _ = tx.send(Event::StatusMsg(format!("Added {symbol}"))).await;
                }
                Err(e) => {
                    error!(error = %e, "add to watchlist failed");
                    let _ = tx
                        .send(Event::StatusMsg(format!("Watchlist error: {e}")))
                        .await;
                }
            }
        }

        Command::ImportWatchlist {
            watchlist_id,
            name,
            symbols,
            added,
            duplicates,
            invalid,
        } => {
            info!(
                added,
                duplicates, invalid, "importing symbols into watchlist"
            );
            let refs: Vec<&str> = symbols.iter().map(String::as_str).collect();
            match client
                .replace_watchlist(watchlist_id, Some(&name), &refs)
                .await
            {
                Ok(wl) => {
                    let _ = tx.send(Event::WatchlistUpdated(wl)).await;
                    let _ = tx
                        .send(Event::StatusMsg(import_summary(added, duplicates, invalid)))
                        .await;
                }
                Err(e) => {
                    error!(error = %e, "watchlist import failed");
                    let _ = tx
                        .send(Event::StatusMsg(format!("Watchlist import failed: {e}")))
                        .await;
                }
            }
        }

        Command::RemoveFromWatchlist {
            watchlist_id,
            symbol,
        } => {
            info!(symbol = %symbol, "removing from watchlist");
            match client.remove_from_watchlist(watchlist_id, &symbol).await {
                Ok(wl) => {
                    info!(symbol = %symbol, "removed from watchlist");
                    let _ = tx.send(Event::WatchlistUpdated(wl)).await;
                    let _ = tx.send(Event::StatusMsg(format!("Removed {symbol}"))).await;
                }
                Err(e) => {
                    error!(error = %e, "remove from watchlist failed");
                    let _ = tx
                        .send(Event::StatusMsg(format!("Watchlist error: {e}")))
                        .await;
                }
            }
        }

        Command::FetchIntradayBars(symbol) => {
            info!(symbol = %symbol, "fetching intraday bars");
            match client.get_intraday_bars(&symbol).await {
                Ok(bars) => {
                    let cents: Vec<u64> = bars.iter().map(|b| (b.c * 100.0) as u64).collect();
                    let _ = tx
                        .send(Event::IntradayBarsReceived {
                            symbol,
                            bars: cents,
                        })
                        .await;
                }
                Err(e) => {
                    warn!(error = %e, symbol = %symbol, "intraday bars fetch failed");
                    // Emit an empty result so the UI transitions from "Loading…"
                    // to "No data" rather than spinning forever.
                    let _ = tx
                        .send(Event::IntradayBarsReceived {
                            symbol,
                            bars: vec![],
                        })
                        .await;
                }
            }
        }

        Command::FetchNews(symbol) => {
            info!(symbol = %symbol, "fetching news");
            match client.get_news(&symbol, NEWS_LIMIT).await {
                Ok(articles) => {
                    let _ = tx.send(Event::NewsReceived { symbol, articles }).await;
                }
                Err(e) => {
                    warn!(error = %e, symbol = %symbol, "news fetch failed");
                    let _ = tx.send(Event::NewsFailed(symbol)).await;
                }
            }
        }

        Command::FetchTradeHistory => {
            info!("fetching closed orders for trade history");
            match client
                .get_closed_orders(HISTORY_PAGE_SIZE, HISTORY_MAX_PAGES)
                .await
            {
                Ok((orders, truncated)) => {
                    let _ = tx
                        .send(Event::TradeHistoryLoaded { orders, truncated })
                        .await;
                }
                Err(e) => {
                    warn!(error = %e, "trade history fetch failed");
                    let _ = tx.send(Event::TradeHistoryFailed(format!("{e:#}"))).await;
                }
            }
        }

        Command::FetchEquityChart { period, timeframe } => {
            info!(period = %period, timeframe = %timeframe, "fetching equity chart");
            match client.get_portfolio_history(&period, &timeframe).await {
                Ok(h) => {
                    let _ = tx
                        .send(Event::EquityChartLoaded {
                            period,
                            equity: h.equity,
                            timestamps: h.timestamp,
                        })
                        .await;
                }
                Err(e) => {
                    warn!(error = %e, "equity chart fetch failed");
                    let _ = tx
                        .send(Event::EquityChartFailed {
                            period,
                            message: format!("{e:#}"),
                        })
                        .await;
                }
            }
        }

        Command::FetchPortfolioHistory { period, timeframe } => {
            info!(period = %period, timeframe = %timeframe, "fetching portfolio history");
            match client.get_portfolio_history(&period, &timeframe).await {
                Ok(h) => {
                    let data: Vec<f64> = h.equity.into_iter().flatten().collect();
                    if !data.is_empty() {
                        let _ = tx.send(Event::PortfolioHistoryLoaded(data)).await;
                    }
                }
                Err(e) => {
                    warn!(error = %e, "portfolio history fetch failed");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AlpacaConfig, AlpacaEnv};
    use crate::types::{OrderId, WatchlistId};
    use rust_decimal_macros::dec;
    use serde_json::json;
    use std::sync::Arc;
    use tokio::sync::{mpsc, Notify};
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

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

    fn dry_run_config(base_url: String) -> AlpacaConfig {
        AlpacaConfig {
            base_url,
            key: "PKTEST".into(),
            secret: "secret".into(),
            env: AlpacaEnv::Paper,
            dry_run: true,
            data_feed: Default::default(),
        }
    }

    fn order_response() -> serde_json::Value {
        json!({
            "id": crate::types::fixture_uuid("new-order-id"),
            "symbol": "AAPL",
            "side": "buy",
            "qty": "10",
            "order_type": "limit",
            "limit_price": "185.00",
            "status": "accepted",
            "filled_qty": "0",
            "time_in_force": "day"
        })
    }

    fn watchlist_response() -> serde_json::Value {
        json!({ "id": crate::types::fixture_uuid("wl-1"), "name": "Primary", "assets": [] })
    }

    async fn collect_events(rx: &mut mpsc::Receiver<Event>) -> Vec<Event> {
        let mut events = vec![];
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
        events
    }

    #[tokio::test]
    async fn submit_order_sends_accepted_status() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(order_response()))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "limit".into(),
                qty: Some(dec!(10)),
                limit_price: Some(dec!(185.00)),
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: None,
                stop_loss_price: None,
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m == "Order submitted")),
            "expected 'Order submitted' status"
        );
    }

    #[tokio::test]
    async fn submit_order_api_error_sends_error_status() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "market".into(),
                qty: Some(dec!(5)),
                limit_price: None,
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: None,
                stop_loss_price: None,
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m.contains("Order error"))),
            "expected error status on 500"
        );
    }

    #[tokio::test]
    async fn cancel_order_sends_cancelled_status() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/orders/{}",
                crate::types::fixture_uuid("order-abc")
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::CancelOrder(OrderId::from_name("order-abc")),
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m == "Order cancelled")),
            "expected 'Order cancelled' status"
        );
    }

    #[tokio::test]
    async fn add_to_watchlist_emits_watchlist_updated() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(watchlist_response()))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::AddToWatchlist {
                watchlist_id: WatchlistId::from_name("wl-1"),
                symbol: "NVDA".into(),
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "expected WatchlistUpdated event"
        );
    }

    #[tokio::test]
    async fn remove_from_watchlist_emits_watchlist_updated() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/watchlists/{}/TLRY",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(watchlist_response()))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::RemoveFromWatchlist {
                watchlist_id: WatchlistId::from_name("wl-1"),
                symbol: "TLRY".into(),
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::WatchlistUpdated(_))),
            "expected WatchlistUpdated event"
        );
    }

    #[tokio::test]
    async fn fetch_intraday_bars_emits_intraday_bars_received() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/AMD/bars"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "bars": [
                    {"t": "2026-05-12T13:30:00Z", "o": 141.10, "h": 143.20, "l": 140.85, "c": 142.85, "v": 1000000},
                    {"t": "2026-05-12T13:31:00Z", "o": 142.85, "h": 144.00, "l": 142.50, "c": 143.50, "v": 500000}
                ],
                "symbol": "AMD",
                "next_page_token": null
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::FetchIntradayBars("AMD".into()),
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        let received = events
            .iter()
            .find(|e| matches!(e, Event::IntradayBarsReceived { symbol, .. } if symbol == "AMD"));
        assert!(received.is_some(), "expected IntradayBarsReceived for AMD");
        if let Some(Event::IntradayBarsReceived { bars, .. }) = received {
            assert_eq!(bars.len(), 2);
            assert_eq!(bars[0], 14285); // $142.85 → 14285 cents
            assert_eq!(bars[1], 14350); // $143.50 → 14350 cents
        }
    }

    #[tokio::test]
    async fn fetch_intraday_bars_api_error_emits_empty_event() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stocks/ERR/bars"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::FetchIntradayBars("ERR".into()),
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        // On error an empty IntradayBarsReceived is emitted so the UI
        // transitions from "Loading…" to "No intraday data available".
        let received = events
            .iter()
            .find(|e| matches!(e, Event::IntradayBarsReceived { symbol, .. } if symbol == "ERR"));
        assert!(
            received.is_some(),
            "expected empty IntradayBarsReceived on error"
        );
        if let Some(Event::IntradayBarsReceived { bars, .. }) = received {
            assert!(bars.is_empty(), "error path should emit empty bars");
        }
    }

    /// In dry-run mode, `SubmitOrder` must emit a `[DRY-RUN]` status message
    /// and never contact the Alpaca API (the mock server would panic on an
    /// unexpected request if it did).
    #[tokio::test]
    async fn submit_order_dry_run_does_not_call_api() {
        let server = MockServer::start().await;
        // No mock registered — any HTTP call would cause the mock server to
        // return 404 or panic, surfacing the bug.

        let client = AlpacaClient::new(dry_run_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "limit".into(),
                qty: Some(dec!(10)),
                limit_price: Some(dec!(185.00)),
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: None,
                stop_loss_price: None,
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::StatusMsg(m) if m.contains("[DRY-RUN]") && m.contains("AAPL")
            )),
            "expected [DRY-RUN] status message; got: {events:?}"
        );
        // Verify no real order-submitted message was emitted.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m == "Order submitted")),
            "dry-run must not emit 'Order submitted'"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "dry-run must make zero HTTP requests"
        );
    }

    /// Bracket order with TP+SL is submitted and returns "Order submitted".
    #[tokio::test]
    async fn submit_bracket_order_sends_accepted_status() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(order_response()))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "market".into(),
                qty: Some(dec!(10)),
                limit_price: None,
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: Some(dec!(195.00)),
                stop_loss_price: Some(dec!(170.00)),
                stop_loss_limit_price: Some(dec!(169.00)),
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m == "Order submitted")),
            "expected 'Order submitted' for bracket order; got: {events:?}"
        );
    }

    /// Bracket order with only TP+SL (no SL limit) is submitted successfully.
    #[tokio::test]
    async fn submit_bracket_order_no_sl_limit_sends_accepted_status() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(200).set_body_json(order_response()))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "market".into(),
                qty: Some(dec!(10)),
                limit_price: None,
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: Some(dec!(195.00)),
                stop_loss_price: Some(dec!(170.00)),
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::StatusMsg(m) if m == "Order submitted")),
            "expected 'Order submitted' for bracket order without SL limit"
        );
    }

    /// Dry-run bracket order emits the bracket display in the status message.
    #[tokio::test]
    async fn submit_order_dry_run_bracket_includes_tp_sl_in_message() {
        let server = MockServer::start().await;
        let client = AlpacaClient::new(dry_run_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "AAPL".into(),
                side: "buy".into(),
                order_type: "market".into(),
                qty: Some(dec!(10)),
                limit_price: None,
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "day".into(),
                extended_hours: false,
                take_profit_price: Some(dec!(195.00)),
                stop_loss_price: Some(dec!(170.00)),
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        let msg = events
            .iter()
            .find_map(|e| {
                if let Event::StatusMsg(m) = e {
                    Some(m.as_str())
                } else {
                    None
                }
            })
            .expect("expected a StatusMsg");
        assert!(msg.contains("[DRY-RUN]"), "should have DRY-RUN tag");
        assert!(msg.contains("bracket"), "should mention bracket");
        assert!(msg.contains("195.00"), "should include TP price");
        assert!(msg.contains("170.00"), "should include SL price");
    }

    /// `run()` processes commands until the cancellation token fires.
    #[tokio::test]
    async fn run_exits_on_cancellation() {
        use tokio_util::sync::CancellationToken;

        let server = MockServer::start().await;
        let client = Arc::new(AlpacaClient::new(test_config(server.uri())));
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>(4);
        let (evt_tx, _evt_rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());
        let cancel = CancellationToken::new();

        let cancel_clone = cancel.clone();
        let handle = tokio::spawn(run(cmd_rx, evt_tx, client, notify, cancel_clone));

        // Signal cancellation and wait for the loop to exit.
        cancel.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("run() should exit within 2s after cancellation")
            .expect("run() task should not panic");

        drop(cmd_tx);
    }

    /// Dry-run status message should include order details.
    #[tokio::test]
    async fn submit_order_dry_run_message_includes_order_details() {
        let server = MockServer::start().await;
        let client = AlpacaClient::new(dry_run_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::SubmitOrder {
                symbol: "TSLA".into(),
                side: "sell".into(),
                order_type: "market".into(),
                qty: Some(dec!(5)),
                limit_price: None,
                stop_price: None,
                trail_price: None,
                trail_percent: None,
                time_in_force: "gtc".into(),
                extended_hours: false,
                take_profit_price: None,
                stop_loss_price: None,
                stop_loss_limit_price: None,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        let msg = events.iter().find_map(|e| {
            if let Event::StatusMsg(m) = e {
                Some(m.as_str())
            } else {
                None
            }
        });
        let msg = msg.expect("expected a StatusMsg");
        assert!(
            msg.contains("[DRY-RUN]"),
            "message should have [DRY-RUN] tag"
        );
        assert!(msg.contains("TSLA"), "message should include symbol");
        assert!(msg.contains("sell"), "message should include side");
        assert!(msg.contains('5'), "message should include qty");
    }

    #[tokio::test]
    async fn fetch_news_emits_news_received() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1beta1/news"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "news": [{
                    "headline": "Headline one",
                    "source": "reuters",
                    "created_at": "2026-05-12T13:30:00Z",
                    "url": "https://example.com/1"
                }]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(Command::FetchNews("AAPL".into()), &tx, &client, &notify).await;

        let events = collect_events(&mut rx).await;
        let received: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, Event::NewsReceived { symbol, .. } if symbol == "AAPL"))
            .collect();
        assert_eq!(received.len(), 1, "expected one NewsReceived for AAPL");
        if let Event::NewsReceived { articles, .. } = received[0] {
            assert_eq!(articles.len(), 1);
            assert_eq!(articles[0].headline, "Headline one");
        }
    }

    #[tokio::test]
    async fn fetch_news_api_error_emits_news_failed_not_empty_news() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1beta1/news"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(Command::FetchNews("ERR".into()), &tx, &client, &notify).await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::NewsFailed(s) if s == "ERR")),
            "expected NewsFailed on error"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::NewsReceived { .. })),
            "a failure must not be reported as an empty (cacheable) result"
        );
    }

    #[tokio::test]
    async fn fetch_equity_chart_keeps_none_points_and_timestamps() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .and(wiremock::matchers::query_param("period", "3M"))
            .and(wiremock::matchers::query_param("timeframe", "1D"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "equity": [100.0, null, 102.5],
                "timestamp": [1_700_000_000, 1_700_086_400, 1_700_172_800]
            })))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());
        execute_one(
            Command::FetchEquityChart {
                period: "3M".into(),
                timeframe: "1D".into(),
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::EquityChartLoaded { period, equity, timestamps }
                    if period == "3M"
                        && *equity == vec![Some(100.0), None, Some(102.5)]
                        && timestamps.len() == 3
            )),
            "got {events:?}"
        );
    }

    #[tokio::test]
    async fn fetch_equity_chart_failure_names_the_period() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/account/portfolio/history"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());
        execute_one(
            Command::FetchEquityChart {
                period: "1A".into(),
                timeframe: "1D".into(),
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::EquityChartFailed { period, message } if period == "1A" && message.contains("500")
            )),
            "got {events:?}"
        );
    }

    #[tokio::test]
    async fn fetch_trade_history_emits_the_closed_orders() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .and(wiremock::matchers::query_param("status", "closed"))
            .and(wiremock::matchers::query_param("limit", "500"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "id": crate::types::fixture_uuid("o1"), "symbol": "AAPL", "side": "buy", "order_type": "market",
                    "status": "filled", "submitted_at": "2026-03-01T10:00:00Z",
                    "filled_qty": "1", "filled_avg_price": "100", "time_in_force": "day"
                }])),
            )
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(Command::FetchTradeHistory, &tx, &client, &notify).await;

        let events = collect_events(&mut rx).await;
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::TradeHistoryLoaded { orders, truncated: false } if orders.len() == 1
            )),
            "expected TradeHistoryLoaded with one order, got {events:?}"
        );
    }

    #[tokio::test]
    async fn fetch_trade_history_failure_emits_the_reason() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/orders"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(Command::FetchTradeHistory, &tx, &client, &notify).await;

        let events = collect_events(&mut rx).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::TradeHistoryFailed(m) if m.contains("500"))),
            "expected TradeHistoryFailed mentioning the status, got {events:?}"
        );
        assert!(!events
            .iter()
            .any(|e| matches!(e, Event::TradeHistoryLoaded { .. })));
    }

    #[test]
    fn import_summary_formats_counts_and_pluralisation() {
        assert_eq!(import_summary(1, 0, 0), "Added 1 symbol");
        assert_eq!(import_summary(3, 0, 0), "Added 3 symbols");
        assert_eq!(
            import_summary(3, 1, 0),
            "Added 3 symbols, 1 duplicate skipped"
        );
        assert_eq!(
            import_summary(2, 2, 0),
            "Added 2 symbols, 2 duplicates skipped"
        );
        assert_eq!(
            import_summary(2, 0, 3),
            "Added 2 symbols, 3 invalid skipped"
        );
        assert_eq!(
            import_summary(1, 1, 1),
            "Added 1 symbol, 1 duplicate, 1 invalid skipped"
        );
    }

    #[tokio::test]
    async fn import_watchlist_puts_the_full_list_once_and_reports_the_summary() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .and(wiremock::matchers::body_json(json!({
                "name": "Primary",
                "symbols": ["AAPL", "TSLA", "GOOG"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(watchlist_response()))
            .expect(1)
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::ImportWatchlist {
                watchlist_id: WatchlistId::from_name("wl-1"),
                name: "Primary".into(),
                symbols: vec!["AAPL".into(), "TSLA".into(), "GOOG".into()],
                added: 2,
                duplicates: 1,
                invalid: 0,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::WatchlistUpdated(_))));
        assert!(events.iter().any(|e| matches!(
            e,
            Event::StatusMsg(m) if m == "Added 2 symbols, 1 duplicate skipped"
        )));
    }

    #[tokio::test]
    async fn import_watchlist_api_error_reports_failure_and_does_not_update() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/watchlists/{}",
                crate::types::fixture_uuid("wl-1")
            )))
            .respond_with(ResponseTemplate::new(422))
            .mount(&server)
            .await;

        let client = AlpacaClient::new(test_config(server.uri()));
        let (tx, mut rx) = mpsc::channel(16);
        let notify = Arc::new(Notify::new());

        execute_one(
            Command::ImportWatchlist {
                watchlist_id: WatchlistId::from_name("wl-1"),
                name: "Primary".into(),
                symbols: vec!["ZZZZ".into()],
                added: 1,
                duplicates: 0,
                invalid: 0,
            },
            &tx,
            &client,
            &notify,
        )
        .await;

        let events = collect_events(&mut rx).await;
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::StatusMsg(m) if m.starts_with("Watchlist import failed"))));
        assert!(!events
            .iter()
            .any(|e| matches!(e, Event::WatchlistUpdated(_))));
    }
}
