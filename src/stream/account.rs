//! Account and order update WebSocket stream.
//!
//! Connects to the Alpaca account stream endpoint, authenticates, and
//! forwards [`TradeUpdate`] events to the application event channel.
//! Reconnects automatically with a backoff delay on disconnection.
//!
//! [`TradeUpdate`]: crate::events::Event::TradeUpdate
use std::time::Duration;

use anyhow::Context;
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::Sender;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

use crate::config::AlpacaConfig;
use crate::events::{Event, StreamKind};
use crate::prefs::AppPrefs;
use crate::proxy::{connect_ws, ProxyRules};
use crate::types::Order;

const MAX_BACKOFF_SECS: u64 = 30;
/// How long one attempt may take to connect, log in and subscribe.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Connects to the Alpaca account stream, listens for trade updates (fills,
/// cancels, rejects), and emits `Event::TradeUpdate` on each state change.
///
/// Reconnects automatically with exponential backoff.
pub async fn run(
    tx: Sender<Event>,
    cancel: CancellationToken,
    config: AlpacaConfig,
    prefs: AppPrefs,
) {
    // Derive WebSocket URL from REST base_url:
    //   https://paper-api.alpaca.markets/v2  →  wss://paper-api.alpaca.markets/stream
    let ws_url = config
        .base_url
        .strip_suffix("/v2")
        .unwrap_or(&config.base_url)
        .replace("https://", "wss://")
        + "/stream";

    run_inner(tx, cancel, config, &ws_url, prefs).await
}

async fn run_inner(
    tx: Sender<Event>,
    cancel: CancellationToken,
    config: AlpacaConfig,
    ws_url: &str,
    prefs: AppPrefs,
) {
    let rules = ProxyRules::from_prefs_and_env(&prefs.proxy);
    let base_backoff = prefs.reconnect_backoff_base();
    let max_attempts = prefs.stream.reconnect_max_attempts;
    let mut backoff = base_backoff;
    let mut attempt: u32 = 0;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                info!("account stream shutting down");
                return;
            }
            _ = async {} => {}
        }

        let mut connected = false;
        match run_once(&tx, &cancel, &config, ws_url, &rules, &mut connected).await {
            Ok(_) => return,
            Err(e) => {
                // The limit and the backoff apply to consecutive failures.
                if connected {
                    attempt = 0;
                    backoff = base_backoff;
                }
                attempt += 1;
                if max_attempts > 0 && attempt >= max_attempts {
                    warn!(
                        error = %e,
                        attempts = attempt,
                        "account stream reached max reconnect attempts, giving up"
                    );
                    let _ = tx
                        .send(Event::StreamDisconnected(StreamKind::Account))
                        .await;
                    return;
                }
                warn!(error = %e, backoff_ms = backoff.as_millis(), attempt, "account stream disconnected, reconnecting");
                let _ = tx
                    .send(Event::StreamReconnecting {
                        kind: StreamKind::Account,
                        attempt,
                    })
                    .await;
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    // Jittered so streams that dropped together do not reconnect together.
                    _ = tokio::time::sleep(crate::retry::jittered(backoff, crate::retry::random_u64())) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(MAX_BACKOFF_SECS));
            }
        }
    }
}

async fn run_once(
    tx: &Sender<Event>,
    cancel: &CancellationToken,
    config: &AlpacaConfig,
    ws_url: &str,
    rules: &ProxyRules,
    connected: &mut bool,
) -> anyhow::Result<()> {
    run_once_with_timeout(
        tx,
        cancel,
        config,
        ws_url,
        rules,
        connected,
        CONNECT_TIMEOUT,
    )
    .await
}

/// One connection, from dial to drop. Sets `connected` once the subscription is
/// confirmed.
async fn run_once_with_timeout(
    tx: &Sender<Event>,
    cancel: &CancellationToken,
    config: &AlpacaConfig,
    ws_url: &str,
    rules: &ProxyRules,
    connected: &mut bool,
    connect_timeout: Duration,
) -> anyhow::Result<()> {
    info!(url = ws_url, "connecting to account stream");

    let establish = async {
        let ws = connect_ws(ws_url, rules).await?;
        let (mut write, mut read) = ws.split();
        handshake(&mut write, &mut read, config).await?;
        anyhow::Ok((write, read))
    };
    let (mut write, mut read) = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        result = tokio::time::timeout(connect_timeout, establish) => {
            result.context("timed out connecting to account stream")??
        }
    };
    *connected = true;
    info!("account stream subscribed to trade_updates");
    let _ = tx.send(Event::StreamConnected(StreamKind::Account)).await;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            msg = read.next() => {
                match msg {
                    None => anyhow::bail!("account stream closed"),
                    Some(Err(e)) => anyhow::bail!("account stream error: {e}"),
                    Some(Ok(Message::Text(text))) => {
                        process_message(tx, &text).await;
                    }
                    // The paper endpoint sends the same JSON in binary frames.
                    Some(Ok(Message::Binary(data))) => match std::str::from_utf8(&data) {
                        Ok(text) => process_message(tx, text).await,
                        Err(e) => warn!(error = %e, "account stream binary frame is not UTF-8"),
                    },
                    Some(Ok(Message::Ping(data))) => {
                        write.send(Message::Pong(data)).await?;
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// Authenticates and subscribes to `trade_updates`, returning once the server
/// has confirmed both.
async fn handshake(
    write: &mut (impl Sink<Message, Error = WsError> + Unpin),
    read: &mut (impl Stream<Item = Result<Message, WsError>> + Unpin),
    config: &AlpacaConfig,
) -> anyhow::Result<()> {
    let auth = json!({
        "action": "auth",
        "key": config.key,
        "secret": config.secret
    });
    write.send(Message::Text(auth.to_string().into())).await?;

    let reply = next_reply(read).await?;
    if reply["stream"] != "authorization" || reply["data"]["status"] != "authorized" {
        anyhow::bail!("account stream auth failed: {reply}");
    }

    let listen = json!({
        "action": "listen",
        "data": { "streams": ["trade_updates"] }
    });
    write.send(Message::Text(listen.to_string().into())).await?;

    // A refused `listen` is an `authorization` message whose status still says
    // "authorized", so only a `listening` reply counts.
    let reply = next_reply(read).await?;
    let listening = reply["stream"] == "listening"
        && reply["data"]["streams"]
            .as_array()
            .is_some_and(|streams| streams.iter().any(|s| s == "trade_updates"));
    if !listening {
        anyhow::bail!("account stream listen failed: {reply}");
    }
    Ok(())
}

/// Reads the next JSON message, skipping control frames.
async fn next_reply(
    read: &mut (impl Stream<Item = Result<Message, WsError>> + Unpin),
) -> anyhow::Result<Value> {
    loop {
        match read.next().await {
            None => anyhow::bail!("account stream closed during handshake"),
            Some(Err(e)) => anyhow::bail!("account stream error during handshake: {e}"),
            Some(Ok(msg @ (Message::Text(_) | Message::Binary(_)))) => {
                let text = msg.into_text()?;
                debug!(msg = %text, "account stream handshake reply");
                return Ok(serde_json::from_str(&text)?);
            }
            Some(Ok(_)) => {}
        }
    }
}

#[cfg(test)]
pub(crate) fn parse_trade_update(text: &str) -> Option<(Order, String)> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["stream"] != "trade_updates" {
        return None;
    }
    let event_type = v["data"]["event"].as_str().unwrap_or("").to_string();
    let order = serde_json::from_value::<Order>(v["data"]["order"].clone()).ok()?;
    Some((order, event_type))
}

async fn process_message(tx: &Sender<Event>, text: &str) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if v["stream"] != "trade_updates" {
        return;
    }
    let event_type = v["data"]["event"].as_str().unwrap_or("");
    let order_val = &v["data"]["order"];

    match serde_json::from_value::<Order>(order_val.clone()) {
        Ok(order) => {
            info!(
                order_id = %order.id,
                symbol   = %order.symbol,
                event    = %event_type,
                status   = %order.status,
                "trade update received"
            );
            let _ = tx
                .send(Event::TradeUpdate {
                    order,
                    event_type: event_type.to_string(),
                })
                .await;
        }
        Err(e) => {
            error!(error = %e, event = %event_type, "failed to parse trade update order");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::OrderId;
    use rust_decimal_macros::dec;

    fn trade_update_msg(event: &str, status: &str) -> String {
        format!(
            r#"{{
                "stream": "trade_updates",
                "data": {{
                    "event": "{event}",
                    "order": {{
                        "id": "8df63954-fd4c-532f-a903-1bf0fb49c46a",
                        "symbol": "AAPL",
                        "side": "buy",
                        "qty": "10",
                        "order_type": "limit",
                        "limit_price": "185.00",
                        "status": "{status}",
                        "filled_qty": "0",
                        "time_in_force": "day"
                    }}
                }}
            }}"#
        )
    }

    #[test]
    fn parse_trade_update_fill() {
        let msg = trade_update_msg("fill", "filled");
        let (order, event_type) = parse_trade_update(&msg).expect("should parse");
        assert_eq!(order.id, OrderId::from_name("order-123"));
        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "filled");
        assert_eq!(order.side, "buy");
        assert_eq!(order.qty, Some(dec!(10)));
        assert_eq!(event_type, "fill");
    }

    #[test]
    fn parse_trade_update_canceled() {
        let msg = trade_update_msg("canceled", "canceled");
        let (order, event_type) = parse_trade_update(&msg).expect("should parse");
        assert_eq!(order.status, "canceled");
        assert_eq!(event_type, "canceled");
    }

    #[test]
    fn parse_trade_update_wrong_stream_returns_none() {
        let msg = r#"{"stream":"account_updates","data":{"event":"fill","order":{}}}"#;
        assert!(parse_trade_update(msg).is_none());
    }

    #[test]
    fn parse_trade_update_invalid_json_returns_none() {
        assert!(parse_trade_update("not json").is_none());
    }

    #[test]
    fn parse_trade_update_missing_order_fields_returns_none() {
        // order object is missing required fields like id, symbol, etc.
        let msg = r#"{"stream":"trade_updates","data":{"event":"fill","order":{"bad":"data"}}}"#;
        assert!(parse_trade_update(msg).is_none());
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use crate::config::AlpacaEnv;
    use crate::proxy::hermetic_prefs;
    use crate::types::OrderId;
    use futures::SinkExt;
    use tokio::sync::mpsc;
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    /// `run_once` with no proxy, so tests never depend on the environment.
    async fn run_once_direct(
        tx: &Sender<Event>,
        cancel: &CancellationToken,
        config: &AlpacaConfig,
        ws_url: &str,
    ) -> anyhow::Result<()> {
        let rules = ProxyRules::direct();
        run_once(tx, cancel, config, ws_url, &rules, &mut false).await
    }

    fn test_config() -> AlpacaConfig {
        AlpacaConfig {
            base_url: String::new(),
            key: "test-key".to_string(),
            secret: "test-secret".to_string(),
            env: AlpacaEnv::Paper,
            dry_run: false,
            data_feed: Default::default(),
        }
    }

    async fn bind_local() -> (tokio::net::TcpListener, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, format!("ws://127.0.0.1:{}", port))
    }

    fn trade_update_json() -> &'static str {
        r#"{
            "stream": "trade_updates",
            "data": {
                "event": "fill",
                "order": {
                    "id": "1c2b9173-c726-5506-a4ed-1a3ba087b9a0",
                    "symbol": "AAPL",
                    "side": "buy",
                    "qty": "5",
                    "order_type": "limit",
                    "limit_price": "185.00",
                    "status": "filled",
                    "filled_qty": "5",
                    "time_in_force": "day"
                }
            }
        }"#
    }

    #[tokio::test]
    async fn account_run_once_auth_success_emits_trade_update() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await; // consume auth
            ws.send(Message::Text(
                r#"{"stream":"authorization","data":{"status":"authorized"}}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume listen
            ws.send(Message::Text(LISTENING.into())).await.unwrap();
            ws.send(Message::Text(trade_update_json().into()))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        });

        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let tx2 = tx.clone();
        let config = test_config();
        let url2 = url.clone();

        tokio::spawn(async move {
            run_once_direct(&tx2, &cancel2, &config, &url2).await.ok();
            cancel2.cancel();
        });

        let order = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match rx.recv().await? {
                    Event::TradeUpdate { order: o, .. } => return Some(o),
                    _ => continue,
                }
            }
        })
        .await
        .expect("timed out waiting for TradeUpdate")
        .expect("channel closed");

        assert_eq!(order.id, OrderId::from_name("order-abc"));
        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "filled");
    }

    #[tokio::test]
    async fn account_run_once_binary_frames_emit_trade_update() {
        let (listener, url) = bind_local().await;

        // The paper endpoint sends its replies and updates as binary frames.
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await; // consume auth
            ws.send(Message::Binary(
                r#"{"stream":"authorization","data":{"status":"authorized"}}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume listen
            ws.send(Message::Binary(LISTENING.into())).await.unwrap();

            // A frame that is not UTF-8 is skipped, not fatal.
            ws.send(Message::Binary(vec![0xff, 0xfe].into()))
                .await
                .unwrap();
            ws.send(Message::Binary(trade_update_json().into()))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        });

        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let task =
            tokio::spawn(async move { run_once_direct(&tx, &cancel2, &test_config(), &url).await });

        let order = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match rx.recv().await? {
                    Event::TradeUpdate { order: o, .. } => return Some(o),
                    _ => continue,
                }
            }
        })
        .await
        .expect("timed out waiting for TradeUpdate")
        .expect("channel closed");

        assert_eq!(order.symbol, "AAPL");
        assert_eq!(order.status, "filled");

        cancel.cancel();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn account_run_once_auth_failure_returns_err() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"{"stream":"authorization","data":{"status":"rejected"}}"#.into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();

        let result = run_once_direct(&tx, &cancel, &test_config(), &url).await;
        assert!(result.is_err(), "auth failure should return Err");
    }

    /// Runs `run_once` against a server that answers each request with the next
    /// reply, then closes. With no replies it reads the first request and
    /// closes. Returns the error and the events emitted.
    async fn run_once_against(replies: &'static [&'static str]) -> (String, Vec<Event>) {
        let (listener, url) = bind_local().await;

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            for reply in replies {
                let _ = ws.next().await;
                ws.send(Message::Binary((*reply).into())).await.unwrap();
            }
            // Closing with a request still unread would reset the connection
            // instead of closing it.
            if replies.is_empty() {
                let _ = ws.next().await;
            }
            let _ = ws.close(None).await;
            while let Some(Ok(_)) = ws.next().await {}
        });

        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let config = test_config();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            run_once_direct(&tx, &cancel, &config, &url),
        )
        .await
        .expect("run_once should return");

        server.await.unwrap();

        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        (result.expect_err("should fail").to_string(), events)
    }

    const AUTHORIZED: &str = r#"{"stream":"authorization","data":{"status":"authorized"}}"#;
    const LISTENING: &str = r#"{"stream":"listening","data":{"streams":["trade_updates"]}}"#;

    #[tokio::test]
    async fn account_run_once_unauthorized_reply_returns_err() {
        let (err, events) = run_once_against(&[
            r#"{"stream":"authorization","data":{"action":"auth","message":"code=401, message=Unauthorized","status":"unauthorized"}}"#,
        ])
        .await;
        assert!(err.contains("auth failed"), "{err}");
        assert!(events.is_empty(), "must not report connected");
    }

    #[tokio::test]
    async fn account_run_once_refused_listen_returns_err() {
        // A refused `listen` carries status "authorized".
        let (err, events) = run_once_against(&[
            AUTHORIZED,
            r#"{"stream":"authorization","data":{"action":"listen","message":"must authorize before listening","status":"authorized"}}"#,
        ])
        .await;
        assert!(err.contains("listen failed"), "{err}");
        assert!(events.is_empty(), "must not report connected");
    }

    #[tokio::test]
    async fn account_run_once_listening_without_trade_updates_returns_err() {
        let (err, events) = run_once_against(&[
            AUTHORIZED,
            r#"{"stream":"listening","data":{"streams":[]}}"#,
        ])
        .await;
        assert!(err.contains("listen failed"), "{err}");
        assert!(events.is_empty(), "must not report connected");
    }

    #[tokio::test]
    async fn account_run_once_closed_before_auth_reply_returns_err() {
        let (err, events) = run_once_against(&[]).await;
        assert!(err.contains("closed during handshake"), "{err}");
        assert!(events.is_empty(), "must not report connected");
    }

    #[tokio::test]
    async fn account_run_once_dropped_before_auth_reply_returns_err() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await; // consume auth, then drop without closing
        });

        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let result = run_once_direct(&tx, &cancel, &test_config(), &url).await;

        let err = result.expect_err("should fail").to_string();
        assert!(err.contains("error during handshake"), "{err}");
        assert!(rx.try_recv().is_err(), "must not report connected");
    }

    #[tokio::test]
    async fn account_run_once_cancels_while_awaiting_reply() {
        let (listener, url) = bind_local().await;
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await; // consume auth, never reply
            let _ = ws.next().await; // returns once the client goes away
        });

        let (tx, _rx) = mpsc::channel(16);
        let task =
            tokio::spawn(async move { run_once_direct(&tx, &cancel2, &test_config(), &url).await });

        tokio::time::sleep(Duration::from_millis(150)).await;
        cancel.cancel();

        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("task should finish within 1s after cancellation");
        assert!(matches!(result.unwrap(), Ok(())));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn account_run_once_times_out_without_a_reply() {
        // Silent after the auth request, then silent after the listen request.
        let scripts: [&'static [&'static str]; 2] = [&[], &[AUTHORIZED]];
        for replies in scripts {
            let (listener, url) = bind_local().await;

            tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                for reply in replies {
                    let _ = ws.next().await;
                    ws.send(Message::Text((*reply).into())).await.unwrap();
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            });

            let (tx, mut rx) = mpsc::channel(16);
            let cancel = CancellationToken::new();
            let rules = ProxyRules::direct();
            let config = test_config();
            let mut connected = false;
            let result = tokio::time::timeout(
                Duration::from_secs(3),
                run_once_with_timeout(
                    &tx,
                    &cancel,
                    &config,
                    &url,
                    &rules,
                    &mut connected,
                    Duration::from_millis(100),
                ),
            )
            .await
            .expect("run_once should give up on its own");

            let err = result.expect_err("should fail").to_string();
            assert!(err.contains("timed out"), "{err}");
            assert!(!connected);
            assert!(rx.try_recv().is_err(), "must not report connected");
        }
    }

    #[tokio::test]
    async fn account_run_once_times_out_without_an_upgrade_response() {
        // The listener never accepts, so the WebSocket upgrade goes unanswered.
        let (_listener, url) = bind_local().await;

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let rules = ProxyRules::direct();
        let config = test_config();
        let mut connected = false;
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            run_once_with_timeout(
                &tx,
                &cancel,
                &config,
                &url,
                &rules,
                &mut connected,
                Duration::from_millis(100),
            ),
        )
        .await
        .expect("run_once should give up on its own");

        let err = result.expect_err("should fail").to_string();
        assert!(err.contains("timed out"), "{err}");
        assert!(!connected);
    }

    #[tokio::test]
    async fn account_run_successful_connection_resets_retry_count() {
        let (listener, url) = bind_local().await;

        // Two connections that succeed and then drop.
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                for reply in [AUTHORIZED, LISTENING] {
                    let _ = ws.next().await;
                    ws.send(Message::Text(reply.into())).await.unwrap();
                }
                let _ = ws.close(None).await;
            }
            // Hand the listener back so the third attempt is not refused.
            listener
        });

        let mut prefs = hermetic_prefs();
        prefs.stream.reconnect_max_attempts = 2;
        prefs.stream.reconnect_backoff_base_ms = 10;

        let (tx, mut rx) = mpsc::channel(32);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let client = tokio::spawn(async move {
            run_inner(tx, cancel2, test_config(), &url, prefs).await;
        });

        let mut attempts = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while attempts.len() < 2 {
                // Giving up drops the sender, so `recv` returns `None`.
                let event = rx.recv().await.expect("gave up after a good connection");
                if let Event::StreamReconnecting { attempt, .. } = event {
                    attempts.push(attempt);
                }
            }
        })
        .await
        .expect("should reconnect twice");

        cancel.cancel();
        assert_eq!(attempts, [1, 1]);
        client.await.unwrap();
        drop(server.await.unwrap());
    }

    #[tokio::test]
    async fn account_run_rejected_logins_still_give_up() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(tcp).await.unwrap();
                let _ = ws.next().await;
                ws.send(Message::Text(
                    r#"{"stream":"authorization","data":{"status":"unauthorized"}}"#.into(),
                ))
                .await
                .unwrap();
                let _ = ws.close(None).await;
            }
        });

        let mut prefs = hermetic_prefs();
        prefs.stream.reconnect_max_attempts = 2;
        prefs.stream.reconnect_backoff_base_ms = 10;

        let (tx, mut rx) = mpsc::channel(32);
        tokio::time::timeout(
            Duration::from_secs(5),
            run_inner(tx, CancellationToken::new(), test_config(), &url, prefs),
        )
        .await
        .expect("should give up");

        let events: Vec<Event> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(matches!(
            events.as_slice(),
            [
                Event::StreamReconnecting { attempt: 1, .. },
                Event::StreamDisconnected(StreamKind::Account),
            ]
        ));
    }

    #[tokio::test]
    async fn account_run_once_exits_cleanly_on_cancellation() {
        let (listener, url) = bind_local().await;
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"{"stream":"authorization","data":{"status":"authorized"}}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume listen
            ws.send(Message::Text(LISTENING.into())).await.unwrap();
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let (tx, _rx) = mpsc::channel(16);
        let config = test_config();
        let url2 = url.clone();

        let task =
            tokio::spawn(async move { run_once_direct(&tx, &cancel2, &config, &url2).await });

        // Allow time for auth to complete and stream to enter the main loop
        tokio::time::sleep(Duration::from_millis(150)).await;
        cancel.cancel();

        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("task should finish within 1s after cancellation");
        assert!(
            matches!(result.unwrap(), Ok(())),
            "cancellation should return Ok"
        );
    }

    #[tokio::test]
    async fn account_run_reconnects_after_server_close() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            // First connection: authenticate then close
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"{"stream":"authorization","data":{"status":"authorized"}}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume listen
            ws.send(Message::Text(LISTENING.into())).await.unwrap();
            drop(ws); // close — triggers reconnect

            // Second connection: authenticate and send a trade update
            let (tcp2, _) = listener.accept().await.unwrap();
            let mut ws2 = accept_async(tcp2).await.unwrap();
            let _ = ws2.next().await;
            ws2.send(Message::Text(
                r#"{"stream":"authorization","data":{"status":"authorized"}}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws2.next().await;
            ws2.send(Message::Text(LISTENING.into())).await.unwrap();
            ws2.send(Message::Text(trade_update_json().into()))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        });

        let (tx, mut rx) = mpsc::channel(32);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        let url2 = url.clone();
        tokio::spawn(async move {
            run_inner(tx, cancel2, test_config(), &url2, hermetic_prefs()).await;
        });

        let mut saw_reconnecting = false;
        let mut saw_trade = false;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !saw_reconnecting || !saw_trade {
                match rx.recv().await {
                    Some(Event::StreamReconnecting {
                        kind: StreamKind::Account,
                        attempt: 1,
                    }) => {
                        saw_reconnecting = true;
                    }
                    Some(Event::TradeUpdate { order: o, .. }) if o.symbol == "AAPL" => {
                        saw_trade = true;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        })
        .await
        .expect("should see StreamReconnecting + reconnect trade update within 5s");

        cancel.cancel();
        assert!(
            saw_reconnecting,
            "should emit StreamReconnecting on first close"
        );
        assert!(saw_trade, "should emit TradeUpdate after reconnect");
    }
}
