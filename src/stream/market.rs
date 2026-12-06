//! Real-time market data WebSocket stream.
//!
//! Connects to the Alpaca market data stream endpoint, authenticates,
//! subscribes to quotes for the symbols in the active watchlist, and
//! forwards [`MarketQuote`] events to the application event channel.
//! Reconnects automatically with a backoff delay on disconnection.
//!
//! [`MarketQuote`]: crate::events::Event::MarketQuote
use std::time::Duration;

use anyhow::Context;
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc::Sender, watch};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::AlpacaConfig;
use crate::events::{Event, StreamKind};
use crate::prefs::AppPrefs;
use crate::proxy::{connect_ws, ProxyRules};
use crate::stream::CONNECT_TIMEOUT;
use crate::types::Quote;

/// The deadline for one connection attempt, and whether it got connected.
struct Attempt {
    timeout: Duration,
    connected: bool,
}

impl Attempt {
    fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            connected: false,
        }
    }
}

/// Connects to the Alpaca market data WebSocket for the feed in
/// `config.data_feed` (IEX, SIP or crypto), subscribes to quotes for the given
/// symbols, and emits `Event::MarketQuote` on every tick.
///
/// Reconnects automatically with exponential backoff. Symbol subscriptions are
/// updated whenever a new list arrives on `symbol_rx`.
pub async fn run(
    tx: Sender<Event>,
    cancel: CancellationToken,
    config: AlpacaConfig,
    symbol_rx: watch::Receiver<Vec<String>>,
    prefs: AppPrefs,
) {
    let url = config.data_feed.stream_url();
    run_inner(tx, cancel, config, symbol_rx, url, prefs).await
}

async fn run_inner(
    tx: Sender<Event>,
    cancel: CancellationToken,
    config: AlpacaConfig,
    mut symbol_rx: watch::Receiver<Vec<String>>,
    url: &str,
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
                info!("market stream shutting down");
                return;
            }
            _ = async {} => {}
        }

        let symbols = symbol_rx.borrow().clone();
        if symbols.is_empty() {
            // Wait until we have symbols to subscribe to
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = symbol_rx.changed() => continue,
            }
        }

        let mut this = Attempt::new(CONNECT_TIMEOUT);
        match run_once(
            &tx,
            &cancel,
            &config,
            &mut symbol_rx,
            url,
            &rules,
            &mut this,
        )
        .await
        {
            Ok(_) => {
                // clean shutdown requested
                return;
            }
            Err(e) => {
                // The limit and the backoff apply to consecutive failures.
                if this.connected {
                    attempt = 0;
                    backoff = base_backoff;
                }
                attempt += 1;
                if max_attempts > 0 && attempt >= max_attempts {
                    warn!(
                        error = %e,
                        attempts = attempt,
                        "market stream reached max reconnect attempts, giving up"
                    );
                    let _ = tx.send(Event::StreamDisconnected(StreamKind::Market)).await;
                    return;
                }
                warn!(error = %e, backoff_ms = backoff.as_millis(), attempt, "market stream disconnected, reconnecting");
                let _ = tx
                    .send(Event::StreamReconnecting {
                        kind: StreamKind::Market,
                        attempt,
                    })
                    .await;
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    // Jittered so streams that dropped together do not reconnect together.
                    _ = tokio::time::sleep(crate::retry::jittered(backoff, crate::retry::random_u64())) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn run_once(
    tx: &Sender<Event>,
    cancel: &CancellationToken,
    config: &AlpacaConfig,
    symbol_rx: &mut watch::Receiver<Vec<String>>,
    url: &str,
    rules: &ProxyRules,
    attempt: &mut Attempt,
) -> anyhow::Result<()> {
    info!(url = url, "connecting to market data stream");

    let establish = async {
        let ws = connect_ws(url, rules).await?;
        let (mut write, mut read) = ws.split();
        handshake(&mut write, &mut read, config).await?;
        anyhow::Ok((write, read))
    };
    let (mut write, mut read) = tokio::select! {
        _ = cancel.cancelled() => return Ok(()),
        result = tokio::time::timeout(attempt.timeout, establish) => {
            result.context("timed out connecting to market data stream")??
        }
    };

    // Subscribe to current symbols
    let symbols = symbol_rx.borrow().clone();
    subscribe(&mut write, &symbols).await?;
    info!(count = symbols.len(), "subscribed to market quotes");
    attempt.connected = true;
    let _ = tx.send(Event::StreamConnected(StreamKind::Market)).await;

    let mut prev_symbols = symbols;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),

            // Re-subscribe when watchlist changes
            _ = symbol_rx.changed() => {
                let new_symbols = symbol_rx.borrow().clone();
                if new_symbols != prev_symbols {
                    // Unsubscribe symbols that were removed from the watchlist.
                    // The Alpaca IEX protocol merges subscriptions — a new
                    // subscribe does NOT replace the existing set, so an
                    // explicit unsubscribe is required for removed symbols.
                    let removed: Vec<String> = prev_symbols
                        .iter()
                        .filter(|s| !new_symbols.contains(s))
                        .cloned()
                        .collect();
                    if !removed.is_empty() {
                        unsubscribe(&mut write, &removed).await?;
                        info!(count = removed.len(), "unsubscribed removed symbols");
                    }
                    subscribe(&mut write, &new_symbols).await?;
                    info!(count = new_symbols.len(), "updated market quote subscriptions");
                    prev_symbols = new_symbols;
                }
            }

            // Receive market data messages
            msg = read.next() => {
                match msg {
                    None => anyhow::bail!("market stream closed"),
                    Some(Err(e)) => anyhow::bail!("market stream error: {e}"),
                    Some(Ok(Message::Text(text))) => {
                        process_messages(tx, &text).await;
                    }
                    Some(Ok(Message::Ping(data))) => {
                        write.send(Message::Pong(data)).await?;
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// Waits for the welcome frame, then authenticates.
async fn handshake(
    write: &mut (impl Sink<Message, Error = WsError> + Unpin),
    read: &mut (impl Stream<Item = Result<Message, WsError>> + Unpin),
    config: &AlpacaConfig,
) -> anyhow::Result<()> {
    // Alpaca sends a "connected" welcome frame immediately on connect — consume
    // it before sending auth, otherwise the auth response is never seen.
    let welcome = next_reply(read).await?;
    if !welcome.contains("connected") {
        anyhow::bail!("market stream unexpected handshake: {welcome}");
    }

    let auth = json!({
        "action": "auth",
        "key": config.key,
        "secret": config.secret
    });
    write.send(Message::Text(auth.to_string().into())).await?;

    let reply = next_reply(read).await?;
    if !reply.contains("authenticated") {
        anyhow::bail!("market stream auth failed: {reply}");
    }
    Ok(())
}

/// Reads the next data frame as text, skipping control frames.
async fn next_reply(
    read: &mut (impl Stream<Item = Result<Message, WsError>> + Unpin),
) -> anyhow::Result<String> {
    loop {
        match read.next().await {
            None => anyhow::bail!("market stream closed during handshake"),
            Some(Err(e)) => anyhow::bail!("market stream error during handshake: {e}"),
            Some(Ok(msg @ (Message::Text(_) | Message::Binary(_)))) => {
                let text = msg.into_text()?.to_string();
                debug!(msg = %text, "market stream handshake reply");
                return Ok(text);
            }
            Some(Ok(_)) => {}
        }
    }
}

async fn subscribe(
    write: &mut (impl SinkExt<Message, Error = impl std::fmt::Display> + Unpin),
    symbols: &[String],
) -> anyhow::Result<()> {
    let sub = json!({
        "action": "subscribe",
        "quotes": symbols
    });
    write
        .send(Message::Text(sub.to_string().into()))
        .await
        .map_err(|e| anyhow::anyhow!("subscribe send failed: {e}"))
}

async fn unsubscribe(
    write: &mut (impl SinkExt<Message, Error = impl std::fmt::Display> + Unpin),
    symbols: &[String],
) -> anyhow::Result<()> {
    let unsub = json!({
        "action": "unsubscribe",
        "quotes": symbols
    });
    write
        .send(Message::Text(unsub.to_string().into()))
        .await
        .map_err(|e| anyhow::anyhow!("unsubscribe send failed: {e}"))
}

#[cfg(test)]
pub(crate) fn parse_quotes(text: &str) -> Vec<Quote> {
    let Ok(msgs) = serde_json::from_str::<Vec<Value>>(text) else {
        return vec![];
    };
    msgs.into_iter()
        .filter(|m| m["T"] == "q")
        .map(|m| Quote {
            symbol: m["S"].as_str().unwrap_or("").to_string(),
            ap: m["ap"].as_f64(),
            bp: m["bp"].as_f64(),
            as_: m["as"].as_u64(),
            bs: m["bs"].as_u64(),
        })
        .collect()
}

async fn process_messages(tx: &Sender<Event>, text: &str) {
    let Ok(msgs) = serde_json::from_str::<Vec<Value>>(text) else {
        return;
    };
    for m in msgs {
        if m["T"] == "q" {
            let quote = Quote {
                symbol: m["S"].as_str().unwrap_or("").to_string(),
                ap: m["ap"].as_f64(),
                bp: m["bp"].as_f64(),
                as_: m["as"].as_u64(),
                bs: m["bs"].as_u64(),
            };
            debug!(symbol = %quote.symbol, ask = ?quote.ap, bid = ?quote.bp, "quote received");
            let _ = tx.send(Event::MarketQuote(quote)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_quotes_extracts_ask_and_bid() {
        let text = r#"[{"T":"q","S":"AAPL","ap":185.50,"bp":185.49,"as":100,"bs":150}]"#;
        let quotes = parse_quotes(text);
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].symbol, "AAPL");
        assert_eq!(quotes[0].ap, Some(185.50));
        assert_eq!(quotes[0].bp, Some(185.49));
        assert_eq!(quotes[0].as_, Some(100));
        assert_eq!(quotes[0].bs, Some(150));
    }

    #[test]
    fn parse_quotes_ignores_non_quote_messages() {
        let text = r#"[
            {"T":"t","S":"AAPL","p":185.51,"s":200},
            {"T":"q","S":"TSLA","ap":180.0,"bp":179.9},
            {"T":"b","S":"AAPL","o":185.0,"h":186.0,"l":184.0,"c":185.5,"v":10000}
        ]"#;
        let quotes = parse_quotes(text);
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].symbol, "TSLA");
    }

    #[test]
    fn parse_quotes_multiple_symbols() {
        let text = r#"[
            {"T":"q","S":"AAPL","ap":185.0,"bp":184.9},
            {"T":"q","S":"TSLA","ap":200.0,"bp":199.9}
        ]"#;
        let quotes = parse_quotes(text);
        assert_eq!(quotes.len(), 2);
        assert_eq!(quotes[0].symbol, "AAPL");
        assert_eq!(quotes[1].symbol, "TSLA");
    }

    #[test]
    fn parse_quotes_empty_array() {
        let quotes = parse_quotes("[]");
        assert!(quotes.is_empty());
    }

    #[test]
    fn parse_quotes_invalid_json_returns_empty() {
        let quotes = parse_quotes("not json");
        assert!(quotes.is_empty());
    }

    #[test]
    fn parse_quotes_missing_optional_fields() {
        // ap and bp are optional — should parse without panicking
        let text = r#"[{"T":"q","S":"AAPL"}]"#;
        let quotes = parse_quotes(text);
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].symbol, "AAPL");
        assert!(quotes[0].ap.is_none());
        assert!(quotes[0].bp.is_none());
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use crate::config::AlpacaEnv;
    use crate::proxy::hermetic_prefs;
    use futures::SinkExt;
    use tokio::sync::{mpsc, watch};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    /// `run_once` with no proxy, so tests never depend on the environment.
    async fn run_once_direct(
        tx: &Sender<Event>,
        cancel: &CancellationToken,
        config: &AlpacaConfig,
        symbol_rx: &mut watch::Receiver<Vec<String>>,
        url: &str,
    ) -> anyhow::Result<()> {
        let rules = ProxyRules::direct();
        let mut attempt = Attempt::new(CONNECT_TIMEOUT);
        run_once(tx, cancel, config, symbol_rx, url, &rules, &mut attempt).await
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

    #[tokio::test]
    async fn market_run_once_auth_success_emits_quote() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume auth
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume subscribe
            ws.send(Message::Text(
                r#"[{"T":"q","S":"AAPL","ap":185.0,"bp":184.9}]"#.into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        });

        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);

        let cancel2 = cancel.clone();
        let url2 = url.clone();
        let tx2 = tx.clone();
        tokio::spawn(async move {
            run_once_direct(&tx2, &cancel2, &test_config(), &mut sym_rx, &url2)
                .await
                .ok();
            cancel2.cancel();
        });

        let quote = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match rx.recv().await? {
                    Event::MarketQuote(q) => return Some(q),
                    _ => continue,
                }
            }
        })
        .await
        .expect("timed out waiting for MarketQuote")
        .expect("channel closed");

        assert_eq!(quote.symbol, "AAPL");
        assert_eq!(quote.ap, Some(185.0));
        assert_eq!(quote.bp, Some(184.9));
    }

    #[tokio::test]
    async fn market_run_once_auth_failure_returns_err() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume auth
            ws.send(Message::Text(
                r#"[{"T":"error","msg":"invalid credentials"}]"#.into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);

        let result = run_once_direct(&tx, &cancel, &test_config(), &mut sym_rx, &url).await;
        assert!(result.is_err(), "auth failure should return Err");
    }

    /// Verifies that an unexpected first frame (not the "connected" welcome)
    /// causes `run_once` to return an error rather than silently proceeding.
    /// This pins the welcome-frame handshake introduced to fix the bug where
    /// the stream never delivered quotes because "connected" was mistaken for
    /// the auth response.
    #[tokio::test]
    async fn market_run_once_unexpected_welcome_returns_err() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            // Send something that is not "connected" as the first frame
            ws.send(Message::Text(
                r#"[{"T":"error","msg":"server error"}]"#.into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);

        let result = run_once_direct(&tx, &cancel, &test_config(), &mut sym_rx, &url).await;
        assert!(
            result.is_err(),
            "unexpected welcome frame should return Err"
        );
    }

    const WELCOME: &str = r#"[{"T":"success","msg":"connected"}]"#;
    const AUTHENTICATED: &str = r#"[{"T":"success","msg":"authenticated"}]"#;

    /// Serves one connection: sends the welcome and then the auth reply, as far
    /// as `frames` goes, reading the client's request before the second.
    async fn serve_handshake(
        listener: &tokio::net::TcpListener,
        frames: &[&'static str],
    ) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        for (i, frame) in frames.iter().enumerate() {
            if i > 0 {
                let _ = ws.next().await;
            }
            ws.send(Message::Text((*frame).into())).await.unwrap();
        }
        ws
    }

    /// One `run_once` against `url` with a short deadline.
    async fn run_short(url: &str) -> (anyhow::Result<()>, Attempt, Vec<Event>) {
        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);
        let rules = ProxyRules::direct();
        let config = test_config();
        let mut attempt = Attempt::new(Duration::from_millis(100));
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            run_once(
                &tx,
                &cancel,
                &config,
                &mut sym_rx,
                url,
                &rules,
                &mut attempt,
            ),
        )
        .await
        .expect("run_once should give up on its own");
        let events = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        (result, attempt, events)
    }

    #[tokio::test]
    async fn market_run_once_times_out_without_an_upgrade_response() {
        // The listener never accepts, so the WebSocket upgrade goes unanswered.
        let (_listener, url) = bind_local().await;

        let (result, attempt, events) = run_short(&url).await;

        let err = result.expect_err("should fail").to_string();
        assert!(err.contains("timed out"), "{err}");
        assert!(!attempt.connected);
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn market_run_once_times_out_without_a_reply() {
        // Silent before the welcome, then silent after the auth request.
        let scripts: [&'static [&'static str]; 2] = [&[], &[WELCOME]];
        for frames in scripts {
            let (listener, url) = bind_local().await;
            let server = tokio::spawn(async move {
                let mut ws = serve_handshake(&listener, frames).await;
                while let Some(Ok(_)) = ws.next().await {}
            });

            let (result, attempt, events) = run_short(&url).await;

            let err = result.expect_err("should fail").to_string();
            assert!(err.contains("timed out"), "{err}");
            assert!(!attempt.connected);
            assert!(events.is_empty(), "must not report connected");
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn market_run_once_closed_during_handshake_returns_err() {
        // Closed before the welcome, then before the auth reply.
        let scripts: [&'static [&'static str]; 2] = [&[], &[WELCOME]];
        for frames in scripts {
            let (listener, url) = bind_local().await;
            let server = tokio::spawn(async move {
                let mut ws = serve_handshake(&listener, frames).await;
                // Closing with a request still unread would reset the connection.
                if !frames.is_empty() {
                    let _ = ws.next().await;
                }
                let _ = ws.close(None).await;
                while let Some(Ok(_)) = ws.next().await {}
            });

            let (result, attempt, events) = run_short(&url).await;

            let err = result.expect_err("should fail").to_string();
            assert!(err.contains("closed during handshake"), "{err}");
            assert!(!attempt.connected);
            assert!(events.is_empty(), "must not report connected");
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn market_run_once_dropped_during_handshake_returns_err() {
        let (listener, url) = bind_local().await;
        tokio::spawn(async move {
            // Dropped without a closing handshake.
            drop(serve_handshake(&listener, &[WELCOME]).await);
        });

        let (result, _, events) = run_short(&url).await;

        let err = result.expect_err("should fail").to_string();
        assert!(err.contains("handshake"), "{err}");
        assert!(events.is_empty(), "must not report connected");
    }

    #[tokio::test]
    async fn market_run_once_cancels_while_awaiting_reply() {
        let (listener, url) = bind_local().await;
        let server = tokio::spawn(async move {
            let mut ws = serve_handshake(&listener, &[WELCOME]).await;
            while let Some(Ok(_)) = ws.next().await {}
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);
        let task = tokio::spawn(async move {
            run_once_direct(&tx, &cancel2, &test_config(), &mut sym_rx, &url).await
        });

        tokio::time::sleep(Duration::from_millis(150)).await;
        cancel.cancel();

        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("task should finish within 1s after cancellation");
        assert!(matches!(result.unwrap(), Ok(())));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn market_run_successful_connection_resets_retry_count() {
        let (listener, url) = bind_local().await;

        // Two connections that succeed and then drop.
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let mut ws = serve_handshake(&listener, &[WELCOME, AUTHENTICATED]).await;
                let _ = ws.next().await; // consume subscribe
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
        let (_sym_tx, sym_rx) = watch::channel(vec!["AAPL".to_string()]);
        let client = tokio::spawn(async move {
            run_inner(tx, cancel2, test_config(), sym_rx, &url, prefs).await;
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
    async fn market_run_rejected_logins_still_give_up() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            loop {
                let mut ws = serve_handshake(&listener, &[WELCOME]).await;
                let _ = ws.next().await; // consume auth
                ws.send(Message::Text(
                    r#"[{"T":"error","code":402,"msg":"auth failed"}]"#.into(),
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
        let (_sym_tx, sym_rx) = watch::channel(vec!["AAPL".to_string()]);
        tokio::time::timeout(
            Duration::from_secs(5),
            run_inner(
                tx,
                CancellationToken::new(),
                test_config(),
                sym_rx,
                &url,
                prefs,
            ),
        )
        .await
        .expect("should give up");

        let events: Vec<Event> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(matches!(
            events.as_slice(),
            [
                Event::StreamReconnecting { attempt: 1, .. },
                Event::StreamDisconnected(StreamKind::Market),
            ]
        ));
    }

    #[tokio::test]
    async fn market_run_once_exits_cleanly_on_cancellation() {
        let (listener, url) = bind_local().await;
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume subscribe
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let (tx, _rx) = mpsc::channel(16);
        let (_sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);
        let config = test_config();
        let url2 = url.clone();

        let task = tokio::spawn(async move {
            run_once_direct(&tx, &cancel2, &config, &mut sym_rx, &url2).await
        });

        // Give the stream time to authenticate and enter the main loop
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
    async fn market_run_reconnects_after_server_close() {
        let (listener, url) = bind_local().await;

        tokio::spawn(async move {
            // First connection: authenticate then close
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // consume subscribe
            drop(ws); // close — triggers reconnect

            // Second connection: send a quote
            let (tcp2, _) = listener.accept().await.unwrap();
            let mut ws2 = accept_async(tcp2).await.unwrap();
            ws2.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws2.next().await;
            ws2.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws2.next().await;
            ws2.send(Message::Text(
                r#"[{"T":"q","S":"TSLA","ap":200.0,"bp":199.9}]"#.into(),
            ))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        });

        let (tx, mut rx) = mpsc::channel(32);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();
        let (_sym_tx, sym_rx) = watch::channel(vec!["TSLA".to_string()]);

        let url2 = url.clone();
        tokio::spawn(async move {
            run_inner(tx, cancel2, test_config(), sym_rx, &url2, hermetic_prefs()).await;
        });

        let mut saw_reconnecting = false;
        let mut saw_quote = false;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !saw_reconnecting || !saw_quote {
                match rx.recv().await {
                    Some(Event::StreamReconnecting {
                        kind: StreamKind::Market,
                        attempt: 1,
                    }) => {
                        saw_reconnecting = true;
                    }
                    Some(Event::MarketQuote(q)) if q.symbol == "TSLA" => {
                        saw_quote = true;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        })
        .await
        .expect("should see StreamReconnecting + reconnect quote within 5s");

        cancel.cancel();
        assert!(
            saw_reconnecting,
            "should emit StreamReconnecting on first close"
        );
        assert!(saw_quote, "should emit MarketQuote after reconnect");
    }

    /// Verifies that when a symbol is removed from the watchlist, an
    /// `{"action":"unsubscribe","quotes":[...]}` message is sent to the server
    /// before the subsequent subscribe message.
    #[tokio::test]
    async fn market_run_once_sends_unsubscribe_on_symbol_removal() {
        let (listener, url) = bind_local().await;

        // Channel to capture the raw WebSocket frames the client sends
        let (msg_tx, mut msg_rx) = tokio::sync::mpsc::channel::<String>(16);

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();

            // Send connected welcome, then consume auth
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();

            // Record every client-sent text frame
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let _ = msg_tx.send(t.to_string()).await;
            }
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        // Start with AAPL + TSLA
        let (sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string(), "TSLA".to_string()]);

        let url2 = url.clone();
        let config = test_config();
        tokio::spawn(async move {
            run_once_direct(&tx, &cancel2, &config, &mut sym_rx, &url2)
                .await
                .ok();
        });

        // Wait for the initial subscribe to be processed
        tokio::time::sleep(Duration::from_millis(150)).await;

        // Remove TSLA — only AAPL remains
        sym_tx.send(vec!["AAPL".to_string()]).unwrap();

        // Collect messages for a moment then cancel
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();

        // Gather all captured frames
        let mut frames = vec![];
        while let Ok(m) = msg_rx.try_recv() {
            frames.push(m);
        }

        // Verify an unsubscribe for TSLA was sent
        let unsub_frame = frames
            .iter()
            .find(|f| f.contains("unsubscribe") && f.contains("TSLA"));
        assert!(
            unsub_frame.is_some(),
            "expected an unsubscribe frame for TSLA; got: {frames:?}"
        );

        // Verify the unsubscribe came before the next subscribe
        let unsub_pos = frames
            .iter()
            .position(|f| f.contains("unsubscribe") && f.contains("TSLA"))
            .unwrap();
        let resub_pos = frames
            .iter()
            .skip(unsub_pos + 1)
            .position(|f| f.contains("subscribe") && f.contains("AAPL"))
            .map(|i| i + unsub_pos + 1);
        assert!(
            resub_pos.is_some(),
            "expected a re-subscribe for AAPL after the unsubscribe; got: {frames:?}"
        );
    }

    /// Verifies that adding a new symbol (without removing any) does NOT
    /// send an unsubscribe message — only a subscribe.
    #[tokio::test]
    async fn market_run_once_no_unsubscribe_on_symbol_addition() {
        let (listener, url) = bind_local().await;

        let (msg_tx, mut msg_rx) = tokio::sync::mpsc::channel::<String>(16);

        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"connected"}]"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
            ws.send(Message::Text(
                r#"[{"T":"success","msg":"authenticated"}]"#.into(),
            ))
            .await
            .unwrap();
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let _ = msg_tx.send(t.to_string()).await;
            }
        });

        let (tx, _rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let cancel2 = cancel.clone();

        let (sym_tx, mut sym_rx) = watch::channel(vec!["AAPL".to_string()]);

        let url2 = url.clone();
        let config = test_config();
        tokio::spawn(async move {
            run_once_direct(&tx, &cancel2, &config, &mut sym_rx, &url2)
                .await
                .ok();
        });

        tokio::time::sleep(Duration::from_millis(150)).await;

        // Add TSLA — no removal
        sym_tx
            .send(vec!["AAPL".to_string(), "TSLA".to_string()])
            .unwrap();

        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();

        let mut frames = vec![];
        while let Ok(m) = msg_rx.try_recv() {
            frames.push(m);
        }

        let has_unsub = frames.iter().any(|f| f.contains("unsubscribe"));
        assert!(
            !has_unsub,
            "no unsubscribe should be sent when only adding symbols; got: {frames:?}"
        );
    }
}
