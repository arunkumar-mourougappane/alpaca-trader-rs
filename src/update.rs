use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{App, Modal, PrefsState, StatusMessage, Tab, REFRESHING_STATUS};
use crate::clipboard;
use crate::commands::Command;
use crate::events::{Event, StreamKind};
use crate::input::{
    handle_history_key, handle_modal_key, handle_mouse, handle_orders_key, handle_positions_key,
    handle_search_key, handle_watchlist_key,
};

/// How long to wait before re-fetching intraday bars for an open symbol-detail modal.
const INTRADAY_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub fn update(app: &mut App, event: Event) {
    match event {
        Event::Input(key) => handle_key(app, key),
        Event::Mouse(m) => handle_mouse(app, m),
        Event::Resize(_, _) => {
            // Ratatui re-layouts on the next draw, but without an explicit
            // trigger the UI waits up to 250 ms for the next tick. Request
            // an immediate redraw so the layout adapts right away.
            app.needs_redraw = true;
        }

        Event::AccountUpdated(a) => {
            app.account = Some(a);
            app.push_equity();
        }
        Event::PositionsUpdated(p) => {
            app.positions = p;
            if app.positions_state.selected().is_none() && !app.positions.is_empty() {
                app.positions_state.select(Some(0));
            }
        }
        Event::OrdersUpdated(o) => {
            app.orders = o;
            if app.orders_state.selected().is_none() && !app.orders.is_empty() {
                app.orders_state.select(Some(0));
            }
        }
        Event::TradeHistoryLoaded { orders, truncated } => {
            app.history.set_orders(&orders, truncated);
        }
        Event::TradeHistoryFailed(message) => {
            tracing::warn!("Trade history load failed: {message}");
            app.history.set_error(message);
        }
        Event::EquityChartLoaded {
            period,
            equity,
            timestamps,
        } => {
            app.equity_view.accept(&period, equity, timestamps);
        }
        Event::EquityChartFailed { period, message } => {
            tracing::warn!("Equity chart load failed: {message}");
            app.equity_view.fail(&period, message);
        }
        Event::ClockUpdated(c) => app.clock = Some(c),
        Event::WatchlistsListed(lists) => app.set_watchlists(lists),
        // An update for a list other than the active one is a poll that was
        // already in flight when the user cycled away; drop it.
        Event::WatchlistUpdated(w)
            if app.active_watchlist_id.is_some_and(|active| active != w.id) => {}
        Event::WatchlistUpdated(w) => {
            // Push new symbol list to the market stream for resubscription
            let symbols: Vec<String> = w.assets.iter().map(|a| a.symbol.clone()).collect();
            let _ = app.symbol_tx.send(symbols);
            if app.watchlist_state.selected().is_none() && !w.assets.is_empty() {
                app.watchlist_state.select(Some(0));
            }
            app.watchlist = Some(w);
        }
        Event::WatchlistUnavailable => {
            app.watchlist_unavailable = true;
        }
        Event::MarketQuote(q) => {
            // Evaluate price alerts before inserting the new quote so we can
            // detect the crossing direction using the previous quote value.
            evaluate_price_alert(app, &q);
            app.quotes.insert(q.symbol.clone(), q);
            // Push a streaming equity sample between REST polls so the chart
            // reflects live price movement without extra API calls.
            app.push_equity_from_quotes();
        }
        Event::TradeUpdate {
            order: o,
            event_type,
        } => {
            if app.prefs.notifications.fill_notifications_enabled {
                if let Some(msg) = fill_notification_text(&o, &event_type) {
                    app.push_fill_notification(msg);
                }
            }
            if let Some(existing) = app.orders.iter_mut().find(|x| x.id == o.id) {
                *existing = o;
            } else {
                app.orders.insert(0, o);
            }
        }
        // Sent after a manual refresh: only "Refreshing…" is finished with, so
        // an error from that refresh or the action before it stays up.
        Event::StatusMsg(msg) if msg.is_empty() => app.clear_status(REFRESHING_STATUS),
        Event::StatusMsg(msg) => app.push_status(StatusMessage::persistent(msg)),
        Event::StreamConnected(kind) => match kind {
            StreamKind::Market => {
                app.market_stream_ok = true;
                app.market_stream_reconnecting = false;
                app.market_reconnect_attempt = 0;
            }
            StreamKind::Account => {
                app.account_stream_ok = true;
                app.account_stream_reconnecting = false;
                app.account_reconnect_attempt = 0;
            }
        },
        Event::StreamReconnecting { kind, attempt } => match kind {
            StreamKind::Market => {
                app.market_stream_ok = false;
                app.market_stream_reconnecting = true;
                app.market_reconnect_attempt = attempt;
            }
            StreamKind::Account => {
                app.account_stream_ok = false;
                app.account_stream_reconnecting = true;
                app.account_reconnect_attempt = attempt;
            }
        },
        Event::StreamDisconnected(kind) => match kind {
            StreamKind::Market => {
                app.market_stream_ok = false;
                app.market_stream_reconnecting = false;
            }
            StreamKind::Account => {
                app.account_stream_ok = false;
                app.account_stream_reconnecting = false;
            }
        },
        Event::PortfolioHistoryLoaded(data) => {
            // Convert dollar values → cents (u64) to match equity_history format.
            // Keep all samples; ongoing push_equity() calls will append new ones.
            app.equity_history = data.into_iter().map(|v| (v * 100.0) as u64).collect();
        }
        Event::SnapshotsUpdated(snapshots) => {
            app.snapshots = snapshots;
        }
        Event::IntradayBarsReceived { symbol, bars } => {
            // Record fetch time before storing bars so the Tick handler can
            // schedule the next periodic refresh from this instant.
            app.intraday_fetched_at
                .insert(symbol.clone(), Instant::now());
            app.intraday_bars.insert(symbol, bars);
        }
        Event::Paste(text) => handle_paste(app, &text),
        Event::NewsReceived { symbol, articles } => {
            app.news_failed.remove(&symbol);
            app.news_cache.insert(symbol, articles);
        }
        Event::NewsFailed(symbol) => {
            app.news_failed.insert(symbol);
        }
        Event::FetchStarted => app.request_started(),
        Event::FetchComplete => app.request_finished(),
        Event::Tick => {
            // Advance spinner frame while any fetch is in-flight.
            if app.pending_requests > 0 {
                app.tick_spinner();
            }
            // Pop the front entry if it has expired; keep popping while the
            // next front is also expired so stale messages never block fresh ones.
            loop {
                match app.status_queue.front() {
                    Some(m) if m.expires_at.is_some_and(|e| e <= Instant::now()) => {
                        app.status_queue.pop_front();
                    }
                    _ => break,
                }
            }
            // Periodically re-fetch intraday bars while a symbol/position-detail modal is open.
            let detail_symbol = match &app.modal {
                Some(Modal::SymbolDetail(s)) => Some(s.clone()),
                Some(Modal::PositionDetail { symbol }) => Some(symbol.clone()),
                _ => None,
            };
            if let Some(symbol) = detail_symbol {
                let due = app
                    .intraday_fetched_at
                    .get(&symbol)
                    .map(|t| t.elapsed() >= INTRADAY_REFRESH_INTERVAL)
                    .unwrap_or(false);
                if due {
                    let _ = app
                        .command_tx
                        .try_send(Command::FetchIntradayBars(symbol.clone()));
                }
            }
        }
        Event::Quit => app.should_quit = true,
    }

    request_history_if_needed(app);
}

/// Ask for the closed orders when the History panel is showing and has none
/// loaded, in flight or failed. Runs after every event, so a visit by any
/// route (key, Tab, mouse) triggers the load, and a full command queue is
/// retried on the next tick.
fn request_history_if_needed(app: &mut App) {
    if app.active_tab != Tab::History || !app.history.needs_fetch() {
        return;
    }
    match app.command_tx.try_send(Command::FetchTradeHistory) {
        Ok(()) => app.history.loading = true,
        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
            tracing::error!("command channel closed; command handler has stopped");
            app.history
                .set_error("command handler stopped — restart app".into());
        }
    }
}

/// Handle bracketed-paste text.
///
/// The bulk-import dialog takes the text verbatim so pasted newlines separate
/// symbols instead of submitting. Everywhere else the paste is replayed as
/// individual key presses, which is how the terminal delivered it before
/// bracketed paste was enabled.
fn handle_paste(app: &mut App, text: &str) {
    if let Some(Modal::BulkImport { input, .. }) = &mut app.modal {
        input.push_str(&text.replace('\r', "").to_ascii_uppercase());
        return;
    }
    for ch in text.chars().filter(|&c| c != '\r') {
        let code = if ch == '\n' {
            KeyCode::Enter
        } else {
            KeyCode::Char(ch)
        };
        handle_key(
            app,
            crossterm::event::KeyEvent::new(code, KeyModifiers::NONE),
        );
    }
}

fn handle_key(app: &mut App, key: crossterm::event::KeyEvent) {
    // Modal takes full priority
    if app.modal.is_some() {
        handle_modal_key(app, key);
        return;
    }

    // Search mode intercepts printable keys
    if app.searching {
        handle_search_key(app, key);
        return;
    }

    // An open trade-history filter prompt takes every key, like a text field.
    if app.active_tab == Tab::History && app.history.prompt.is_some() {
        handle_history_key(app, key);
        return;
    }

    // Global shortcuts
    match key.code {
        KeyCode::Char('q') => app.should_quit = true,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.should_quit = true
        }
        KeyCode::Char('?') => app.modal = Some(Modal::Help),
        // 'A' opens the price-alert dialog when on the Watchlist tab;
        // on every other tab it opens the About screen.
        KeyCode::Char('A') if app.active_tab != Tab::Watchlist => app.modal = Some(Modal::About),
        // '1'/'2'/'3' switch panels globally, but yield to the Orders panel so those
        // keys can switch sub-tabs (Open / Filled / Cancelled) when Orders is active.
        KeyCode::Char('1') if app.active_tab != Tab::Orders => {
            app.active_tab = Tab::Account;
        }
        KeyCode::Char('2') if app.active_tab != Tab::Orders => {
            app.equity_chart_cursor = None;
            app.active_tab = Tab::Watchlist;
        }
        KeyCode::Char('3') if app.active_tab != Tab::Orders => {
            app.equity_chart_cursor = None;
            app.active_tab = Tab::Positions;
        }
        KeyCode::Char('4') => {
            app.equity_chart_cursor = None;
            app.active_tab = Tab::Orders;
        }
        KeyCode::Char('5') => {
            app.equity_chart_cursor = None;
            app.active_tab = Tab::History;
        }
        KeyCode::Tab => {
            if app.active_tab != Tab::Account {
                app.equity_chart_cursor = None;
            }
            app.active_tab = app.active_tab.next();
        }
        KeyCode::BackTab => {
            if app.active_tab != Tab::Account {
                app.equity_chart_cursor = None;
            }
            app.active_tab = app.active_tab.prev();
        }
        KeyCode::Char('r') => {
            // The closed-order history is not part of the poll; reload it on demand.
            app.history.invalidate();
            app.push_transient_status(REFRESHING_STATUS);
            app.refresh_notify.notify_one();
        }
        KeyCode::Char('T') => {
            app.cycle_theme();
            app.push_transient_status(format!("Theme: {}", app.current_theme.display_name()));
        }
        KeyCode::Char('W') => {
            app.modal = Some(Modal::ConfirmAccountToggle {
                target: app.toggle_target(),
            });
        }
        KeyCode::Char('P') => {
            let mut state = PrefsState::new(&app.prefs);
            state.live_saved =
                crate::credentials::load_from_keychain(crate::config::AlpacaEnv::Live);
            state.paper_saved =
                crate::credentials::load_from_keychain(crate::config::AlpacaEnv::Paper);
            // Supplement with in-memory creds for the active env when keychain
            // returned nothing (e.g. credentials loaded from env vars this session).
            if state.live_saved.is_none()
                && app.config.env == crate::config::AlpacaEnv::Live
                && !app.config.key.is_empty()
            {
                state.live_saved = Some((app.config.key.clone(), app.config.secret.clone()));
            }
            if state.paper_saved.is_none()
                && app.config.env == crate::config::AlpacaEnv::Paper
                && !app.config.key.is_empty()
            {
                state.paper_saved = Some((app.config.key.clone(), app.config.secret.clone()));
            }
            app.modal = Some(Modal::Preferences(state));
        }
        // Copy focused symbol to clipboard (Watchlist, Positions, Orders)
        KeyCode::Char('c') if app.active_tab != Tab::Orders => {
            copy_focused_symbol(app);
        }
        // Global symbol search: Ctrl-F from any tab, or '/' from non-Watchlist tabs.
        KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.modal = Some(Modal::GlobalSearch {
                query: String::new(),
            });
        }
        // The Watchlist and History panels use '/' to filter their own rows.
        KeyCode::Char('/') if !matches!(app.active_tab, Tab::Watchlist | Tab::History) => {
            app.modal = Some(Modal::GlobalSearch {
                query: String::new(),
            });
        }
        _ => handle_panel_key(app, key),
    }
}

/// Copies the currently focused symbol to the system clipboard and sets a
/// transient status message.  If no row is selected, or the clipboard is
/// unavailable, an informational status is shown instead.
fn copy_focused_symbol(app: &mut App) {
    match app.focused_symbol() {
        None => app.push_transient_status("No symbol selected"),
        Some(symbol) => match clipboard::copy_to_clipboard(&symbol) {
            Ok(()) => app.push_transient_status(format!("Copied {symbol} to clipboard")),
            Err(e) => app.push_transient_status(e),
        },
    }
}

fn handle_panel_key(app: &mut App, key: crossterm::event::KeyEvent) {
    match app.active_tab.clone() {
        Tab::Account => handle_account_key(app, key),
        Tab::Watchlist => handle_watchlist_key(app, key),
        Tab::Positions => handle_positions_key(app, key),
        Tab::Orders => handle_orders_key(app, key),
        Tab::History => handle_history_key(app, key),
    }
}

/// Handle keys specific to the Account tab.
///
/// `←` / `h` and `→` / `l` move the equity-chart crosshair left and right
/// one data point at a time.  `Esc` dismisses the crosshair.
fn handle_account_key(app: &mut App, key: crossterm::event::KeyEvent) {
    // Range toggle works regardless of whether history is loaded.
    if key.code == KeyCode::Char('p') {
        app.equity_range = app.equity_range.cycle();
        app.equity_history.clear();
        app.equity_chart_cursor = None;
        let (period, timeframe) = app.equity_range.api_params();
        let _ = app.command_tx.try_send(Command::FetchPortfolioHistory {
            period: period.to_string(),
            timeframe: timeframe.to_string(),
        });
        app.push_transient_status(format!("Equity range: {}", app.equity_range.label()));
        return;
    }

    // 'e' opens the full-size equity chart, whether or not the small one has data.
    if key.code == KeyCode::Char('e') {
        app.modal = Some(Modal::EquityChart);
        crate::input::request_equity_chart(app);
        return;
    }

    let n = app.equity_history.len();
    if n == 0 {
        return;
    }
    match key.code {
        KeyCode::Left | KeyCode::Char('h') => {
            let cur = app.equity_chart_cursor.unwrap_or(n - 1);
            app.equity_chart_cursor = Some(cur.saturating_sub(1));
        }
        KeyCode::Right | KeyCode::Char('l') => {
            let cur = app.equity_chart_cursor.unwrap_or(0);
            app.equity_chart_cursor = Some((cur + 1).min(n - 1));
        }
        KeyCode::Esc => {
            app.equity_chart_cursor = None;
        }
        _ => {}
    }
}

/// Build a human-readable status bar notification for a trade update event.
///
/// Returns `None` for events that don't warrant a notification (e.g. `pending_new`).
fn fill_notification_text(order: &crate::types::Order, event_type: &str) -> Option<String> {
    let side = order.side.to_uppercase();
    let symbol = &order.symbol;
    let qty = order.qty.map_or_else(|| "?".to_string(), |q| q.to_string());
    let filled_qty = order.filled_qty;

    match event_type {
        "fill" => {
            let price_suffix = order
                .filled_avg_price
                .map(|p| format!(" @ ${p}"))
                .unwrap_or_default();
            Some(format!("✓ {side} {qty} {symbol} filled{price_suffix}"))
        }
        "partial_fill" => {
            let price_suffix = order
                .filled_avg_price
                .map(|p| format!(" @ ${p}"))
                .unwrap_or_default();
            Some(format!(
                "~ {side} {filled_qty}/{qty} {symbol} partial fill{price_suffix}"
            ))
        }
        "rejected" | "expired" | "suspended" => {
            Some(format!("✗ {side} {qty} {symbol} {event_type}"))
        }
        "canceled" => Some(format!("✗ {side} {qty} {symbol} canceled")),
        _ => None,
    }
}

/// Evaluate price alerts for an incoming market quote.
///
/// Derives a mid-price from the quote (ask → bid → fallback) and compares it
/// against any stored thresholds for the quote's symbol.  When a threshold is
/// crossed:
///   - A status bar message is pushed (e.g. `"🔔 AAPL above $185.00 — alert triggered!"`).
///   - The ASCII BEL character (`\x07`) is written to stdout so the terminal
///     rings the bell.
///   - The `triggered` flag is set so the same alert does not fire again on
///     the very next quote while the price remains above/below the threshold.
///
/// The triggered flag is reset to `false` when the price moves back across
/// the boundary (i.e. the condition is no longer met), allowing the alert to
/// fire again if the price subsequently crosses the threshold once more.
fn evaluate_price_alert(app: &mut App, q: &crate::types::Quote) {
    let clean = |p: Option<f64>| p.filter(|&v| v > 0.0);
    // Derive mid-price from ask / bid; skip if no price is available.
    let price = match (clean(q.ap), clean(q.bp)) {
        (Some(a), Some(b)) => (a + b) / 2.0,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        _ => return,
    };

    let symbol = q.symbol.clone();

    // Derive the previous price from the previous quote (if any) or snapshot (if any).
    let prev_price = app
        .quotes
        .get(&symbol)
        .map(|prev_q| match (clean(prev_q.ap), clean(prev_q.bp)) {
            (Some(a), Some(b)) => (a + b) / 2.0,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            _ => 0.0,
        })
        .filter(|&p| p > 0.0)
        .or_else(|| {
            app.snapshots.get(&symbol).and_then(|s| {
                let clean_f64 = |val: f64| if val > 0.0 { Some(val) } else { None };
                s.latest_trade
                    .as_ref()
                    .and_then(|t| clean_f64(t.p))
                    .or_else(|| s.daily_bar.as_ref().and_then(|b| clean_f64(b.c)))
                    .or_else(|| s.prev_daily_bar.as_ref().and_then(|b| clean_f64(b.c)))
            })
        });

    // Collect threshold values and current trigger states up front so we
    // don't hold a mutable borrow on `app.price_alerts` while calling the
    // status-push helpers (which also borrow `app` mutably).
    let (above, below, above_triggered, below_triggered) = {
        let alert = match app.price_alerts.get(&symbol) {
            Some(a) => a,
            None => return,
        };
        (
            alert.above,
            alert.below,
            alert.above_triggered,
            alert.below_triggered,
        )
    };

    // ── Above threshold ───────────────────────────────────────────────────────
    if let Some(threshold) = above {
        if price >= threshold {
            if !above_triggered {
                let is_crossing = prev_price.is_some_and(|prev| prev < threshold);
                if is_crossing {
                    let msg = format!(
                        "🔔 {symbol} above ${threshold:.2} — alert triggered! (${price:.2})"
                    );
                    app.push_transient_status(msg);
                    // Ring the terminal bell.
                    let _ = std::io::Write::write_all(&mut std::io::stdout(), b"\x07");
                }
                if let Some(a) = app.price_alerts.get_mut(&symbol) {
                    a.above_triggered = true;
                }
            }
        } else if above_triggered {
            // Price retreated below the threshold — reset so it can fire again.
            if let Some(a) = app.price_alerts.get_mut(&symbol) {
                a.above_triggered = false;
            }
        }
    }

    // ── Below threshold ───────────────────────────────────────────────────────
    if let Some(threshold) = below {
        if price <= threshold {
            if !below_triggered {
                let is_crossing = prev_price.is_some_and(|prev| prev > threshold);
                if is_crossing {
                    let msg = format!(
                        "🔔 {symbol} below ${threshold:.2} — alert triggered! (${price:.2})"
                    );
                    app.push_transient_status(msg);
                    let _ = std::io::Write::write_all(&mut std::io::stdout(), b"\x07");
                }
                if let Some(a) = app.price_alerts.get_mut(&symbol) {
                    a.below_triggered = true;
                }
            }
        } else if below_triggered {
            // Price risen back above the threshold — reset.
            if let Some(a) = app.price_alerts.get_mut(&symbol) {
                a.below_triggered = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_helpers::*;
    use crate::app::LOADING_STATUS;
    use crate::app::{Modal, OrdersSubTab, Tab};
    use crate::commands::Command;
    use crate::events::{Event, StreamKind};
    use crate::types::{AccountInfo, MarketClock, Order, Quote};
    use crate::types::{AssetId, OrderId, WatchlistId};
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::layout::Rect;
    use rust_decimal_macros::dec;

    fn key(code: KeyCode) -> Event {
        Event::Input(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(code: KeyCode) -> Event {
        Event::Input(KeyEvent::new(code, KeyModifiers::CONTROL))
    }

    fn mouse_click(col: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn mouse_move(col: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    // ── Data events ───────────────────────────────────────────────────────────

    #[test]
    fn resize_event_sets_needs_redraw() {
        let mut app = make_test_app();
        assert!(!app.needs_redraw);
        update(&mut app, Event::Resize(80, 24));
        assert!(app.needs_redraw, "needs_redraw must be true after resize");
    }

    #[test]
    fn resize_event_does_not_quit_or_change_state() {
        let mut app = make_test_app();
        update(&mut app, Event::Resize(120, 40));
        assert!(!app.should_quit);
        assert_eq!(app.active_tab, Tab::Account);
        assert!(app.needs_redraw);
    }

    #[test]
    fn account_updated_sets_account_and_pushes_equity() {
        let mut app = make_test_app();
        let acc = AccountInfo {
            equity: dec!(500),
            status: "ACTIVE".into(),
            ..Default::default()
        };
        update(&mut app, Event::AccountUpdated(acc));
        assert!(app.account.is_some());
        assert_eq!(app.equity_history.len(), 1);
    }

    #[test]
    fn positions_updated_empty_does_not_select() {
        let mut app = make_test_app();
        update(&mut app, Event::PositionsUpdated(vec![]));
        assert_eq!(app.positions_state.selected(), None);
    }

    #[test]
    fn positions_updated_non_empty_auto_selects_zero() {
        let mut app = make_test_app();
        let pos = vec![crate::types::Position {
            symbol: "AAPL".into(),
            qty: dec!(10),
            avg_entry_price: dec!(100),
            current_price: dec!(110),
            market_value: dec!(1100),
            unrealized_pl: dec!(100),
            unrealized_plpc: dec!(0.1),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }];
        update(&mut app, Event::PositionsUpdated(pos));
        assert_eq!(app.positions_state.selected(), Some(0));
    }

    #[test]
    fn orders_updated_non_empty_auto_selects_zero() {
        let mut app = make_test_app();
        let orders = vec![make_order("o1", "accepted")];
        update(&mut app, Event::OrdersUpdated(orders));
        assert_eq!(app.orders_state.selected(), Some(0));
    }

    #[test]
    fn watchlist_updated_auto_selects_zero() {
        let mut app = make_test_app();
        let wl = make_watchlist(&["AAPL", "TSLA"]);
        update(&mut app, Event::WatchlistUpdated(wl));
        assert!(app.watchlist.is_some());
        assert_eq!(app.watchlist_state.selected(), Some(0));
    }

    #[test]
    fn watchlist_unavailable_sets_flag() {
        let mut app = make_test_app();
        assert!(!app.watchlist_unavailable);
        update(&mut app, Event::WatchlistUnavailable);
        assert!(app.watchlist_unavailable);
    }

    #[test]
    fn watchlist_unavailable_is_idempotent() {
        let mut app = make_test_app();
        update(&mut app, Event::WatchlistUnavailable);
        update(&mut app, Event::WatchlistUnavailable);
        assert!(app.watchlist_unavailable);
    }

    #[test]
    fn trade_update_existing_replaces_in_place() {
        let mut app = make_test_app();
        app.orders = vec![make_order("o1", "accepted")];
        let updated = Order {
            id: OrderId::from_name("o1"),
            status: "filled".into(),
            ..make_order("o1", "filled")
        };
        update(
            &mut app,
            Event::TradeUpdate {
                order: updated,
                event_type: "fill".to_string(),
            },
        );
        assert_eq!(app.orders.len(), 1);
        assert_eq!(app.orders[0].status, "filled");
    }

    #[test]
    fn trade_update_new_id_prepends() {
        let mut app = make_test_app();
        app.orders = vec![make_order("o1", "accepted")];
        update(
            &mut app,
            Event::TradeUpdate {
                order: make_order("o2", "accepted"),
                event_type: "pending_new".to_string(),
            },
        );
        assert_eq!(app.orders.len(), 2);
        assert_eq!(app.orders[0].id, OrderId::from_name("o2"));
    }

    #[test]
    fn market_quote_inserted() {
        let mut app = make_test_app();
        let q = Quote {
            symbol: "AAPL".into(),
            ap: Some(185.0),
            bp: Some(184.9),
            ..Default::default()
        };
        update(&mut app, Event::MarketQuote(q));
        assert!(app.quotes.contains_key("AAPL"));
        assert_eq!(app.quotes["AAPL"].ap, Some(185.0));
    }

    #[test]
    fn clock_updated() {
        let mut app = make_test_app();
        let clock = MarketClock {
            is_open: true,
            ..Default::default()
        };
        update(&mut app, Event::ClockUpdated(clock));
        assert!(app.clock.as_ref().unwrap().is_open);
    }

    #[test]
    fn status_msg_updated() {
        let mut app = make_test_app();
        update(&mut app, Event::StatusMsg("hello".into()));
        assert_eq!(app.current_status_text(), "hello");
    }

    #[test]
    fn stream_connected_market_sets_flag() {
        let mut app = make_test_app();
        assert!(!app.market_stream_ok);
        update(&mut app, Event::StreamConnected(StreamKind::Market));
        assert!(app.market_stream_ok);
        assert!(
            !app.account_stream_ok,
            "account flag must remain unaffected"
        );
    }

    #[test]
    fn stream_connected_account_sets_flag() {
        let mut app = make_test_app();
        update(&mut app, Event::StreamConnected(StreamKind::Account));
        assert!(app.account_stream_ok);
        assert!(!app.market_stream_ok, "market flag must remain unaffected");
    }

    #[test]
    fn stream_disconnected_market_clears_flag() {
        let mut app = make_test_app();
        app.market_stream_ok = true;
        app.account_stream_ok = true;
        update(&mut app, Event::StreamDisconnected(StreamKind::Market));
        assert!(!app.market_stream_ok);
        assert!(app.account_stream_ok, "account flag must remain unaffected");
    }

    #[test]
    fn stream_disconnected_account_clears_flag() {
        let mut app = make_test_app();
        app.market_stream_ok = true;
        app.account_stream_ok = true;
        update(&mut app, Event::StreamDisconnected(StreamKind::Account));
        assert!(!app.account_stream_ok);
        assert!(app.market_stream_ok, "market flag must remain unaffected");
    }

    #[test]
    fn stream_connected_then_disconnected_roundtrip() {
        let mut app = make_test_app();
        update(&mut app, Event::StreamConnected(StreamKind::Market));
        update(&mut app, Event::StreamConnected(StreamKind::Account));
        assert!(app.market_stream_ok && app.account_stream_ok);
        update(&mut app, Event::StreamDisconnected(StreamKind::Market));
        assert!(!app.market_stream_ok);
        assert!(app.account_stream_ok);
    }

    // ── StreamReconnecting ────────────────────────────────────────────────────

    #[test]
    fn stream_reconnecting_market_sets_reconnecting_state() {
        let mut app = make_test_app();
        update(
            &mut app,
            Event::StreamReconnecting {
                kind: StreamKind::Market,
                attempt: 1,
            },
        );
        assert!(
            !app.market_stream_ok,
            "stream should not be ok while reconnecting"
        );
        assert!(
            app.market_stream_reconnecting,
            "reconnecting flag should be set"
        );
        assert_eq!(app.market_reconnect_attempt, 1);
        // account stream must remain unaffected
        assert!(!app.account_stream_reconnecting);
        assert_eq!(app.account_reconnect_attempt, 0);
    }

    #[test]
    fn stream_reconnecting_account_sets_reconnecting_state() {
        let mut app = make_test_app();
        update(
            &mut app,
            Event::StreamReconnecting {
                kind: StreamKind::Account,
                attempt: 2,
            },
        );
        assert!(!app.account_stream_ok);
        assert!(app.account_stream_reconnecting);
        assert_eq!(app.account_reconnect_attempt, 2);
        // market stream must remain unaffected
        assert!(!app.market_stream_reconnecting);
        assert_eq!(app.market_reconnect_attempt, 0);
    }

    #[test]
    fn stream_reconnecting_increments_attempt_counter() {
        let mut app = make_test_app();
        for attempt in 1..=3 {
            update(
                &mut app,
                Event::StreamReconnecting {
                    kind: StreamKind::Market,
                    attempt,
                },
            );
            assert_eq!(app.market_reconnect_attempt, attempt);
        }
    }

    #[test]
    fn stream_connected_clears_reconnecting_state_for_market() {
        let mut app = make_test_app();
        app.market_stream_reconnecting = true;
        app.market_reconnect_attempt = 3;
        update(&mut app, Event::StreamConnected(StreamKind::Market));
        assert!(app.market_stream_ok);
        assert!(
            !app.market_stream_reconnecting,
            "reconnecting flag should be cleared on connect"
        );
        assert_eq!(
            app.market_reconnect_attempt, 0,
            "attempt counter should reset on connect"
        );
    }

    #[test]
    fn stream_connected_clears_reconnecting_state_for_account() {
        let mut app = make_test_app();
        app.account_stream_reconnecting = true;
        app.account_reconnect_attempt = 5;
        update(&mut app, Event::StreamConnected(StreamKind::Account));
        assert!(app.account_stream_ok);
        assert!(!app.account_stream_reconnecting);
        assert_eq!(app.account_reconnect_attempt, 0);
    }

    #[test]
    fn stream_disconnected_clears_reconnecting_flag_for_market() {
        let mut app = make_test_app();
        app.market_stream_ok = true;
        app.market_stream_reconnecting = true;
        app.market_reconnect_attempt = 3;
        update(&mut app, Event::StreamDisconnected(StreamKind::Market));
        assert!(!app.market_stream_ok);
        assert!(
            !app.market_stream_reconnecting,
            "permanent disconnect should clear reconnecting flag"
        );
        // attempt counter is intentionally kept so the UI can show "OFFLINE"
        assert_eq!(app.market_reconnect_attempt, 3);
    }

    #[test]
    fn stream_disconnected_clears_reconnecting_flag_for_account() {
        let mut app = make_test_app();
        app.account_stream_ok = true;
        app.account_stream_reconnecting = true;
        app.account_reconnect_attempt = 2;
        update(&mut app, Event::StreamDisconnected(StreamKind::Account));
        assert!(!app.account_stream_ok);
        assert!(!app.account_stream_reconnecting);
        assert_eq!(app.account_reconnect_attempt, 2);
    }

    #[test]
    fn quit_event_sets_flag() {
        let mut app = make_test_app();
        update(&mut app, Event::Quit);
        assert!(app.should_quit);
    }

    // ── PortfolioHistoryLoaded ────────────────────────────────────────────────

    #[test]
    fn portfolio_history_loaded_replaces_equity_history() {
        let mut app = make_test_app();
        let data = vec![1000.0_f64, 1001.5, 1002.0];
        update(&mut app, Event::PortfolioHistoryLoaded(data));
        assert_eq!(app.equity_history, vec![100000, 100150, 100200]);
    }

    #[test]
    fn portfolio_history_loaded_overwrites_existing_history() {
        let mut app = make_test_app();
        app.equity_history = vec![99999];
        let data = vec![500.0_f64, 600.0];
        update(&mut app, Event::PortfolioHistoryLoaded(data));
        assert_eq!(app.equity_history, vec![50000, 60000]);
    }

    #[test]
    fn portfolio_history_loaded_empty_vec_clears_history() {
        let mut app = make_test_app();
        app.equity_history = vec![12345];
        update(&mut app, Event::PortfolioHistoryLoaded(vec![]));
        assert!(app.equity_history.is_empty());
    }

    #[test]
    fn portfolio_history_loaded_preserves_all_samples() {
        let mut app = make_test_app();
        let data: Vec<f64> = (0..390).map(|i| 100.0 + i as f64 * 0.1).collect();
        update(&mut app, Event::PortfolioHistoryLoaded(data));
        assert_eq!(
            app.equity_history.len(),
            390,
            "all intraday samples should be kept"
        );
    }

    #[test]
    fn tick_is_noop() {
        let mut app = make_test_app();
        let before_status = app.current_status_text().to_owned();
        update(&mut app, Event::Tick);
        assert!(!app.should_quit);
        assert_eq!(app.current_status_text(), before_status);
    }

    #[test]
    fn tick_clears_expired_transient_status_msg() {
        use std::time::{Duration, Instant};
        let mut app = make_test_app();
        // Set an already-expired transient message.
        app.status_queue.clear();
        app.status_queue.push_back(crate::app::StatusMessage {
            text: "Order submitted".into(),
            expires_at: Some(Instant::now() - Duration::from_secs(1)),
        });
        update(&mut app, Event::Tick);
        assert!(
            app.current_status_text().is_empty(),
            "expired transient message should be cleared"
        );
    }

    #[test]
    fn tick_does_not_clear_unexpired_transient_status_msg() {
        use std::time::{Duration, Instant};
        let mut app = make_test_app();
        // Set a transient message that expires in the far future.
        app.status_queue.clear();
        app.status_queue.push_back(crate::app::StatusMessage {
            text: "Refreshing…".into(),
            expires_at: Some(Instant::now() + Duration::from_secs(60)),
        });
        update(&mut app, Event::Tick);
        assert_eq!(
            app.current_status_text(),
            "Refreshing…",
            "non-expired message must not be cleared"
        );
    }

    #[test]
    fn tick_does_not_clear_persistent_status_msg() {
        let mut app = make_test_app();
        app.status_queue.clear();
        app.status_queue
            .push_back(crate::app::StatusMessage::persistent("Loading…"));
        update(&mut app, Event::Tick);
        assert_eq!(
            app.current_status_text(),
            "Loading…",
            "persistent message must survive tick"
        );
    }

    #[test]
    fn status_msg_transient_has_expiry() {
        let msg = crate::app::StatusMessage::with_ttl(
            "Submitting order…",
            std::time::Duration::from_secs(3),
        );
        assert!(!msg.text.is_empty());
        assert!(
            msg.expires_at.is_some(),
            "transient message must have an expiry"
        );
    }

    #[test]
    fn status_msg_persistent_has_no_expiry() {
        let msg = crate::app::StatusMessage::persistent("Error: unauthorized");
        assert!(
            msg.expires_at.is_none(),
            "persistent message must have no expiry"
        );
    }

    #[test]
    fn message_pushed_after_startup_becomes_visible() {
        let mut app = make_test_app();
        app.push_status(StatusMessage::persistent(LOADING_STATUS));
        update(&mut app, Event::StatusMsg("Order submitted".into()));
        assert_eq!(app.current_status_text(), "Order submitted");
    }

    #[test]
    fn loading_clears_when_the_first_refresh_completes() {
        let mut app = make_test_app();
        app.push_status(StatusMessage::persistent(LOADING_STATUS));
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchComplete);
        assert_eq!(app.current_status_text(), LOADING_STATUS);
        update(&mut app, Event::FetchComplete);
        assert_eq!(app.current_status_text(), "");
    }

    #[test]
    fn empty_status_msg_keeps_an_error_and_clears_refreshing() {
        let mut app = make_test_app();
        update(&mut app, Event::StatusMsg("Order error: rejected".into()));
        update(&mut app, Event::StatusMsg(String::new()));
        assert_eq!(app.current_status_text(), "Order error: rejected");

        app.status_queue.clear();
        app.push_transient_status(REFRESHING_STATUS);
        update(&mut app, Event::StatusMsg(String::new()));
        assert_eq!(app.current_status_text(), "");
    }

    /// Lets the message on screen run out, as if its display time had passed.
    fn expire_front(app: &mut App) {
        let front = app.status_queue.front_mut().expect("a message on screen");
        assert!(front.expires_at.is_some(), "{} never expires", front.text);
        front.expires_at = Some(std::time::Instant::now());
        update(app, Event::Tick);
    }

    #[test]
    fn an_error_is_not_dropped_when_newer_messages_arrive() {
        let mut app = make_test_app();
        update(&mut app, Event::StatusMsg("Order error: rejected".into()));
        update(&mut app, Event::StatusMsg("Positions error: 500".into()));
        app.push_fill_notification("Filled AAPL");
        update(&mut app, Event::Tick);
        assert_eq!(app.current_status_text(), "Order error: rejected");
        expire_front(&mut app);
        assert_eq!(app.current_status_text(), "Positions error: 500");
        expire_front(&mut app);
        assert_eq!(app.current_status_text(), "Filled AAPL");
    }

    #[test]
    fn a_message_queued_behind_an_error_outlasts_it() {
        let mut app = make_test_app();
        update(&mut app, Event::StatusMsg("Order error: rejected".into()));
        app.push_transient_status("Submitting order…");
        let error_ends = app.status_queue[0].expires_at.expect("superseded");
        let next_ends = app.status_queue[1].expires_at.expect("transient");
        assert!(next_ends >= error_ends + std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_repeated_persistent_message_is_queued_once() {
        let mut app = make_test_app();
        for _ in 0..3 {
            update(&mut app, Event::StatusMsg("Account error: 500".into()));
            update(&mut app, Event::StatusMsg("Orders error: 500".into()));
        }
        assert_eq!(app.status_queue.len(), 2);
    }

    #[test]
    fn a_second_identical_confirmation_is_not_swallowed() {
        let mut app = make_test_app();
        update(&mut app, Event::StatusMsg("Order submitted".into()));
        app.push_transient_status("Submitting order…");
        update(&mut app, Event::StatusMsg("Order submitted".into()));
        let queued: Vec<_> = app.status_queue.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(queued, ["Submitting order…", "Order submitted"]);
    }

    #[test]
    fn status_queue_multiple_messages_display_first_then_second() {
        use crate::app::StatusMessage;
        use std::time::{Duration, Instant};
        let mut app = make_test_app();
        // Push an expired transient message first, then a persistent one.
        app.status_queue.push_back(StatusMessage {
            text: "First".into(),
            expires_at: Some(Instant::now() - Duration::from_secs(1)),
        });
        app.status_queue
            .push_back(StatusMessage::persistent("Second"));
        // Front is "First" (expired), so current text shows it first.
        assert_eq!(app.current_status_text(), "First");
        // After a tick, "First" expires and "Second" becomes current.
        update(&mut app, Event::Tick);
        assert_eq!(app.current_status_text(), "Second");
    }

    #[test]
    fn status_queue_cap_drops_oldest_when_full() {
        use crate::app::StatusMessage;
        let mut app = make_test_app();
        for i in 0..5 {
            app.push_status(StatusMessage::persistent(format!("msg{i}")));
        }
        assert_eq!(app.status_queue.len(), 5);
        // Pushing a 6th should drop the oldest (msg0) and keep msg1..msg5.
        app.push_status(StatusMessage::persistent("msg5"));
        assert_eq!(app.status_queue.len(), 5);
        // The oldest "msg0" should be gone; the front is now "msg1".
        assert_eq!(app.current_status_text(), "msg1");
    }

    #[test]
    fn status_queue_tick_drains_all_expired_messages() {
        use crate::app::StatusMessage;
        use std::time::{Duration, Instant};
        let mut app = make_test_app();
        // Push three expired transient messages.
        for i in 0..3 {
            app.status_queue.push_back(StatusMessage {
                text: format!("old{i}"),
                expires_at: Some(Instant::now() - Duration::from_secs(1)),
            });
        }
        app.push_status(StatusMessage::persistent("fresh"));
        update(&mut app, Event::Tick);
        // All expired messages should be cleared, leaving only "fresh".
        assert_eq!(app.current_status_text(), "fresh");
        assert_eq!(app.status_queue.len(), 1);
    }

    #[test]
    fn push_status_first_message_becomes_current() {
        use crate::app::StatusMessage;
        let mut app = make_test_app();
        assert_eq!(app.current_status_text(), "");
        app.push_status(StatusMessage::persistent("hello"));
        assert_eq!(app.current_status_text(), "hello");
    }

    #[test]
    fn key_q_quits() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn key_ctrl_c_quits() {
        let mut app = make_test_app();
        update(&mut app, ctrl(KeyCode::Char('c')));
        assert!(app.should_quit);
    }

    #[test]
    fn key_question_mark_opens_help() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('?')));
        assert!(matches!(app.modal, Some(Modal::Help)));
    }

    #[test]
    fn key_question_mark_toggles_help_closed_when_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        update(&mut app, key(KeyCode::Char('?')));
        assert!(
            app.modal.is_none(),
            "second ? should dismiss the Help overlay"
        );
    }

    #[test]
    fn help_modal_any_key_closes() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        update(&mut app, key(KeyCode::Enter));
        assert!(app.modal.is_none(), "any key should close Help modal");
    }

    #[test]
    fn key_uppercase_a_opens_about() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('A')));
        assert!(matches!(app.modal, Some(Modal::About)));
    }

    #[test]
    fn about_modal_any_key_closes() {
        let mut app = make_test_app();
        app.modal = Some(Modal::About);
        update(&mut app, key(KeyCode::Enter));
        assert!(app.modal.is_none(), "any key should close About modal");
    }

    #[test]
    fn about_modal_space_closes() {
        let mut app = make_test_app();
        app.modal = Some(Modal::About);
        update(&mut app, key(KeyCode::Char(' ')));
        assert!(app.modal.is_none());
    }

    #[test]
    fn key_1_switches_to_account() {
        let mut app = make_test_app();
        app.active_tab = Tab::Positions; // not Orders, so '1' switches tab
        update(&mut app, key(KeyCode::Char('1')));
        assert_eq!(app.active_tab, Tab::Account);
    }

    #[test]
    fn key_4_switches_to_orders() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('4')));
        assert_eq!(app.active_tab, Tab::Orders);
    }

    #[test]
    fn key_tab_cycles_forward() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Tab));
        assert_eq!(app.active_tab, Tab::Watchlist);
    }

    #[test]
    fn key_backtab_cycles_backward() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::BackTab));
        assert_eq!(app.active_tab, Tab::History);
    }

    #[test]
    fn key_esc_closes_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        update(&mut app, key(KeyCode::Esc));
        assert!(app.modal.is_none());
    }

    #[test]
    fn key_r_sets_refreshing_status() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('r')));
        assert_eq!(app.current_status_text(), "Refreshing…");
    }

    // ── Watchlist panel keys ──────────────────────────────────────────────────

    fn watchlist_app() -> App {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA", "NVDA"]));
        app.watchlist_state.select(Some(0));
        app
    }

    #[test]
    fn watchlist_j_moves_down() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.watchlist_state.selected(), Some(1));
    }

    #[test]
    fn watchlist_j_clamps_at_end() {
        let mut app = watchlist_app();
        app.watchlist_state.select(Some(2)); // last row
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.watchlist_state.selected(), Some(2));
    }

    #[test]
    fn watchlist_k_moves_up() {
        let mut app = watchlist_app();
        app.watchlist_state.select(Some(2));
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.watchlist_state.selected(), Some(1));
    }

    #[test]
    fn watchlist_k_clamps_at_zero() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.watchlist_state.selected(), Some(0));
    }

    #[test]
    fn watchlist_gg_jumps_to_top() {
        let mut app = watchlist_app();
        app.watchlist_state.select(Some(2));
        update(&mut app, key(KeyCode::Char('g')));
        // first 'g' — sets pending, no jump yet
        assert_eq!(app.watchlist_state.selected(), Some(2));
        assert!(app.pending_g_at.is_some());
        update(&mut app, key(KeyCode::Char('g')));
        // second 'g' within timeout → jump to top
        assert_eq!(app.watchlist_state.selected(), Some(0));
        assert!(app.pending_g_at.is_none());
    }

    #[test]
    fn watchlist_g_single_sets_pending_no_jump() {
        let mut app = watchlist_app();
        app.watchlist_state.select(Some(2));
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(
            app.watchlist_state.selected(),
            Some(2),
            "single g must not jump"
        );
        assert!(app.pending_g_at.is_some());
    }

    #[test]
    fn watchlist_g_then_other_key_clears_pending() {
        let mut app = watchlist_app();
        app.watchlist_state.select(Some(2));
        update(&mut app, key(KeyCode::Char('g')));
        assert!(app.pending_g_at.is_some());
        update(&mut app, key(KeyCode::Char('j'))); // any other key
        assert!(app.pending_g_at.is_none());
        assert_eq!(
            app.watchlist_state.selected(),
            Some(2),
            "pending cleared, no jump"
        );
    }

    #[test]
    #[allow(non_snake_case)]
    fn watchlist_G_jumps_to_bottom() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('G')));
        assert_eq!(app.watchlist_state.selected(), Some(2));
    }

    #[test]
    fn watchlist_enter_opens_symbol_detail() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Enter));
        assert!(matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"));
    }

    #[test]
    fn watchlist_o_opens_order_entry_with_symbol() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('o')));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "AAPL"));
    }

    #[test]
    fn watchlist_a_opens_add_symbol() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('a')));
        assert!(matches!(&app.modal, Some(Modal::AddSymbol { .. })));
    }

    // ── Price alert: 'A' key (SetAlert modal) ─────────────────────────────────

    #[test]
    fn watchlist_uppercase_a_opens_set_alert_modal_with_symbol() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('A')));
        assert!(
            matches!(
                &app.modal,
                Some(Modal::SetAlert { symbol, .. }) if symbol == "AAPL"
            ),
            "expected SetAlert modal for AAPL, got: {:?}",
            app.modal
        );
    }

    #[test]
    fn watchlist_uppercase_a_without_selection_does_nothing() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        // No row selected
        update(&mut app, key(KeyCode::Char('A')));
        assert!(
            app.modal.is_none(),
            "no modal should open without a selection"
        );
    }

    #[test]
    fn watchlist_uppercase_a_prefills_existing_alert() {
        let mut app = watchlist_app();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                below: Some(150.0),
                ..Default::default()
            },
        );
        update(&mut app, key(KeyCode::Char('A')));
        match &app.modal {
            Some(Modal::SetAlert {
                above_input,
                below_input,
                ..
            }) => {
                assert_eq!(above_input, "200.00");
                assert_eq!(below_input, "150.00");
            }
            other => panic!("expected SetAlert modal, got: {:?}", other),
        }
    }

    #[test]
    fn watchlist_uppercase_c_clears_all_alerts() {
        let mut app = watchlist_app();
        app.prefs.safety.confirm_watchlist_remove = false;
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        app.price_alerts.insert(
            "MSFT".into(),
            crate::types::PriceAlert {
                below: Some(300.0),
                ..Default::default()
            },
        );
        assert_eq!(app.price_alerts.len(), 2);
        update(&mut app, key(KeyCode::Char('C')));
        assert!(app.price_alerts.is_empty());
        assert!(app
            .current_status_text()
            .contains("Cleared all price alerts (2)"));
    }

    #[test]
    fn watchlist_uppercase_c_with_confirmation_clears_all_alerts() {
        let mut app = watchlist_app();
        app.prefs.safety.confirm_watchlist_remove = true;
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        app.price_alerts.insert(
            "MSFT".into(),
            crate::types::PriceAlert {
                below: Some(300.0),
                ..Default::default()
            },
        );
        assert_eq!(app.price_alerts.len(), 2);

        // 1. Press Shift-C -> opens Modal::Confirm
        update(&mut app, key(KeyCode::Char('C')));
        assert_eq!(app.price_alerts.len(), 2); // not cleared yet
        assert!(matches!(app.modal, Some(Modal::Confirm { .. })));

        // 2. Press 'y' inside the modal to confirm -> clears alerts
        update(&mut app, key(KeyCode::Char('y')));
        assert!(app.price_alerts.is_empty());
        assert!(app.modal.is_none());
        assert!(app
            .current_status_text()
            .contains("Cleared all price alerts (2)"));
    }

    #[test]
    fn uppercase_a_on_non_watchlist_tab_opens_about() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char('A')));
        assert!(
            matches!(&app.modal, Some(Modal::About)),
            "expected About modal on non-watchlist tab, got: {:?}",
            app.modal
        );
    }

    // ── evaluate_price_alert ──────────────────────────────────────────────────

    fn make_quote(symbol: &str, ask: f64) -> crate::types::Quote {
        crate::types::Quote {
            symbol: symbol.into(),
            ap: Some(ask),
            bp: None,
            ..Default::default()
        }
    }

    #[test]
    fn alert_above_fires_when_price_crosses_threshold() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 199.0)));
        app.status_queue.clear();
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 201.0)));
        assert!(
            app.current_status_text().contains("above"),
            "status should mention 'above': {}",
            app.current_status_text()
        );
        assert!(
            app.price_alerts["AAPL"].above_triggered,
            "above_triggered should be set"
        );
    }

    #[test]
    fn alert_above_does_not_fire_below_threshold() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 199.0)));
        assert_eq!(
            app.current_status_text(),
            "",
            "no status should be set below threshold"
        );
        assert!(
            !app.price_alerts["AAPL"].above_triggered,
            "above_triggered should stay false"
        );
    }

    #[test]
    fn alert_above_does_not_fire_twice_consecutively() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 199.0)));
        app.status_queue.clear();
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 201.0)));
        let first_status = app.current_status_text().to_string();
        // Second tick still above threshold — should NOT fire again.
        // Drain the status so we can check nothing new was pushed.
        app.status_queue.clear();
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 202.0)));
        assert_eq!(
            app.current_status_text(),
            "",
            "second consecutive quote above threshold should not re-fire; first was: {first_status}"
        );
    }

    #[test]
    fn alert_above_resets_and_refires_after_price_retreats() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                above_triggered: true,
                ..Default::default()
            },
        );
        // Price drops below threshold → triggered flag should reset.
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 198.0)));
        assert!(
            !app.price_alerts["AAPL"].above_triggered,
            "above_triggered should reset when price retreats"
        );
        // Price rises back above threshold → should fire again.
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 201.0)));
        assert!(
            app.price_alerts["AAPL"].above_triggered,
            "above_triggered should re-fire after price crosses again"
        );
    }

    #[test]
    fn alert_below_fires_when_price_falls_below_threshold() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                below: Some(150.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 151.0)));
        app.status_queue.clear();
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 149.0)));
        assert!(
            app.current_status_text().contains("below"),
            "status should mention 'below': {}",
            app.current_status_text()
        );
        assert!(app.price_alerts["AAPL"].below_triggered);
    }

    #[test]
    fn alert_no_fire_for_symbol_without_alert() {
        let (mut app, _rx) = make_app_with_cmd();
        // No alerts configured for TSLA.
        update(&mut app, Event::MarketQuote(make_quote("TSLA", 999.0)));
        assert_eq!(app.current_status_text(), "");
    }

    #[test]
    fn alert_uses_mid_price_when_both_ask_and_bid_present() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 199.0)));
        app.status_queue.clear();
        // Ask=201, bid=199 → mid = 200.0; exactly at threshold → fires.
        let q = crate::types::Quote {
            symbol: "AAPL".into(),
            ap: Some(201.0),
            bp: Some(199.0),
            ..Default::default()
        };
        update(&mut app, Event::MarketQuote(q));
        assert!(
            app.price_alerts["AAPL"].above_triggered,
            "mid-price at threshold should trigger alert"
        );
    }

    #[test]
    fn alert_uses_bid_price_when_only_bid_present() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 199.0)));
        app.status_queue.clear();
        let q = crate::types::Quote {
            symbol: "AAPL".into(),
            ap: None,
            bp: Some(205.0),
            ..Default::default()
        };
        update(&mut app, Event::MarketQuote(q));
        assert!(
            app.price_alerts["AAPL"].above_triggered,
            "bid price should trigger alert if ask is missing"
        );
    }

    #[test]
    fn alert_skipped_when_quote_has_zero_prices() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                below: Some(100.0),
                ..Default::default()
            },
        );
        let q = crate::types::Quote {
            symbol: "AAPL".into(),
            ap: Some(0.0),
            bp: Some(0.0),
            ..Default::default()
        };
        update(&mut app, Event::MarketQuote(q));
        assert!(
            !app.price_alerts["AAPL"].above_triggered,
            "0.0 price should be filtered out and not trigger above alert"
        );
        assert!(
            !app.price_alerts["AAPL"].below_triggered,
            "0.0 price should be filtered out and not trigger below alert"
        );
    }

    #[test]
    fn alert_below_resets_and_refires_after_price_retreats() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                below: Some(150.0),
                below_triggered: true,
                ..Default::default()
            },
        );
        // Price rises above threshold → triggered flag should reset.
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 152.0)));
        assert!(
            !app.price_alerts["AAPL"].below_triggered,
            "below_triggered should reset when price retreats"
        );
        // Price drops back below threshold → should fire again.
        update(&mut app, Event::MarketQuote(make_quote("AAPL", 148.0)));
        assert!(
            app.price_alerts["AAPL"].below_triggered,
            "below_triggered should re-fire after price crosses again"
        );
    }

    #[test]
    fn watchlist_d_opens_confirm_remove_watchlist() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('d')));
        assert!(matches!(
            &app.modal,
            Some(Modal::ConfirmRemoveWatchlist { symbol, .. }) if symbol == "AAPL"
        ));
    }

    #[test]
    fn watchlist_slash_starts_search() {
        let mut app = watchlist_app();
        update(&mut app, key(KeyCode::Char('/')));
        assert!(app.searching);
    }

    // ── Orders panel keys ─────────────────────────────────────────────────────

    fn orders_app() -> App {
        let mut app = make_test_app();
        app.active_tab = Tab::Orders;
        app.orders = vec![make_order("o1", "accepted"), make_order("o2", "accepted")];
        app.orders_state.select(Some(0));
        app
    }

    #[test]
    fn orders_key_1_switches_to_open_subtab() {
        let mut app = orders_app();
        app.orders_subtab = OrdersSubTab::Filled;
        update(&mut app, key(KeyCode::Char('1')));
        assert_eq!(app.orders_subtab, OrdersSubTab::Open);
        assert_eq!(app.active_tab, Tab::Orders); // tab must NOT change
    }

    #[test]
    fn orders_key_2_switches_to_filled_subtab() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('2')));
        assert_eq!(app.orders_subtab, OrdersSubTab::Filled);
        assert_eq!(app.active_tab, Tab::Orders);
    }

    #[test]
    fn orders_key_3_switches_to_cancelled_subtab() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('3')));
        assert_eq!(app.orders_subtab, OrdersSubTab::Cancelled);
        assert_eq!(app.active_tab, Tab::Orders);
    }

    #[test]
    fn key_1_from_other_panels_still_switches_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        update(&mut app, key(KeyCode::Char('1')));
        assert_eq!(app.active_tab, Tab::Account);
    }

    #[test]
    fn orders_c_opens_confirm_for_selected() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('c')));
        assert!(matches!(&app.modal, Some(Modal::Confirm { .. })));
    }

    #[test]
    fn orders_o_opens_blank_order_entry() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('o')));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol.is_empty()));
    }

    // ── Modal keys ────────────────────────────────────────────────────────────

    #[test]
    fn modal_tab_advances_focused_field() {
        use crate::app::{OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new(String::new());
        state.focused_field = OrderField::Qty;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Tab));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.focused_field == OrderField::Price)
        );
    }

    #[test]
    fn modal_char_appends_to_symbol_field() {
        use crate::app::{OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new(String::new());
        state.focused_field = OrderField::Symbol;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Char('A')));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "A"));
    }

    #[test]
    fn modal_digit_appends_to_qty_field() {
        use crate::app::{OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new(String::new());
        state.focused_field = OrderField::Qty;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Char('5')));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.qty_input == "5"));
    }

    #[test]
    fn modal_non_digit_ignored_in_qty_field() {
        use crate::app::{OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new(String::new());
        state.focused_field = OrderField::Qty;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.qty_input.is_empty()));
    }

    #[test]
    fn modal_backspace_removes_last_char_from_symbol() {
        use crate::app::{OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AB".into());
        state.focused_field = OrderField::Symbol;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Backspace));
        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "A"));
    }

    // ── Search keys ───────────────────────────────────────────────────────────

    #[test]
    fn search_char_appends_to_query() {
        let mut app = watchlist_app();
        app.searching = true;
        update(&mut app, key(KeyCode::Char('A')));
        assert_eq!(app.search_query, "A");
    }

    #[test]
    fn search_esc_exits_search_mode() {
        let mut app = watchlist_app();
        app.searching = true;
        update(&mut app, key(KeyCode::Esc));
        assert!(!app.searching);
    }

    #[test]
    fn search_enter_exits_search_mode() {
        let mut app = watchlist_app();
        app.searching = true;
        update(&mut app, key(KeyCode::Enter));
        assert!(!app.searching);
    }

    // ── Phase 2: command sends ────────────────────────────────────────────────

    fn app_with_rx() -> (App, tokio::sync::mpsc::Receiver<Command>) {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let (command_tx, command_rx) = tokio::sync::mpsc::channel(16);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        (app, command_rx)
    }

    fn open_clock() -> crate::types::MarketClock {
        crate::types::MarketClock {
            is_open: true,
            timestamp: "2026-12-02T15:00:00Z".into(),
            next_open: "2026-12-03T14:30:00Z".into(),
            next_close: "2026-12-02T21:00:00Z".into(),
        }
    }

    #[test]
    fn order_entry_submit_sends_submit_order_command() {
        use crate::app::{OrderEntryState, OrderField};
        use crate::types::AccountInfo;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        app.clock = Some(open_clock());
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Submit;
        state.qty_input = "10".into();
        state.price_input = "185.00".into();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_none(), "modal should close after submit");
        assert_eq!(app.current_status_text(), "Submitting order…");
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::SubmitOrder { symbol, .. } if symbol == "AAPL"),
            "expected SubmitOrder for AAPL"
        );
    }

    #[test]
    fn order_entry_submit_market_order_omits_price() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        use crate::types::AccountInfo;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let mut state = OrderEntryState::new("TSLA".into());
        state.focused_field = OrderField::Submit;
        state.order_type = FullOrderType::Market;
        state.qty_input = "5".into();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::SubmitOrder { order_type, limit_price: None, .. }
                if order_type == "market"),
            "market order should have no price"
        );
    }

    #[test]
    fn confirm_cancel_order_sends_cancel_command() {
        use crate::app::ConfirmAction;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.active_tab = Tab::Orders;
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder(OrderId::from_name("order-xyz")),
            confirmed: false,
        });

        update(&mut app, key(KeyCode::Char('y')));

        assert!(app.modal.is_none());
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::CancelOrder(id) if id == OrderId::from_name("order-xyz")),
            "expected CancelOrder command"
        );
    }

    #[test]
    fn confirm_remove_watchlist_sends_remove_command() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "TLRY".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Char('y')));

        assert!(app.modal.is_none());
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::RemoveFromWatchlist { symbol, .. } if symbol == "TLRY"),
            "expected RemoveFromWatchlist command"
        );
    }

    #[test]
    fn confirm_remove_watchlist_enter_confirms() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "AAPL".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_none(), "Enter should close the modal");
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::RemoveFromWatchlist { symbol, .. } if symbol == "AAPL"),
            "expected RemoveFromWatchlist command on Enter"
        );
    }

    #[test]
    fn confirm_remove_watchlist_n_cancels() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "AAPL".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Char('n')));

        assert!(
            app.modal.is_none(),
            "'n' should close the modal without action"
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent on cancel"
        );
    }

    #[test]
    fn confirm_remove_watchlist_esc_cancels() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "AAPL".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Esc));

        assert!(
            app.modal.is_none(),
            "Esc should close the modal without action"
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent on Esc"
        );
    }

    #[test]
    fn watchlist_d_no_confirm_pref_sends_remove_directly() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));
        app.prefs.safety.confirm_watchlist_remove = false;

        update(&mut app, key(KeyCode::Char('d')));

        assert!(app.modal.is_none(), "no modal when pref is false");
        let cmd = cmd_rx.try_recv().expect("command should be sent directly");
        assert!(
            matches!(cmd, Command::RemoveFromWatchlist { symbol, .. } if symbol == "AAPL"),
            "expected RemoveFromWatchlist command"
        );
    }

    #[test]
    fn confirm_remove_watchlist_unhandled_key_keeps_modal_open() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "AAPL".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        // Press an unrecognized key — modal should stay open and no command sent
        update(&mut app, key(KeyCode::F(1)));

        assert!(
            matches!(&app.modal, Some(Modal::ConfirmRemoveWatchlist { symbol, .. }) if symbol == "AAPL"),
            "unrecognized key should keep ConfirmRemoveWatchlist modal open"
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent on unrecognized key"
        );
    }

    #[test]
    fn add_symbol_enter_sends_add_command() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::AddSymbol {
            input: "NVDA".into(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_none());
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::AddToWatchlist { symbol, .. } if symbol == "NVDA"),
            "expected AddToWatchlist command"
        );
    }

    #[test]
    fn add_symbol_empty_input_sends_no_command() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::AddSymbol {
            input: String::new(),
            watchlist_id: WatchlistId::from_name("wl-id"),
        });

        update(&mut app, key(KeyCode::Enter));

        assert!(cmd_rx.try_recv().is_err(), "no command for empty input");
    }

    // ── GlobalSearch modal ────────────────────────────────────────────────────

    #[test]
    fn ctrl_f_opens_global_search_modal() {
        let mut app = make_test_app();
        update(&mut app, ctrl(KeyCode::Char('f')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query.is_empty()),
            "Ctrl-F should open GlobalSearch with empty query"
        );
    }

    #[test]
    fn slash_opens_global_search_on_account_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Account;
        update(&mut app, key(KeyCode::Char('/')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { .. })),
            "'/' on Account tab should open GlobalSearch"
        );
    }

    #[test]
    fn slash_opens_global_search_on_positions_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char('/')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { .. })),
            "'/' on Positions tab should open GlobalSearch"
        );
    }

    #[test]
    fn slash_opens_global_search_on_orders_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Orders;
        update(&mut app, key(KeyCode::Char('/')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { .. })),
            "'/' on Orders tab should open GlobalSearch"
        );
    }

    #[test]
    fn slash_does_not_open_global_search_on_watchlist_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        update(&mut app, key(KeyCode::Char('/')));
        assert!(
            !matches!(&app.modal, Some(Modal::GlobalSearch { .. })),
            "'/' on Watchlist tab must NOT open GlobalSearch (it activates watchlist search)"
        );
    }

    #[test]
    fn global_search_char_key_appends_uppercase() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: String::new(),
        });
        update(&mut app, key(KeyCode::Char('a')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query == "A"),
            "char should be uppercased and appended"
        );
    }

    #[test]
    fn global_search_backspace_removes_last_char() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch { query: "AA".into() });
        update(&mut app, key(KeyCode::Backspace));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query == "A"),
            "Backspace should remove last character"
        );
    }

    #[test]
    fn global_search_esc_dismisses_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: "GOO".into(),
        });
        update(&mut app, key(KeyCode::Esc));
        assert!(app.modal.is_none(), "Esc should close GlobalSearch");
    }

    #[test]
    fn global_search_enter_with_query_opens_symbol_detail() {
        let (mut app, _rx) = app_with_rx();
        app.modal = Some(Modal::GlobalSearch {
            query: "GOOG".into(),
        });
        update(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "GOOG"),
            "Enter should transition GlobalSearch → SymbolDetail"
        );
    }

    #[test]
    fn global_search_enter_dispatches_fetch_intraday_bars() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::GlobalSearch {
            query: "TSLA".into(),
        });
        update(&mut app, key(KeyCode::Enter));
        let cmd = cmd_rx
            .try_recv()
            .expect("FetchIntradayBars command should be dispatched");
        assert!(
            matches!(cmd, Command::FetchIntradayBars(s) if s == "TSLA"),
            "expected FetchIntradayBars for TSLA"
        );
    }

    #[test]
    fn global_search_enter_with_empty_query_closes_modal() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::GlobalSearch {
            query: String::new(),
        });
        update(&mut app, key(KeyCode::Enter));
        assert!(
            app.modal.is_none(),
            "Enter on empty query should close modal"
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be sent for empty query"
        );
    }

    #[test]
    fn global_search_backspace_on_empty_query_is_noop() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: String::new(),
        });
        update(&mut app, key(KeyCode::Backspace));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query.is_empty()),
            "Backspace on empty query should keep modal open with empty query"
        );
    }

    #[test]
    fn global_search_unhandled_key_keeps_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch { query: "MS".into() });
        // Arrow keys are unhandled; modal should remain open with unchanged query.
        update(&mut app, key(KeyCode::Up));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query == "MS"),
            "unhandled key should keep GlobalSearch open with unchanged query"
        );
    }

    #[test]
    fn ctrl_f_opens_search_even_when_on_watchlist_tab() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        update(&mut app, ctrl(KeyCode::Char('f')));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { .. })),
            "Ctrl-F should open GlobalSearch regardless of active tab"
        );
    }

    #[test]
    fn watchlist_updated_pushes_symbols_to_symbol_tx() {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        use tokio::sync::watch;
        let (command_tx, _) = tokio::sync::mpsc::channel(1);
        let (symbol_tx, symbol_rx) = watch::channel(vec![]);
        let mut app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );

        let wl = make_watchlist(&["AAPL", "TSLA", "NVDA"]);
        update(&mut app, Event::WatchlistUpdated(wl));

        assert!(
            symbol_rx.has_changed().unwrap_or(false),
            "symbol_tx should have been updated"
        );
        let symbols = symbol_rx.borrow().clone();
        assert_eq!(symbols, vec!["AAPL", "TSLA", "NVDA"]);
    }

    // ── send_command error path: channel full / closed (regression for #7) ────

    fn app_with_capacity(cap: usize) -> (App, tokio::sync::mpsc::Receiver<Command>) {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let (command_tx, command_rx) = tokio::sync::mpsc::channel(cap);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        (app, command_rx)
    }

    #[test]
    fn channel_full_sets_busy_status_msg() {
        // Channel capacity 1, pre-fill it so the next try_send hits Full.
        let (mut app, _rx) = app_with_capacity(1);
        // Fill the channel
        let _ = app
            .command_tx
            .try_send(Command::CancelOrder(OrderId::from_name("dummy")));

        // Now trigger another command via update() — should hit TrySendError::Full
        use crate::app::{OrderEntryState, OrderField};
        use crate::types::AccountInfo;
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Submit;
        state.qty_input = "1".into();
        state.price_input = "100.00".into();
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Enter));

        assert_eq!(
            app.current_status_text(),
            "System busy — please retry",
            "full channel should show busy message"
        );
    }

    #[test]
    fn mouse_click_tab_bar_switches_tab() {
        let (mut app, _rx) = app_with_capacity(4);
        // Tab bar at row 2, full width 80.
        // Actual ratatui Tabs layout (` label ` + `|` divider):
        //   Tab 0 "1:Account"   (len 9): cols  0..10  (width 11)
        //   divider `|`:               col  11
        //   Tab 1 "2:Watchlist" (len 11): cols 12..24 (width 13)
        //   divider `|`:               col  25
        //   Tab 2 "3:Positions" (len 11): cols 26..38 (width 13)
        //   divider `|`:               col  39
        //   Tab 3 "4:Orders"    (len  8): cols 40..49 (width 10)
        app.hit_areas.tab_bar = rect(0, 2, 80, 1);
        assert_eq!(app.active_tab, Tab::Account);

        // Click inside "2:Watchlist" (col 18 is within 12..24)
        update(&mut app, mouse_click(18, 2));
        assert_eq!(app.active_tab, Tab::Watchlist);

        // Click inside "3:Positions" (col 32 is within 26..38)
        update(&mut app, mouse_click(32, 2));
        assert_eq!(app.active_tab, Tab::Positions);

        // Click inside "4:Orders" (col 45 is within 40..49)
        update(&mut app, mouse_click(45, 2));
        assert_eq!(app.active_tab, Tab::Orders);

        // Click back on "1:Account" (col 5 is within 0..10)
        update(&mut app, mouse_click(5, 2));
        assert_eq!(app.active_tab, Tab::Account);
    }

    #[test]
    fn mouse_non_left_click_ignored() {
        let (mut app, _rx) = app_with_capacity(4);
        app.hit_areas.tab_bar = rect(0, 2, 80, 1);
        app.active_tab = Tab::Watchlist;
        // MouseMove event — must not switch tab
        update(&mut app, mouse_move(25, 2));
        assert_eq!(app.active_tab, Tab::Watchlist);
    }

    #[test]
    fn mouse_click_orders_subtab() {
        let (mut app, _rx) = app_with_capacity(4);
        app.active_tab = Tab::Orders;
        // Simulate per-subtab rects as rendered from actual label widths (0 orders each):
        //   "1:Open (0)"      → len=10 → width=12, x=0
        //   "2:Filled (0)"    → len=12 → width=14, x=13 (12 + 1 divider)
        //   "3:Cancelled (0)" → len=15 → width=17, x=28 (13 + 14 + 1 divider)
        app.hit_areas.orders_subtab_rects = vec![
            rect(0, 5, 12, 1),  // Open
            rect(13, 5, 14, 1), // Filled
            rect(28, 5, 17, 1), // Cancelled
        ];
        assert_eq!(app.orders_subtab, OrdersSubTab::Open);

        // Click within Filled subtab rect
        update(&mut app, mouse_click(13, 5));
        assert_eq!(app.orders_subtab, OrdersSubTab::Filled);

        // Click within Cancelled subtab rect
        update(&mut app, mouse_click(28, 5));
        assert_eq!(app.orders_subtab, OrdersSubTab::Cancelled);

        // Click back within Open subtab rect
        update(&mut app, mouse_click(0, 5));
        assert_eq!(app.orders_subtab, OrdersSubTab::Open);
    }

    #[test]
    fn mouse_click_list_row_selects_item() {
        use crate::types::{Asset, Watchlist};

        let (mut app, _rx) = app_with_capacity(4);
        let make_asset = |sym: &str| Asset {
            id: AssetId::from_name(sym),
            symbol: sym.to_string(),
            name: sym.to_string(),
            exchange: "NASDAQ".to_string(),
            asset_class: "us_equity".to_string(),
            tradable: true,
            shortable: false,
            fractionable: false,
            easy_to_borrow: false,
        };
        app.watchlist = Some(Watchlist {
            id: WatchlistId::from_name("wl1"),
            name: "Test".to_string(),
            assets: vec![make_asset("AAPL"), make_asset("GOOG")],
        });
        app.watchlist_state.select(Some(0));
        app.active_tab = Tab::Watchlist;

        // List data starts at row 10 (border + header already accounted for)
        app.hit_areas.list_data_start_y = 10;

        // Click on row 11 → data_row 1 → idx 1 → selects second asset
        update(&mut app, mouse_click(5, 11));
        assert_eq!(app.watchlist_state.selected(), Some(1));
    }

    #[test]
    fn channel_closed_sets_stopped_status_msg() {
        // Drop the receiver to close the channel.
        let (mut app, rx) = app_with_capacity(8);
        drop(rx);

        use crate::app::{OrderEntryState, OrderField};
        use crate::types::AccountInfo;
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Submit;
        state.qty_input = "1".into();
        state.price_input = "100.00".into();
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Enter));

        assert_eq!(
            app.current_status_text(),
            "Command handler stopped — restart app",
            "closed channel should show stopped message"
        );
    }

    // ── Validation gate tests ─────────────────────────────────────────────────

    fn order_entry_submit_state(symbol: &str) -> crate::app::OrderEntryState {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let mut s = OrderEntryState::new(symbol.into());
        s.focused_field = OrderField::Submit;
        s.order_type = FullOrderType::Limit;
        s.qty_input = "10".into();
        s.price_input = "100.00".into();
        s
    }

    #[test]
    fn validation_empty_symbol_keeps_modal_open() {
        let (mut app, _rx) = app_with_capacity(4);
        let mut state = order_entry_submit_state("");
        state.symbol.clear();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(
            app.modal.is_some(),
            "modal must stay open on validation failure"
        );
        assert!(
            !app.current_status_text().is_empty(),
            "status_msg must contain error text"
        );
    }

    #[test]
    fn validation_zero_qty_keeps_modal_open() {
        let (mut app, _rx) = app_with_capacity(4);
        let mut state = order_entry_submit_state("AAPL");
        state.qty_input = "0".into();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_some());
        assert!(!app.current_status_text().is_empty());
    }

    #[test]
    fn validation_non_numeric_price_on_limit_keeps_modal_open() {
        let (mut app, _rx) = app_with_capacity(4);
        let mut state = order_entry_submit_state("AAPL");
        state.price_input = "bad".into();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_some());
        assert!(!app.current_status_text().is_empty());
    }

    #[test]
    fn validation_exceeds_buying_power_keeps_modal_open() {
        use crate::types::AccountInfo;
        let (mut app, _rx) = app_with_capacity(4);
        app.account = Some(AccountInfo {
            buying_power: dec!(500), // 10 × 100 = 1000 > 500
            ..Default::default()
        });
        let state = order_entry_submit_state("AAPL");
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_some());
        assert!(!app.current_status_text().is_empty());
    }

    #[test]
    fn validation_pass_sends_command_and_closes_modal() {
        use crate::types::AccountInfo;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let state = order_entry_submit_state("AAPL");
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_none(), "modal should close on valid submit");
        cmd_rx.try_recv().expect("command should be sent");
    }

    // ── IntradayBarsReceived ──────────────────────────────────────────────────

    #[test]
    fn intraday_bars_received_stores_bars() {
        let (mut app, _rx) = app_with_rx();
        update(
            &mut app,
            Event::IntradayBarsReceived {
                symbol: "AAPL".into(),
                bars: vec![14200, 14215, 14198],
            },
        );
        assert_eq!(
            app.intraday_bars.get("AAPL"),
            Some(&vec![14200u64, 14215, 14198])
        );
    }

    #[test]
    fn intraday_bars_received_overwrites_existing_bars() {
        let (mut app, _rx) = app_with_rx();
        app.intraday_bars.insert("AAPL".into(), vec![100, 200]);
        update(
            &mut app,
            Event::IntradayBarsReceived {
                symbol: "AAPL".into(),
                bars: vec![300, 400, 500],
            },
        );
        assert_eq!(app.intraday_bars.get("AAPL"), Some(&vec![300u64, 400, 500]));
    }

    // ── SymbolDetail modal key handling ───────────────────────────────────────

    #[test]
    fn symbol_detail_o_opens_order_entry() {
        let (mut app, _rx) = app_with_rx();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Char('o')));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "AAPL" && s.side == crate::app::OrderSide::Buy),
            "o key should open buy order entry for symbol"
        );
    }

    #[test]
    fn symbol_detail_s_opens_sell_order_entry() {
        let (mut app, _rx) = app_with_rx();
        app.modal = Some(Modal::SymbolDetail("NVDA".into()));
        update(&mut app, key(KeyCode::Char('s')));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "NVDA" && s.side == crate::app::OrderSide::Sell),
            "s key should open sell order entry for symbol"
        );
    }

    #[test]
    fn symbol_detail_w_sends_add_watchlist_command() {
        use crate::types::Watchlist;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.watchlist = Some(Watchlist {
            id: WatchlistId::from_name("wl-1"),
            name: "Primary".into(),
            assets: vec![],
        });
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Char('w')));
        // Modal stays open
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"),
            "w key should keep symbol detail modal open"
        );
        // Command dispatched
        let cmd = cmd_rx.try_recv().expect("AddToWatchlist command expected");
        assert!(
            matches!(cmd, Command::AddToWatchlist { watchlist_id, symbol }
                if watchlist_id == WatchlistId::from_name("wl-1") && symbol == "AAPL")
        );
    }

    #[test]
    fn symbol_detail_w_sends_remove_watchlist_command_when_in_watchlist() {
        use crate::types::{Asset, Watchlist};
        let (mut app, mut cmd_rx) = app_with_rx();
        let asset = Asset {
            id: AssetId::from_name("asset-1"),
            symbol: "AAPL".into(),
            name: "Apple Inc.".into(),
            exchange: "NASDAQ".into(),
            asset_class: "us_equity".into(),
            tradable: true,
            shortable: true,
            fractionable: true,
            easy_to_borrow: true,
        };
        app.watchlist = Some(Watchlist {
            id: WatchlistId::from_name("wl-1"),
            name: "Primary".into(),
            assets: vec![asset],
        });
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Char('w')));
        let cmd = cmd_rx
            .try_recv()
            .expect("RemoveFromWatchlist command expected");
        assert!(
            matches!(cmd, Command::RemoveFromWatchlist { watchlist_id, symbol }
                if watchlist_id == WatchlistId::from_name("wl-1") && symbol == "AAPL")
        );
    }

    #[test]
    fn symbol_detail_other_key_keeps_modal_open() {
        let (mut app, _rx) = app_with_rx();
        app.modal = Some(Modal::SymbolDetail("TSLA".into()));
        update(&mut app, key(KeyCode::Char('j')));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "TSLA"),
            "unknown key should keep symbol detail modal open"
        );
    }

    #[test]
    fn symbol_detail_esc_closes_modal() {
        let (mut app, _rx) = app_with_rx();
        app.modal = Some(Modal::SymbolDetail("TSLA".into()));
        update(&mut app, key(KeyCode::Esc));
        assert!(app.modal.is_none(), "Esc should close the modal");
    }

    #[test]
    fn symbol_detail_w_with_no_watchlist_keeps_modal_open() {
        // When there is no watchlist, pressing 'w' should keep the modal open
        // without dispatching any command (covers the wl_info == None branch).
        let (mut app, mut cmd_rx) = app_with_rx();
        app.watchlist = None;
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Char('w')));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"),
            "modal should remain open when no watchlist is set"
        );
        assert!(
            cmd_rx.try_recv().is_err(),
            "no command should be dispatched without a watchlist"
        );
    }

    // ── Positions panel key handling ─────────────────────────────────────────

    fn positions_app() -> (App, tokio::sync::mpsc::Receiver<Command>) {
        let (mut app, rx) = app_with_rx();
        app.active_tab = Tab::Positions;
        app.positions = vec![crate::types::Position {
            symbol: "AAPL".into(),
            qty: dec!(10),
            avg_entry_price: dec!(150.00),
            current_price: dec!(155.00),
            market_value: dec!(1550.00),
            unrealized_pl: dec!(50.00),
            unrealized_plpc: dec!(0.033),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }];
        app.positions_state.select(Some(0));
        (app, rx)
    }

    #[test]
    fn positions_enter_opens_position_detail_and_dispatches_fetch() {
        let (mut app, mut cmd_rx) = positions_app();
        update(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(&app.modal, Some(Modal::PositionDetail { symbol }) if symbol == "AAPL"),
            "Enter on a position should open PositionDetail for that symbol"
        );
        let cmd = cmd_rx
            .try_recv()
            .expect("FetchIntradayBars should be dispatched");
        assert!(
            matches!(cmd, Command::FetchIntradayBars(s) if s == "AAPL"),
            "expected FetchIntradayBars for AAPL"
        );
    }

    #[test]
    fn positions_enter_with_no_selection_does_nothing() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::Positions;
        app.positions_state.select(None);
        update(&mut app, key(KeyCode::Enter));
        assert!(
            app.modal.is_none(),
            "Enter with no selection should not open a modal"
        );
    }

    #[test]
    fn positions_o_opens_sell_order_entry() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('o')));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "AAPL" && s.side == crate::app::OrderSide::Sell),
            "o key in positions should open SELL order entry for selected symbol"
        );
    }

    #[test]
    fn positions_s_cycles_sort_column() {
        let (mut app, _rx) = positions_app();
        assert_eq!(app.positions_sort.col, crate::app::PositionSortCol::None);
        update(&mut app, key(KeyCode::Char('s')));
        assert_eq!(
            app.positions_sort.col,
            crate::app::PositionSortCol::Symbol,
            "s key in positions should cycle sort column to Symbol"
        );
    }

    #[test]
    fn order_side_cycle_next_wraps() {
        use crate::app::OrderSide;
        assert_eq!(OrderSide::Buy.cycle_next(), OrderSide::Sell);
        assert_eq!(OrderSide::Sell.cycle_next(), OrderSide::SellShort);
        assert_eq!(OrderSide::SellShort.cycle_next(), OrderSide::Buy);
    }

    #[test]
    fn order_side_cycle_prev_wraps() {
        use crate::app::OrderSide;
        assert_eq!(OrderSide::Buy.cycle_prev(), OrderSide::SellShort);
        assert_eq!(OrderSide::Sell.cycle_prev(), OrderSide::Buy);
        assert_eq!(OrderSide::SellShort.cycle_prev(), OrderSide::Sell);
    }

    #[test]
    fn order_side_as_str() {
        use crate::app::OrderSide;
        assert_eq!(OrderSide::Buy.as_str(), "buy");
        assert_eq!(OrderSide::Sell.as_str(), "sell");
        assert_eq!(OrderSide::SellShort.as_str(), "sell_short");
    }

    #[test]
    fn modal_side_right_arrow_cycles_forward() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Side;
        state.side = OrderSide::Buy;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Right));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.side == OrderSide::Sell),
            "right arrow should cycle Buy → Sell"
        );
    }

    #[test]
    fn modal_side_left_arrow_cycles_backward() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Side;
        state.side = OrderSide::Sell;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Left));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.side == OrderSide::Buy),
            "left arrow should cycle Sell → Buy"
        );
    }

    #[test]
    fn modal_side_down_arrow_cycles_forward() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Side;
        state.side = OrderSide::Buy;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Down));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.side == OrderSide::Sell),
            "down arrow should cycle Buy → Sell"
        );
    }

    #[test]
    fn modal_side_up_arrow_cycles_backward() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Side;
        state.side = OrderSide::Sell;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Up));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.side == OrderSide::Buy),
            "up arrow should cycle Sell → Buy"
        );
    }

    #[test]
    fn modal_order_type_down_arrow_toggles() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::OrderType;
        state.order_type = FullOrderType::Limit;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Down));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.order_type == FullOrderType::Stop),
            "down arrow on OrderType should cycle Limit → Stop"
        );
    }

    #[test]
    fn modal_order_type_up_arrow_toggles() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::OrderType;
        state.order_type = FullOrderType::Limit;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Up));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.order_type == FullOrderType::Market),
            "up arrow on OrderType should cycle Limit → Market"
        );
    }

    #[test]
    fn modal_tif_down_arrow_toggles() {
        use crate::app::{OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::TimeInForce;
        state.gtc_order = false;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Down));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.gtc_order),
            "down arrow on TIF should toggle to GTC"
        );
    }

    #[test]
    fn modal_tif_up_arrow_toggles() {
        use crate::app::{OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::TimeInForce;
        state.gtc_order = true;
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Up));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if !s.gtc_order),
            "up arrow on TIF should toggle to DAY"
        );
    }

    #[test]
    fn modal_up_down_on_text_field_is_noop() {
        use crate::app::{OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = OrderField::Qty;
        state.qty_input = "10".into();
        app.modal = Some(Modal::OrderEntry(state));
        update(&mut app, key(KeyCode::Down));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.qty_input == "10"),
            "down arrow on text field should not modify input"
        );
        update(&mut app, key(KeyCode::Up));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.qty_input == "10"),
            "up arrow on text field should not modify input"
        );
    }

    #[test]
    fn order_entry_submit_sell_short_sends_correct_side() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        use crate::types::AccountInfo;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.side = OrderSide::SellShort;
        state.focused_field = OrderField::Submit;
        state.qty_input = "5".into();
        state.price_input = "180.00".into();
        app.modal = Some(Modal::OrderEntry(state));

        update(&mut app, key(KeyCode::Enter));

        assert!(app.modal.is_none(), "modal should close after submit");
        let cmd = cmd_rx.try_recv().expect("command should be sent");
        assert!(
            matches!(cmd, Command::SubmitOrder { side, .. } if side == "sell_short"),
            "expected sell_short side in SubmitOrder"
        );
    }

    // ── Orders navigation (j/k/g/G) ──────────────────────────────────────────

    #[test]
    fn orders_j_moves_down() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.orders_state.selected(), Some(1));
    }

    #[test]
    fn orders_j_clamps_at_end() {
        let mut app = orders_app();
        app.orders_state.select(Some(1)); // last item
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.orders_state.selected(), Some(1));
    }

    #[test]
    fn orders_k_moves_up() {
        let mut app = orders_app();
        app.orders_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.orders_state.selected(), Some(0));
    }

    #[test]
    fn orders_k_clamps_at_zero() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.orders_state.selected(), Some(0));
    }

    #[test]
    fn orders_gg_jumps_to_top() {
        let mut app = orders_app();
        app.orders_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(
            app.orders_state.selected(),
            Some(1),
            "single g must not jump"
        );
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(app.orders_state.selected(), Some(0));
        assert!(app.pending_g_at.is_none());
    }

    #[test]
    fn orders_g_single_sets_pending_no_jump() {
        let mut app = orders_app();
        app.orders_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(app.orders_state.selected(), Some(1));
        assert!(app.pending_g_at.is_some());
    }

    #[test]
    fn orders_g_then_other_key_clears_pending() {
        let mut app = orders_app();
        app.orders_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('g')));
        update(&mut app, key(KeyCode::Char('k')));
        assert!(app.pending_g_at.is_none());
    }

    #[test]
    #[allow(non_snake_case)]
    fn orders_G_jumps_to_bottom() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Char('G')));
        assert_eq!(app.orders_state.selected(), Some(1));
    }

    #[test]
    fn orders_down_arrow_moves_down() {
        let mut app = orders_app();
        update(&mut app, key(KeyCode::Down));
        assert_eq!(app.orders_state.selected(), Some(1));
    }

    #[test]
    fn orders_up_arrow_moves_up() {
        let mut app = orders_app();
        app.orders_state.select(Some(1));
        update(&mut app, key(KeyCode::Up));
        assert_eq!(app.orders_state.selected(), Some(0));
    }

    #[test]
    fn orders_c_with_no_selection_does_nothing() {
        let mut app = orders_app();
        app.orders_state.select(None);
        update(&mut app, key(KeyCode::Char('c')));
        assert!(
            app.modal.is_none(),
            "c with no selection should not open confirm"
        );
    }

    // ── Positions navigation (j/k/g/G) ───────────────────────────────────────

    #[test]
    fn positions_j_moves_down() {
        let (mut app, _rx) = positions_app();
        // Add a second position so j can move
        app.positions.push(crate::types::Position {
            symbol: "TSLA".into(),
            qty: dec!(5),
            avg_entry_price: dec!(200.00),
            current_price: dec!(210.00),
            market_value: dec!(1050.00),
            unrealized_pl: dec!(50.00),
            unrealized_plpc: dec!(0.05),
            side: "long".into(),
            asset_class: "us_equity".into(),
        });
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.positions_state.selected(), Some(1));
    }

    #[test]
    fn positions_j_clamps_at_end() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.positions_state.selected(), Some(0)); // only 1 item, stays at 0
    }

    #[test]
    fn positions_k_clamps_at_zero() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.positions_state.selected(), Some(0));
    }

    #[test]
    fn positions_gg_jumps_to_top() {
        let (mut app, _rx) = positions_app();
        // Add a second position so we can meaningfully test jump-to-top
        app.positions.push(crate::types::Position {
            symbol: "TSLA".into(),
            qty: dec!(5),
            avg_entry_price: dec!(200.00),
            current_price: dec!(210.00),
            market_value: dec!(1050.00),
            unrealized_pl: dec!(50.00),
            unrealized_plpc: dec!(0.05),
            side: "long".into(),
            asset_class: "us_equity".into(),
        });
        app.positions_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(
            app.positions_state.selected(),
            Some(1),
            "single g must not jump"
        );
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(app.positions_state.selected(), Some(0));
        assert!(app.pending_g_at.is_none());
    }

    #[test]
    fn positions_g_single_sets_pending_no_jump() {
        let (mut app, _rx) = positions_app();
        app.positions.push(crate::types::Position {
            symbol: "TSLA".into(),
            qty: dec!(5),
            avg_entry_price: dec!(200.00),
            current_price: dec!(210.00),
            market_value: dec!(1050.00),
            unrealized_pl: dec!(50.00),
            unrealized_plpc: dec!(0.05),
            side: "long".into(),
            asset_class: "us_equity".into(),
        });
        app.positions_state.select(Some(1));
        update(&mut app, key(KeyCode::Char('g')));
        assert_eq!(app.positions_state.selected(), Some(1));
        assert!(app.pending_g_at.is_some());
    }

    #[test]
    fn positions_g_then_other_key_clears_pending() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('g')));
        update(&mut app, key(KeyCode::Char('j')));
        assert!(app.pending_g_at.is_none());
    }

    #[test]
    #[allow(non_snake_case)]
    fn positions_G_jumps_to_bottom() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('G')));
        assert_eq!(app.positions_state.selected(), Some(0)); // 1 item, bottom = 0
    }

    #[test]
    fn positions_down_arrow_moves_down() {
        let (mut app, _rx) = positions_app();
        // one item; down clamps at 0
        update(&mut app, key(KeyCode::Down));
        assert_eq!(app.positions_state.selected(), Some(0));
    }

    #[test]
    fn positions_up_arrow_clamps_at_zero() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Up));
        assert_eq!(app.positions_state.selected(), Some(0));
    }

    #[test]
    fn positions_j_with_no_positions_is_noop() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.positions_state.selected(), None);
    }

    // ── Watchlist edge cases ──────────────────────────────────────────────────

    #[test]
    fn watchlist_d_with_no_selection_does_nothing() {
        let mut app = watchlist_app();
        app.watchlist_state.select(None);
        update(&mut app, key(KeyCode::Char('d')));
        assert!(
            app.modal.is_none(),
            "d with no selection should not open confirm"
        );
    }

    #[test]
    fn watchlist_enter_with_no_selection_does_nothing() {
        let mut app = watchlist_app();
        app.watchlist_state.select(None);
        update(&mut app, key(KeyCode::Enter));
        assert!(
            app.modal.is_none(),
            "enter with no selection should not open modal"
        );
    }

    #[test]
    fn watchlist_a_without_watchlist_does_nothing() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = None;
        update(&mut app, key(KeyCode::Char('a')));
        assert!(
            app.modal.is_none(),
            "a with no watchlist should not open AddSymbol"
        );
    }

    #[test]
    fn watchlist_d_without_watchlist_does_nothing() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = None;
        update(&mut app, key(KeyCode::Char('d')));
        assert!(app.modal.is_none());
    }

    // ── Mouse modal handler ───────────────────────────────────────────────────

    #[test]
    fn mouse_click_modal_submit_button_submits_order() {
        use crate::app::OrderEntryState;
        use crate::types::AccountInfo;
        let (mut app, mut cmd_rx) = app_with_rx();
        app.account = Some(AccountInfo {
            buying_power: dec!(100000),
            ..Default::default()
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.qty_input = "10".into();
        state.price_input = "150.00".into();
        app.modal = Some(Modal::OrderEntry(state));
        // Place submit button at (10, 20) with size 10x1
        app.hit_areas.modal_submit = Some(rect(10, 20, 10, 1));

        update(&mut app, mouse_click(12, 20));

        assert!(
            app.modal.is_none(),
            "modal should close after clicking submit"
        );
        let cmd = cmd_rx
            .try_recv()
            .expect("SubmitOrder command should be dispatched");
        assert!(matches!(cmd, Command::SubmitOrder { .. }));
    }

    #[test]
    fn mouse_click_modal_field_side_left_third_selects_buy() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // Side field at x=10, width=30; left third = x < 10+10=20
        app.hit_areas.modal_fields = vec![(OrderField::Side, rect(10, 5, 30, 1))];

        update(&mut app, mouse_click(10, 5)); // left third

        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s))
                if s.side == OrderSide::Buy && s.focused_field == OrderField::Side));
    }

    #[test]
    fn mouse_click_modal_field_side_middle_third_selects_sell() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // Side field at x=10, width=30; middle third = x in [20, 30)
        app.hit_areas.modal_fields = vec![(OrderField::Side, rect(10, 5, 30, 1))];

        update(&mut app, mouse_click(22, 5)); // middle third

        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s))
                if s.side == OrderSide::Sell && s.focused_field == OrderField::Side));
    }

    #[test]
    fn mouse_click_modal_field_side_right_third_selects_sell_short() {
        use crate::app::{OrderEntryState, OrderField, OrderSide};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // Side field at x=10, width=30; right third starts at x >= 10+20=30
        app.hit_areas.modal_fields = vec![(OrderField::Side, rect(10, 5, 30, 1))];

        update(&mut app, mouse_click(32, 5)); // right third

        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s))
                if s.side == OrderSide::SellShort && s.focused_field == OrderField::Side));
    }

    #[test]
    fn mouse_click_modal_field_order_type_left_half_selects_limit() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // OrderType at x=10, width=20; offset=2 → section = 2*5/20 = 0 → Market
        app.hit_areas.modal_fields = vec![(OrderField::OrderType, rect(10, 6, 20, 1))];

        update(&mut app, mouse_click(12, 6)); // near left edge → Market

        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s))
                if s.order_type == FullOrderType::Market && s.focused_field == OrderField::OrderType));
    }

    #[test]
    fn mouse_click_modal_field_order_type_right_half_selects_market() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // OrderType at x=10, width=20; section index 4 (rightmost 4/5) → TrailingStop
        app.hit_areas.modal_fields = vec![(OrderField::OrderType, rect(10, 6, 20, 1))];

        update(&mut app, mouse_click(28, 6)); // near right edge

        assert!(matches!(&app.modal, Some(Modal::OrderEntry(s))
                if s.order_type == FullOrderType::TrailingStop && s.focused_field == OrderField::OrderType));
    }

    #[test]
    fn mouse_click_modal_field_other_focuses_field() {
        use crate::app::{OrderEntryState, OrderField};
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        app.hit_areas.modal_fields = vec![(OrderField::Qty, rect(10, 7, 20, 1))];

        update(&mut app, mouse_click(15, 7));

        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.focused_field == OrderField::Qty)
        );
    }

    #[test]
    fn mouse_click_confirm_yes_button_accepts() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));
        // Open a ConfirmRemoveWatchlist modal first
        update(&mut app, key(KeyCode::Char('d')));
        assert!(matches!(
            &app.modal,
            Some(Modal::ConfirmRemoveWatchlist { .. })
        ));
        // Place confirm buttons at x=10, width=20; left half = Yes
        app.hit_areas.modal_confirm_buttons = Some(rect(10, 10, 20, 1));

        update(&mut app, mouse_click(12, 10)); // left half → Yes

        // Confirm 'y' should close modal and dispatch remove command
        assert!(app.modal.is_none(), "yes click should close confirm modal");
    }

    #[test]
    fn mouse_click_confirm_no_button_cancels() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));
        // Open a ConfirmRemoveWatchlist modal first
        update(&mut app, key(KeyCode::Char('d')));
        assert!(matches!(
            &app.modal,
            Some(Modal::ConfirmRemoveWatchlist { .. })
        ));
        // Place confirm buttons at x=10, width=20; right half = No
        app.hit_areas.modal_confirm_buttons = Some(rect(10, 10, 20, 1));

        update(&mut app, mouse_click(22, 10)); // right half → No

        assert!(app.modal.is_none(), "no click should close confirm modal");
    }

    #[test]
    fn mouse_click_outside_modal_does_not_close_it() {
        use crate::app::OrderEntryState;
        let (mut app, _rx) = app_with_rx();
        let state = OrderEntryState::new("AAPL".into());
        app.modal = Some(Modal::OrderEntry(state));
        // No hit_areas set; click at (0, 0) hits nothing
        update(&mut app, mouse_click(0, 0));
        assert!(
            app.modal.is_some(),
            "click outside modal regions should leave modal open"
        );
    }

    // ── List row clicks for Positions and Orders tabs ─────────────────────────

    #[test]
    fn mouse_click_list_row_selects_positions_item() {
        let (mut app, _rx) = positions_app();
        app.positions.push(crate::types::Position {
            symbol: "TSLA".into(),
            qty: dec!(5),
            avg_entry_price: dec!(200.00),
            current_price: dec!(210.00),
            market_value: dec!(1050.00),
            unrealized_pl: dec!(50.00),
            unrealized_plpc: dec!(0.05),
            side: "long".into(),
            asset_class: "us_equity".into(),
        });
        app.active_tab = Tab::Positions;
        app.hit_areas.list_data_start_y = 10;

        update(&mut app, mouse_click(5, 11)); // row 11 → data_row 1 → idx 1
        assert_eq!(app.positions_state.selected(), Some(1));
    }

    #[test]
    fn mouse_click_list_row_selects_orders_item() {
        let mut app = orders_app();
        app.hit_areas.list_data_start_y = 10;

        update(&mut app, mouse_click(5, 11)); // row 11 → data_row 1 → idx 1
        assert_eq!(app.orders_state.selected(), Some(1));
    }

    #[test]
    fn mouse_click_list_row_account_tab_is_noop() {
        let mut app = make_test_app();
        app.active_tab = Tab::Account;
        app.hit_areas.list_data_start_y = 10;
        // Should not panic and nothing should change
        update(&mut app, mouse_click(5, 11));
        // no assertion needed; just verifying no panic
    }

    #[test]
    fn mouse_click_list_row_out_of_bounds_does_not_panic() {
        let mut app = watchlist_app();
        app.hit_areas.list_data_start_y = 10;
        // Click on row 99 — no data item there
        update(&mut app, mouse_click(5, 99));
        // Selection should remain at 0 (not moved to invalid index)
        assert_eq!(app.watchlist_state.selected(), Some(0));
    }

    // ── Search handler edge cases ─────────────────────────────────────────────

    #[test]
    fn search_backspace_pops_char() {
        let mut app = make_test_app();
        app.searching = true;
        app.search_query = "AB".into();
        update(&mut app, key(KeyCode::Backspace));
        assert_eq!(app.search_query, "A");
    }

    #[test]
    fn search_backspace_on_empty_is_noop() {
        let mut app = make_test_app();
        app.searching = true;
        app.search_query = String::new();
        update(&mut app, key(KeyCode::Backspace));
        assert!(app.search_query.is_empty());
    }

    #[test]
    fn search_char_resets_watchlist_selection() {
        let mut app = watchlist_app();
        app.searching = true;
        app.watchlist_state.select(Some(2));
        update(&mut app, key(KeyCode::Char('A')));
        assert_eq!(app.watchlist_state.selected(), Some(0));
    }

    // ── Theme cycling (T key) ─────────────────────────────────────────────────

    #[test]
    fn t_key_cycles_theme_default_to_dark() {
        use crate::ui::theme::Theme;
        let mut app = make_test_app();
        assert_eq!(app.current_theme, Theme::Default);
        update(&mut app, key(KeyCode::Char('T')));
        assert_eq!(app.current_theme, Theme::Dark);
    }

    #[test]
    fn t_key_cycles_dark_to_high_contrast() {
        use crate::ui::theme::Theme;
        let mut app = make_test_app();
        app.current_theme = Theme::Dark;
        update(&mut app, key(KeyCode::Char('T')));
        assert_eq!(app.current_theme, Theme::HighContrast);
    }

    #[test]
    fn t_key_wraps_high_contrast_to_default() {
        use crate::ui::theme::Theme;
        let mut app = make_test_app();
        app.current_theme = Theme::HighContrast;
        update(&mut app, key(KeyCode::Char('T')));
        assert_eq!(app.current_theme, Theme::Default);
    }

    #[test]
    fn t_key_sets_status_message() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('T')));
        let status = app.current_status_text();
        assert!(
            status.contains("Theme:"),
            "Status should contain 'Theme:' after T key, got: {:?}",
            status
        );
    }

    #[test]
    fn t_key_three_presses_returns_to_default() {
        use crate::ui::theme::Theme;
        let mut app = make_test_app();
        for _ in 0..3 {
            update(&mut app, key(KeyCode::Char('T')));
        }
        assert_eq!(app.current_theme, Theme::Default);
    }

    // ── Fetch counter / spinner ───────────────────────────────────────────────

    #[test]
    fn fetch_started_increments_pending_requests() {
        let mut app = make_test_app();
        assert_eq!(app.pending_requests, 0);
        update(&mut app, Event::FetchStarted);
        assert_eq!(app.pending_requests, 1);
        update(&mut app, Event::FetchStarted);
        assert_eq!(app.pending_requests, 2);
    }

    #[test]
    fn fetch_complete_decrements_pending_requests() {
        let mut app = make_test_app();
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchComplete);
        assert_eq!(app.pending_requests, 1);
    }

    #[test]
    fn fetch_complete_sets_last_updated_when_counter_reaches_zero() {
        let mut app = make_test_app();
        assert!(app.last_updated.is_none());
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchComplete);
        assert!(
            app.last_updated.is_some(),
            "last_updated should be set once all fetches complete"
        );
    }

    #[test]
    fn fetch_complete_does_not_set_last_updated_while_still_pending() {
        let mut app = make_test_app();
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchStarted);
        update(&mut app, Event::FetchComplete); // still 1 in-flight
        assert!(
            app.last_updated.is_none(),
            "last_updated must not be set while fetches are still in-flight"
        );
    }

    #[test]
    fn fetch_complete_does_not_underflow_pending_requests() {
        let mut app = make_test_app();
        // Simulate spurious extra FetchComplete without FetchStarted
        update(&mut app, Event::FetchComplete);
        assert_eq!(
            app.pending_requests, 0,
            "saturating_sub should prevent underflow"
        );
    }

    #[test]
    fn tick_advances_spinner_when_requests_pending() {
        let mut app = make_test_app();
        app.pending_requests = 1;
        let before = app.spinner_tick;
        update(&mut app, Event::Tick);
        assert_eq!(app.spinner_tick, before.wrapping_add(1));
    }

    #[test]
    fn tick_does_not_advance_spinner_when_idle() {
        let mut app = make_test_app();
        assert_eq!(app.pending_requests, 0);
        let before = app.spinner_tick;
        update(&mut app, Event::Tick);
        assert_eq!(
            app.spinner_tick, before,
            "spinner should not advance when idle"
        );
    }

    #[test]
    fn spinner_frame_cycles_through_ten_frames() {
        let mut app = make_test_app();
        let frames: Vec<char> = (0..10)
            .map(|_| {
                let f = app.spinner_frame();
                app.spinner_tick = app.spinner_tick.wrapping_add(1);
                f
            })
            .collect();
        // All frames distinct within a cycle
        let unique: std::collections::HashSet<char> = frames.iter().copied().collect();
        assert_eq!(unique.len(), 10, "spinner should have 10 distinct frames");
        // Frame 10 wraps back to frame 0
        assert_eq!(
            app.spinner_frame(),
            frames[0],
            "spinner should wrap after 10 ticks"
        );
    }

    // ── copy symbol ('c' key) ─────────────────────────────────────────────────

    #[test]
    fn c_key_on_watchlist_with_selection_sets_status_message() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA"]));
        app.watchlist_state.select(Some(0));
        update(&mut app, key(KeyCode::Char('c')));
        let status = app.current_status_text();
        // Either "Copied AAPL to clipboard" or a clipboard error — either way non-empty
        assert!(
            !status.is_empty(),
            "pressing 'c' with a selection must always set a status message"
        );
        assert!(
            status.contains("AAPL") || status.contains("Clipboard") || status.contains("clipboard"),
            "status should mention symbol or clipboard; got: {status:?}"
        );
    }

    #[test]
    fn c_key_on_watchlist_without_selection_sets_no_symbol_selected_message() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        // no selection
        update(&mut app, key(KeyCode::Char('c')));
        assert_eq!(app.current_status_text(), "No symbol selected");
    }

    #[test]
    fn c_key_on_positions_with_selection_sets_status_message() {
        let (mut app, _rx) = positions_app();
        update(&mut app, key(KeyCode::Char('c')));
        let status = app.current_status_text();
        assert!(
            !status.is_empty(),
            "pressing 'c' on positions with selection must set a status message"
        );
    }

    #[test]
    fn c_key_on_orders_does_not_copy_but_opens_cancel_modal() {
        let mut app = orders_app();
        // Orders tab: 'c' should still trigger cancel confirm, not copy
        update(&mut app, key(KeyCode::Char('c')));
        assert!(
            matches!(app.modal, Some(Modal::Confirm { .. })),
            "pressing 'c' in Orders should open cancel confirm modal, not copy"
        );
        // Status should not be set to a copy message
        let status = app.current_status_text();
        assert!(
            !status.contains("Copied"),
            "Orders 'c' must not trigger copy; got: {status:?}"
        );
    }

    #[test]
    fn c_key_on_account_tab_sets_no_symbol_selected() {
        let mut app = make_test_app();
        assert_eq!(app.active_tab, Tab::Account);
        update(&mut app, key(KeyCode::Char('c')));
        assert_eq!(app.current_status_text(), "No symbol selected");
    }

    // ── fill_notification_text ──────────────────────────────────────────────

    #[test]
    fn fill_notification_fill_with_price() {
        let order = Order {
            filled_avg_price: Some(dec!(173.42)),
            ..make_order("o1", "filled")
        };
        let msg = fill_notification_text(&order, "fill").unwrap();
        assert_eq!(msg, "✓ BUY 10 AAPL filled @ $173.42");
    }

    #[test]
    fn fill_notification_fill_without_price() {
        let order = make_order("o1", "filled");
        let msg = fill_notification_text(&order, "fill").unwrap();
        assert_eq!(msg, "✓ BUY 10 AAPL filled");
    }

    #[test]
    fn fill_notification_partial_fill_with_price() {
        let order = Order {
            filled_qty: dec!(5),
            filled_avg_price: Some(dec!(173.40)),
            ..make_order("o1", "partially_filled")
        };
        let msg = fill_notification_text(&order, "partial_fill").unwrap();
        assert_eq!(msg, "~ BUY 5/10 AAPL partial fill @ $173.40");
    }

    #[test]
    fn fill_notification_partial_fill_without_price() {
        let order = Order {
            filled_qty: dec!(3),
            ..make_order("o1", "partially_filled")
        };
        let msg = fill_notification_text(&order, "partial_fill").unwrap();
        assert_eq!(msg, "~ BUY 3/10 AAPL partial fill");
    }

    #[test]
    fn fill_notification_rejected() {
        let order = make_order("o1", "rejected");
        let msg = fill_notification_text(&order, "rejected").unwrap();
        assert_eq!(msg, "✗ BUY 10 AAPL rejected");
    }

    #[test]
    fn fill_notification_expired() {
        let order = make_order("o1", "expired");
        let msg = fill_notification_text(&order, "expired").unwrap();
        assert_eq!(msg, "✗ BUY 10 AAPL expired");
    }

    #[test]
    fn fill_notification_canceled() {
        let order = make_order("o1", "canceled");
        let msg = fill_notification_text(&order, "canceled").unwrap();
        assert_eq!(msg, "✗ BUY 10 AAPL canceled");
    }

    #[test]
    fn fill_notification_pending_new_is_none() {
        let order = make_order("o1", "pending_new");
        assert!(fill_notification_text(&order, "pending_new").is_none());
    }

    #[test]
    fn fill_notification_unknown_event_is_none() {
        let order = make_order("o1", "accepted");
        assert!(fill_notification_text(&order, "replaced").is_none());
    }

    // ── TradeUpdate event dispatch ──────────────────────────────────────────

    #[test]
    fn trade_update_fill_pushes_notification() {
        let mut app = make_test_app();
        app.prefs.notifications.fill_notifications_enabled = true;
        let order = Order {
            filled_avg_price: Some(dec!(173.42)),
            ..make_order("o1", "filled")
        };
        update(
            &mut app,
            Event::TradeUpdate {
                order,
                event_type: "fill".to_string(),
            },
        );
        let status = app.current_status_text();
        assert!(
            status.contains("✓") && status.contains("AAPL"),
            "expected fill notification, got: {status:?}"
        );
    }

    #[test]
    fn trade_update_fill_skipped_when_notifications_disabled() {
        let mut app = make_test_app();
        app.prefs.notifications.fill_notifications_enabled = false;
        let order = Order {
            filled_avg_price: Some(dec!(173.42)),
            ..make_order("o1", "filled")
        };
        update(
            &mut app,
            Event::TradeUpdate {
                order,
                event_type: "fill".to_string(),
            },
        );
        let status = app.current_status_text();
        assert!(
            !status.contains("✓"),
            "expected no notification when disabled, got: {status:?}"
        );
    }

    #[test]
    fn trade_update_rejected_pushes_notification() {
        let mut app = make_test_app();
        app.prefs.notifications.fill_notifications_enabled = true;
        update(
            &mut app,
            Event::TradeUpdate {
                order: make_order("o1", "rejected"),
                event_type: "rejected".to_string(),
            },
        );
        let status = app.current_status_text();
        assert!(
            status.contains("✗") && status.contains("AAPL"),
            "expected rejected notification, got: {status:?}"
        );
    }

    #[test]
    fn trade_update_pending_no_notification() {
        let mut app = make_test_app();
        app.prefs.notifications.fill_notifications_enabled = true;
        update(
            &mut app,
            Event::TradeUpdate {
                order: make_order("o1", "pending_new"),
                event_type: "pending_new".to_string(),
            },
        );
        let status = app.current_status_text();
        assert!(
            !status.contains("✓") && !status.contains("✗") && !status.contains("~"),
            "pending_new should not push a notification, got: {status:?}"
        );
    }

    // ── MarketQuote streaming equity ──────────────────────────────────────────

    fn make_position(symbol: &str, qty: &str, price: &str) -> crate::types::Position {
        crate::types::Position {
            symbol: symbol.into(),
            qty: qty.parse().unwrap(),
            avg_entry_price: price.parse().unwrap(),
            current_price: price.parse().unwrap(),
            market_value: dec!(0),
            unrealized_pl: dec!(0),
            unrealized_plpc: dec!(0),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }
    }

    #[test]
    fn market_quote_pushes_equity_when_positions_present() {
        let mut app = make_test_app();
        app.account = Some(crate::types::AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position("AAPL", "10", "150.00")];
        update(
            &mut app,
            Event::MarketQuote(Quote {
                symbol: "AAPL".into(),
                ap: Some(200.00),
                bp: None,
                ..Default::default()
            }),
        );
        // Quote stored
        assert!(app.quotes.contains_key("AAPL"));
        // Equity pushed: 10 × $200 = $2000 → 200000 cents
        assert_eq!(
            app.equity_history,
            vec![200_000],
            "equity_history should have streaming sample"
        );
    }

    #[test]
    fn market_quote_no_equity_push_without_positions() {
        let mut app = make_test_app();
        // No positions — push_equity_from_quotes should skip silently
        update(
            &mut app,
            Event::MarketQuote(Quote {
                symbol: "AAPL".into(),
                ap: Some(200.00),
                bp: None,
                ..Default::default()
            }),
        );
        assert!(
            app.equity_history.is_empty(),
            "no equity sample without positions"
        );
    }

    // ── IntradayBarsReceived fetch timestamp ──────────────────────────────────

    #[test]
    fn intraday_bars_received_records_fetched_at_timestamp() {
        let mut app = make_test_app();
        let before = std::time::Instant::now();
        update(
            &mut app,
            Event::IntradayBarsReceived {
                symbol: "MSFT".into(),
                bars: vec![10_000, 10_050],
            },
        );
        let after = std::time::Instant::now();
        let ts = app
            .intraday_fetched_at
            .get("MSFT")
            .expect("fetched_at should be recorded");
        assert!(
            *ts >= before && *ts <= after,
            "fetched_at should be close to now"
        );
        // Bars also stored
        assert_eq!(
            app.intraday_bars.get("MSFT"),
            Some(&vec![10_000u64, 10_050])
        );
    }

    // ── Tick intraday refresh ─────────────────────────────────────────────────

    #[test]
    fn tick_dispatches_intraday_refresh_when_due() {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        // Open a SymbolDetail modal for AAPL
        app.modal = Some(crate::app::Modal::SymbolDetail("AAPL".into()));
        // Simulate a fetch that happened > 60 seconds ago
        app.intraday_fetched_at.insert(
            "AAPL".into(),
            std::time::Instant::now() - std::time::Duration::from_secs(61),
        );
        update(&mut app, Event::Tick);
        // A FetchIntradayBars command should have been dispatched
        let cmd = cmd_rx.try_recv().expect("command should be dispatched");
        assert!(
            matches!(cmd, Command::FetchIntradayBars(s) if s == "AAPL"),
            "expected FetchIntradayBars for AAPL"
        );
    }

    #[test]
    fn tick_skips_intraday_refresh_when_not_due() {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        app.modal = Some(crate::app::Modal::SymbolDetail("AAPL".into()));
        // Fetched just now — not due yet
        app.intraday_fetched_at
            .insert("AAPL".into(), std::time::Instant::now());
        update(&mut app, Event::Tick);
        assert!(
            cmd_rx.try_recv().is_err(),
            "no refresh command when interval not elapsed"
        );
    }

    #[test]
    fn tick_skips_intraday_refresh_when_no_modal() {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        // No modal open
        app.intraday_fetched_at.insert(
            "AAPL".into(),
            std::time::Instant::now() - std::time::Duration::from_secs(61),
        );
        update(&mut app, Event::Tick);
        assert!(
            cmd_rx.try_recv().is_err(),
            "no refresh command without an open modal"
        );
    }

    #[test]
    fn tick_skips_intraday_refresh_when_never_fetched() {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        // Modal open but bars were never fetched (no entry in intraday_fetched_at)
        app.modal = Some(crate::app::Modal::SymbolDetail("AAPL".into()));
        update(&mut app, Event::Tick);
        assert!(
            cmd_rx.try_recv().is_err(),
            "no refresh command when bars have never been fetched"
        );
    }

    #[test]
    fn tick_dispatches_intraday_refresh_for_position_detail_modal() {
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        app.modal = Some(crate::app::Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        app.intraday_fetched_at.insert(
            "TSLA".into(),
            std::time::Instant::now() - std::time::Duration::from_secs(61),
        );
        update(&mut app, Event::Tick);
        let cmd = cmd_rx.try_recv().expect("command should be dispatched");
        assert!(
            matches!(cmd, Command::FetchIntradayBars(s) if s == "TSLA"),
            "expected FetchIntradayBars for TSLA"
        );
    }

    // ── p key / equity range toggle ───────────────────────────────────────────

    fn make_app_with_cmd() -> (App, tokio::sync::mpsc::Receiver<Command>) {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let app = App::new(
            crate::config::AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: crate::config::AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            cmd_tx,
            symbol_tx,
        );
        (app, cmd_rx)
    }

    #[test]
    fn p_key_cycles_equity_range_from_one_day_to_one_week() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1, 2, 3];
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.equity_range, crate::app::EquityRange::OneWeek);
    }

    #[test]
    fn p_key_clears_equity_history_on_range_change() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1, 2, 3];
        update(&mut app, key(KeyCode::Char('p')));
        assert!(
            app.equity_history.is_empty(),
            "history should be cleared when range changes"
        );
    }

    #[test]
    fn p_key_clears_crosshair_cursor_on_range_change() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1, 2, 3];
        app.equity_chart_cursor = Some(2);
        update(&mut app, key(KeyCode::Char('p')));
        assert!(
            app.equity_chart_cursor.is_none(),
            "cursor should be cleared when range changes"
        );
    }

    #[test]
    fn p_key_dispatches_fetch_portfolio_history_command() {
        let (mut app, mut cmd_rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1, 2, 3];
        update(&mut app, key(KeyCode::Char('p')));
        let cmd = cmd_rx
            .try_recv()
            .expect("FetchPortfolioHistory command should be dispatched");
        assert!(
            matches!(
                cmd,
                Command::FetchPortfolioHistory { period, timeframe }
                    if period == "1W" && timeframe == "1H"
            ),
            "command should carry the new range's API params"
        );
    }

    #[test]
    fn p_key_dispatches_correct_params_for_ytd() {
        let (mut app, mut cmd_rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_range = crate::app::EquityRange::OneMonth;
        app.equity_history = vec![1];
        update(&mut app, key(KeyCode::Char('p')));
        let cmd = cmd_rx.try_recv().expect("command dispatched");
        assert!(
            matches!(
                cmd,
                Command::FetchPortfolioHistory { period, timeframe }
                    if period == "YTD" && timeframe == "1D"
            ),
            "expected YTD/1D params"
        );
    }

    #[test]
    fn p_key_sets_status_message_with_new_range_label() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1];
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.current_status_text(), "Equity range: 1W");
    }

    #[test]
    fn p_key_cycles_all_four_ranges() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history = vec![1];
        assert_eq!(app.equity_range, crate::app::EquityRange::OneDay);
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.equity_range, crate::app::EquityRange::OneWeek);
        app.equity_history = vec![1];
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.equity_range, crate::app::EquityRange::OneMonth);
        app.equity_history = vec![1];
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.equity_range, crate::app::EquityRange::Ytd);
        app.equity_history = vec![1];
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(
            app.equity_range,
            crate::app::EquityRange::OneDay,
            "should wrap back to 1D"
        );
    }

    #[test]
    fn p_key_on_empty_history_is_handled_gracefully() {
        let (mut app, mut cmd_rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        // equity_history is empty; p key should still cycle and dispatch command
        update(&mut app, key(KeyCode::Char('p')));
        assert_eq!(app.equity_range, crate::app::EquityRange::OneWeek);
        assert!(
            cmd_rx.try_recv().is_ok(),
            "command should still be dispatched"
        );
    }

    // ── SnapshotsUpdated ──────────────────────────────────────────────────────

    fn make_snapshot() -> crate::types::Snapshot {
        crate::types::Snapshot {
            latest_trade: Some(crate::types::SnapshotTrade { p: 185.0 }),
            latest_quote: None,
            daily_bar: None,
            prev_daily_bar: None,
        }
    }

    #[test]
    fn snapshots_updated_stores_snapshots() {
        let mut app = make_test_app();
        assert!(app.snapshots.is_empty());
        let mut snapshots = std::collections::HashMap::new();
        snapshots.insert("AAPL".to_string(), make_snapshot());
        update(&mut app, Event::SnapshotsUpdated(snapshots));
        assert_eq!(
            app.snapshots.len(),
            1,
            "snapshots map should have one entry"
        );
        assert!(app.snapshots.contains_key("AAPL"));
        assert_eq!(
            app.snapshots["AAPL"].latest_trade.as_ref().map(|t| t.p),
            Some(185.0)
        );
    }

    #[test]
    fn snapshots_updated_replaces_existing_snapshots() {
        let mut app = make_test_app();
        let mut old = std::collections::HashMap::new();
        old.insert("TSLA".to_string(), make_snapshot());
        app.snapshots = old;
        let mut new_snaps = std::collections::HashMap::new();
        new_snaps.insert("AAPL".to_string(), make_snapshot());
        update(&mut app, Event::SnapshotsUpdated(new_snaps));
        assert!(
            !app.snapshots.contains_key("TSLA"),
            "old snapshots should be replaced"
        );
        assert!(app.snapshots.contains_key("AAPL"));
    }

    #[test]
    fn snapshots_updated_empty_clears_snapshots() {
        let mut app = make_test_app();
        let mut existing = std::collections::HashMap::new();
        existing.insert("AAPL".to_string(), make_snapshot());
        app.snapshots = existing;
        update(
            &mut app,
            Event::SnapshotsUpdated(std::collections::HashMap::new()),
        );
        assert!(
            app.snapshots.is_empty(),
            "SnapshotsUpdated with empty map should clear snapshots"
        );
    }

    // ── evaluate_price_alert: no ask/bid ──────────────────────────────────────

    #[test]
    fn alert_skipped_when_quote_has_no_ask_and_no_bid() {
        let (mut app, _rx) = make_app_with_cmd();
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(100.0),
                below: Some(50.0),
                ..Default::default()
            },
        );
        // Both ap and bp are None → evaluate_price_alert returns early.
        let q = crate::types::Quote {
            symbol: "AAPL".into(),
            ap: None,
            bp: None,
            ..Default::default()
        };
        update(&mut app, Event::MarketQuote(q));
        assert_eq!(
            app.current_status_text(),
            "",
            "no alert should fire when neither ask nor bid is present"
        );
        assert!(
            !app.price_alerts["AAPL"].above_triggered,
            "above_triggered must remain false"
        );
        assert!(
            !app.price_alerts["AAPL"].below_triggered,
            "below_triggered must remain false"
        );
    }

    // ── equity chart cursor: empty history ────────────────────────────────────

    #[test]
    fn left_key_on_account_tab_with_empty_history_is_noop() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history.clear();
        app.equity_chart_cursor = None;
        update(&mut app, key(KeyCode::Left));
        assert!(
            app.equity_chart_cursor.is_none(),
            "cursor should stay None when history is empty"
        );
    }

    #[test]
    fn right_key_on_account_tab_with_empty_history_is_noop() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history.clear();
        app.equity_chart_cursor = None;
        update(&mut app, key(KeyCode::Right));
        assert!(
            app.equity_chart_cursor.is_none(),
            "cursor should stay None when history is empty"
        );
    }

    #[test]
    fn h_key_on_account_tab_with_empty_history_is_noop() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history.clear();
        update(&mut app, key(KeyCode::Char('h')));
        assert!(app.equity_chart_cursor.is_none());
    }

    #[test]
    fn l_key_on_account_tab_with_empty_history_is_noop() {
        let (mut app, _rx) = make_app_with_cmd();
        app.active_tab = Tab::Account;
        app.equity_history.clear();
        update(&mut app, key(KeyCode::Char('l')));
        assert!(app.equity_chart_cursor.is_none());
    }

    // ── Preferences modal (P key) ─────────────────────────────────────────────

    #[test]
    fn p_key_opens_preferences_modal() {
        let (mut app, _rx) = make_app_with_cmd();
        update(&mut app, key(KeyCode::Char('P')));
        assert!(
            matches!(app.modal, Some(Modal::Preferences(_))),
            "P should open Preferences modal"
        );
    }

    #[test]
    fn p_key_supplements_live_saved_from_in_memory_config_when_live_env() {
        use crate::config::AlpacaEnv;
        let (mut app, _rx) = make_app_with_cmd();
        app.config.env = AlpacaEnv::Live;
        app.config.key = "LIVE_KEY_IN_MEM".to_string();
        app.config.secret = "LIVE_SECRET_IN_MEM".to_string();
        update(&mut app, key(KeyCode::Char('P')));
        if let Some(Modal::Preferences(ref state)) = app.modal {
            // When keychain has no entry, live_saved is supplemented from app.config.
            // If keychain already had an entry, live_saved comes from there — either way no panic.
            if let Some((k, s)) = &state.live_saved {
                // The value is either from keychain or from in-memory config.
                assert!(!k.is_empty(), "live key should not be empty");
                assert!(!s.is_empty(), "live secret should not be empty");
            }
        } else {
            panic!("expected Preferences modal");
        }
    }

    #[test]
    fn p_key_supplements_paper_saved_from_in_memory_config_when_paper_env() {
        use crate::config::AlpacaEnv;
        let (mut app, _rx) = make_app_with_cmd();
        // make_test_app uses Paper env with non-empty key/secret already.
        assert_eq!(app.config.env, AlpacaEnv::Paper);
        assert!(!app.config.key.is_empty());
        update(&mut app, key(KeyCode::Char('P')));
        if let Some(Modal::Preferences(ref state)) = app.modal {
            // paper_saved must be Some — either from keychain or from app.config.
            assert!(
                state.paper_saved.is_some(),
                "paper_saved should be populated when paper env has in-memory creds"
            );
        } else {
            panic!("expected Preferences modal");
        }
    }

    #[test]
    fn p_key_with_empty_in_memory_key_does_not_supplement() {
        use crate::config::AlpacaEnv;
        let (mut app, _rx) = make_app_with_cmd();
        app.config.env = AlpacaEnv::Paper;
        app.config.key = String::new();
        app.config.secret = String::new();
        update(&mut app, key(KeyCode::Char('P')));
        if let Some(Modal::Preferences(ref state)) = app.modal {
            // Empty in-memory key must not be used as the supplement value.
            if let Some((k, _)) = &state.paper_saved {
                assert!(
                    !k.is_empty(),
                    "empty in-memory key must not populate paper_saved"
                );
            }
            // paper_saved may be Some from keychain or None — both are valid.
        }
    }

    // ── W: paper ↔ live account toggle ───────────────────────────────────────

    #[test]
    fn w_opens_account_toggle_modal_targeting_live_from_paper() {
        let mut app = make_test_app(); // test app runs on Paper
        update(&mut app, key(KeyCode::Char('W')));
        assert!(matches!(
            app.modal,
            Some(Modal::ConfirmAccountToggle {
                target: crate::config::AlpacaEnv::Live
            })
        ));
        assert!(app.pending_account_switch.is_none());
    }

    #[test]
    fn w_opens_account_toggle_modal_targeting_paper_from_live() {
        let mut app = make_test_app();
        app.config.env = crate::config::AlpacaEnv::Live;
        update(&mut app, key(KeyCode::Char('W')));
        assert!(matches!(
            app.modal,
            Some(Modal::ConfirmAccountToggle {
                target: crate::config::AlpacaEnv::Paper
            })
        ));
    }

    #[test]
    fn account_toggle_confirm_with_y_queues_switch() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('W')));
        update(&mut app, key(KeyCode::Char('y')));
        assert!(app.modal.is_none());
        assert_eq!(
            app.pending_account_switch,
            Some(crate::config::AlpacaEnv::Live)
        );
    }

    #[test]
    fn account_toggle_confirm_with_enter_queues_switch() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('W')));
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.pending_account_switch,
            Some(crate::config::AlpacaEnv::Live)
        );
    }

    #[test]
    fn account_toggle_cancel_with_esc_or_n_queues_nothing() {
        for cancel in [KeyCode::Esc, KeyCode::Char('n')] {
            let mut app = make_test_app();
            update(&mut app, key(KeyCode::Char('W')));
            update(&mut app, key(cancel));
            assert!(app.modal.is_none(), "{cancel:?} should close the modal");
            assert!(app.pending_account_switch.is_none());
        }
    }

    #[test]
    fn account_toggle_ignores_unrelated_keys() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('W')));
        update(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(
            app.modal,
            Some(Modal::ConfirmAccountToggle { .. })
        ));
        assert!(app.pending_account_switch.is_none());
    }

    // ── symbol detail: news feed ─────────────────────────────────────────────

    fn news_article(headline: &str, url: Option<&str>) -> crate::types::NewsArticle {
        crate::types::NewsArticle {
            headline: headline.into(),
            source: "reuters".into(),
            created_at: "2026-05-12T13:30:00Z".into(),
            url: url.map(String::from),
        }
    }

    fn app_with_news(headlines: &[&str]) -> App {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        app.news_cache.insert(
            "AAPL".into(),
            headlines
                .iter()
                .map(|h| news_article(h, Some("https://example.com/x")))
                .collect(),
        );
        app
    }

    #[test]
    fn news_received_event_populates_cache_and_clears_failure() {
        let mut app = make_test_app();
        app.news_failed.insert("AAPL".into());
        update(
            &mut app,
            Event::NewsReceived {
                symbol: "AAPL".into(),
                articles: vec![news_article("One", None)],
            },
        );
        assert_eq!(app.news_cache["AAPL"].len(), 1);
        assert!(!app.news_failed.contains("AAPL"));
    }

    #[test]
    fn news_failed_event_marks_failure_without_caching() {
        let mut app = make_test_app();
        update(&mut app, Event::NewsFailed("AAPL".into()));
        assert!(app.news_failed.contains("AAPL"));
        assert!(!app.news_cache.contains_key("AAPL"));
    }

    #[test]
    fn opening_symbol_detail_from_watchlist_requests_news() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));
        update(&mut app, key(KeyCode::Enter));

        let mut cmds = vec![];
        while let Ok(c) = cmd_rx.try_recv() {
            cmds.push(c);
        }
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::FetchNews(s) if s == "AAPL")),
            "expected FetchNews for AAPL, got {cmds:?}"
        );
    }

    #[test]
    fn opening_symbol_detail_from_global_search_requests_news() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.modal = Some(Modal::GlobalSearch {
            query: "TSLA".into(),
        });
        update(&mut app, key(KeyCode::Enter));

        let mut cmds = vec![];
        while let Ok(c) = cmd_rx.try_recv() {
            cmds.push(c);
        }
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::FetchNews(s) if s == "TSLA")),
            "expected FetchNews for TSLA, got {cmds:?}"
        );
    }

    #[test]
    fn reopening_symbol_detail_uses_cached_news_without_refetching() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.news_cache
            .insert("AAPL".into(), vec![news_article("Cached", None)]);
        app.news_selected = 3;
        app.request_news("AAPL");

        assert_eq!(app.news_selected, 0, "selection resets on open");
        assert!(
            cmd_rx.try_recv().is_err(),
            "cached symbol must not be refetched"
        );
    }

    #[test]
    fn reopening_after_failure_retries_the_fetch() {
        let (mut app, mut cmd_rx) = app_with_rx();
        app.news_failed.insert("AAPL".into());
        app.request_news("AAPL");

        assert!(!app.news_failed.contains("AAPL"));
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::FetchNews(s)) if s == "AAPL"
        ));
    }

    #[test]
    fn j_and_k_scroll_news_selection_within_bounds() {
        let mut app = app_with_news(&["a", "b", "c"]);
        update(&mut app, key(KeyCode::Char('j')));
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.news_selected, 2);
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.news_selected, 2, "j clamps at the last headline");
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.news_selected, 1);
        update(&mut app, key(KeyCode::Char('k')));
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.news_selected, 0, "k clamps at the first headline");
    }

    #[test]
    fn down_and_up_arrows_also_scroll_news() {
        let mut app = app_with_news(&["a", "b"]);
        update(&mut app, key(KeyCode::Down));
        assert_eq!(app.news_selected, 1);
        update(&mut app, key(KeyCode::Up));
        assert_eq!(app.news_selected, 0);
    }

    #[test]
    fn j_with_no_news_keeps_selection_at_zero_and_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.news_selected, 0);
        assert!(matches!(app.modal, Some(Modal::SymbolDetail(_))));
    }

    #[test]
    fn enter_with_no_news_reports_nothing_to_copy() {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(app.current_status_text(), "No news to copy");
        assert!(matches!(app.modal, Some(Modal::SymbolDetail(_))));
    }

    #[test]
    fn enter_on_article_without_link_says_so() {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        app.news_cache
            .insert("AAPL".into(), vec![news_article("No link", None)]);
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(app.current_status_text(), "This article has no link");
    }

    #[test]
    fn enter_on_article_with_link_attempts_clipboard_copy_and_keeps_modal() {
        let mut app = app_with_news(&["a"]);
        update(&mut app, key(KeyCode::Enter));
        let status = app.current_status_text();
        // The clipboard is unavailable on headless CI, so accept either outcome.
        assert!(
            status.contains("Copied article link") || status.to_lowercase().contains("clipboard"),
            "unexpected status: {status:?}"
        );
        assert!(matches!(app.modal, Some(Modal::SymbolDetail(_))));
    }

    #[test]
    fn opening_position_detail_requests_news() {
        let (mut app, mut cmd_rx) = positions_app();
        update(&mut app, key(KeyCode::Enter));

        let mut cmds = vec![];
        while let Ok(c) = cmd_rx.try_recv() {
            cmds.push(c);
        }
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::FetchNews(s) if s == "AAPL")),
            "expected FetchNews for AAPL, got {cmds:?}"
        );
    }

    #[test]
    fn position_detail_scrolls_news_and_enter_copies_link() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        app.news_cache.insert(
            "AAPL".into(),
            vec![
                news_article("a", Some("https://example.com/a")),
                news_article("b", None),
            ],
        );

        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.news_selected, 1);
        update(&mut app, key(KeyCode::Enter));
        assert_eq!(app.current_status_text(), "This article has no link");
        update(&mut app, key(KeyCode::Char('k')));
        assert_eq!(app.news_selected, 0);
        assert!(matches!(app.modal, Some(Modal::PositionDetail { .. })));
    }

    // ── bulk watchlist import ────────────────────────────────────────────────

    fn import_app(existing: &[&str]) -> (App, tokio::sync::mpsc::Receiver<Command>) {
        let (mut app, rx) = app_with_rx();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(existing));
        (app, rx)
    }

    fn bulk_input_is(app: &App, expected: &str) -> bool {
        matches!(&app.modal, Some(Modal::BulkImport { input, .. }) if input == expected)
    }

    #[test]
    fn bulk_import_typing_uppercases_and_backspace_deletes() {
        let (mut app, _rx) = import_app(&[]);
        update(&mut app, key(KeyCode::Char('I')));
        for c in "aapl,".chars() {
            update(&mut app, key(KeyCode::Char(c)));
        }
        assert!(bulk_input_is(&app, "AAPL,"), "modal: {:?}", app.modal);
        update(&mut app, key(KeyCode::Backspace));
        assert!(bulk_input_is(&app, "AAPL"), "modal: {:?}", app.modal);
    }

    #[test]
    fn bulk_import_enter_sends_one_command_with_existing_plus_new_symbols() {
        let (mut app, mut cmd_rx) = import_app(&["AAPL"]);
        update(&mut app, key(KeyCode::Char('I')));
        update(&mut app, Event::Paste("aapl, tsla\nGOOG\n$$ tsla".into()));
        update(&mut app, key(KeyCode::Enter));

        assert!(
            app.modal.is_none(),
            "modal closes after a successful import"
        );
        let cmd = cmd_rx.try_recv().unwrap();
        assert!(
            matches!(
                &cmd,
                Command::ImportWatchlist {
                    watchlist_id,
                    name,
                    symbols,
                    added: 2,
                    duplicates: 2,
                    invalid: 1,
                } if *watchlist_id == crate::app::test_helpers::test_watchlist_id()
                    && name == "Test"
                    && symbols.iter().eq(["AAPL", "TSLA", "GOOG"].iter())
            ),
            "got {cmd:?}"
        );
        assert!(cmd_rx.try_recv().is_err(), "exactly one request is sent");
    }

    #[test]
    fn bulk_import_enter_with_nothing_new_keeps_the_modal_open() {
        let (mut app, mut cmd_rx) = import_app(&["AAPL"]);
        update(&mut app, key(KeyCode::Char('I')));
        update(&mut app, Event::Paste("aapl 123".into()));
        update(&mut app, key(KeyCode::Enter));

        assert!(matches!(app.modal, Some(Modal::BulkImport { .. })));
        assert!(cmd_rx.try_recv().is_err());
        assert_eq!(
            app.current_status_text(),
            "No new symbols to import (1 duplicate, 1 invalid)"
        );
    }

    #[test]
    fn bulk_import_esc_cancels_without_sending() {
        let (mut app, mut cmd_rx) = import_app(&[]);
        update(&mut app, key(KeyCode::Char('I')));
        update(&mut app, Event::Paste("TSLA".into()));
        update(&mut app, key(KeyCode::Esc));
        assert!(app.modal.is_none());
        assert!(cmd_rx.try_recv().is_err());
    }

    #[test]
    fn bulk_import_ignores_unrelated_keys() {
        let (mut app, _rx) = import_app(&[]);
        update(&mut app, key(KeyCode::Char('I')));
        update(&mut app, key(KeyCode::Tab));
        assert!(bulk_input_is(&app, ""), "modal: {:?}", app.modal);
    }

    #[test]
    fn paste_into_bulk_import_keeps_newlines_and_drops_carriage_returns() {
        let (mut app, _rx) = import_app(&[]);
        update(&mut app, key(KeyCode::Char('I')));
        update(&mut app, Event::Paste("aapl\r\ntsla\r\n".into()));
        assert!(
            bulk_input_is(&app, "AAPL\nTSLA\n"),
            "modal: {:?}",
            app.modal
        );
        assert!(matches!(app.modal, Some(Modal::BulkImport { .. })));
    }

    #[test]
    fn paste_elsewhere_is_replayed_as_key_presses() {
        let (mut app, mut cmd_rx) = import_app(&[]);
        app.modal = Some(Modal::AddSymbol {
            input: String::new(),
            watchlist_id: WatchlistId::from_name("wl"),
        });
        update(&mut app, Event::Paste("tsla".into()));
        assert!(matches!(
            &app.modal,
            Some(Modal::AddSymbol { input, .. }) if input == "TSLA"
        ));

        // A trailing newline is an Enter, exactly as before bracketed paste.
        update(&mut app, Event::Paste("\n".into()));
        assert!(app.modal.is_none());
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::AddToWatchlist { symbol, .. }) if symbol == "TSLA"
        ));
    }

    // ── X: CSV snapshot of positions ─────────────────────────────────────────

    fn snapshot_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn x_on_positions_tab_writes_a_csv_and_reports_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("snaps");
        let (mut app, _rx) = positions_app();
        app.prefs.export.csv_snapshot_dir = Some(dir.clone());

        update(&mut app, key(KeyCode::Char('X')));

        let files = snapshot_files(&dir);
        assert_eq!(files.len(), 1, "got: {files:?}");
        let text = std::fs::read_to_string(&files[0]).unwrap();
        assert!(text.starts_with(crate::export::CSV_HEADER));
        assert!(
            text.contains(",AAPL,10,1550.00,150.00,50.00,0.033,155.00"),
            "got: {text}"
        );

        let status = app.current_status_text();
        assert!(
            status.starts_with("Exported 1 position to "),
            "got: {status}"
        );
        assert!(
            status.ends_with(files[0].file_name().unwrap().to_str().unwrap()),
            "status should name the file; got: {status}"
        );
    }

    #[test]
    fn x_with_no_positions_reports_it_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = make_test_app();
        app.active_tab = Tab::Positions;
        app.prefs.export.csv_snapshot_dir = Some(tmp.path().to_path_buf());

        update(&mut app, key(KeyCode::Char('X')));

        assert_eq!(
            app.current_status_text(),
            "Export failed: no positions to export"
        );
        assert!(snapshot_files(tmp.path()).is_empty());
    }

    #[test]
    fn x_reports_a_write_failure_instead_of_panicking() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("not-a-dir");
        std::fs::write(&blocker, "").unwrap();
        let (mut app, _rx) = positions_app();
        app.prefs.export.csv_snapshot_dir = Some(blocker);

        update(&mut app, key(KeyCode::Char('X')));

        let status = app.current_status_text();
        assert!(status.starts_with("Export failed: "), "got: {status}");
    }

    #[test]
    fn x_does_nothing_outside_the_positions_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, _rx) = positions_app();
        app.active_tab = Tab::Watchlist;
        app.prefs.export.csv_snapshot_dir = Some(tmp.path().to_path_buf());

        update(&mut app, key(KeyCode::Char('X')));

        assert!(snapshot_files(tmp.path()).is_empty());
    }

    // ── multiple watchlists: [ / ] ───────────────────────────────────────────

    fn list_summary(id: &str, name: &str) -> crate::types::WatchlistSummary {
        crate::types::WatchlistSummary {
            id: WatchlistId::from_name(id),
            name: name.into(),
        }
    }

    fn watchlist_with_id(id: &str, symbols: &[&str]) -> crate::types::Watchlist {
        let mut wl = make_watchlist(symbols);
        wl.id = WatchlistId::from_name(id);
        wl
    }

    fn app_on_watchlist_tab(lists: &[(&str, &str)]) -> App {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        update(
            &mut app,
            Event::WatchlistsListed(lists.iter().map(|(i, n)| list_summary(i, n)).collect()),
        );
        app
    }

    #[test]
    fn watchlists_listed_event_records_the_lists_and_activates_the_first() {
        let app = app_on_watchlist_tab(&[("a", "Alpha"), ("b", "Beta")]);
        assert_eq!(app.watchlists.len(), 2);
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("a")));
    }

    #[test]
    fn right_bracket_shows_the_next_watchlist_and_left_bracket_the_previous() {
        let mut app = app_on_watchlist_tab(&[("a", "Alpha"), ("b", "Beta"), ("c", "Gamma")]);
        update(&mut app, key(KeyCode::Char(']')));
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("b")));
        update(&mut app, key(KeyCode::Char('[')));
        update(&mut app, key(KeyCode::Char('[')));
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("c")),
            "wraps backwards"
        );
    }

    #[test]
    fn bracket_keys_do_nothing_outside_the_watchlist_tab() {
        let mut app = app_on_watchlist_tab(&[("a", "Alpha"), ("b", "Beta")]);
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char(']')));
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("a")));
    }

    #[test]
    fn bracket_keys_with_a_single_list_leave_the_view_alone() {
        let mut app = app_on_watchlist_tab(&[("only", "Only")]);
        update(
            &mut app,
            Event::WatchlistUpdated(watchlist_with_id("only", &["AAPL"])),
        );
        update(&mut app, key(KeyCode::Char(']')));
        update(&mut app, key(KeyCode::Char('[')));
        assert!(
            app.watchlist.is_some(),
            "single list behaves exactly as before"
        );
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("only"))
        );
    }

    #[test]
    fn an_update_for_the_active_list_is_shown_and_pushes_its_symbols_to_the_stream() {
        let (command_tx, _crx) = tokio::sync::mpsc::channel(1);
        let (symbol_tx, symbol_rx) = tokio::sync::watch::channel(vec![]);
        let mut app = make_test_app();
        app.symbol_tx = symbol_tx;
        app.command_tx = command_tx;
        update(
            &mut app,
            Event::WatchlistsListed(vec![list_summary("a", "Alpha"), list_summary("b", "Beta")]),
        );

        update(&mut app, key(KeyCode::Char('2')));
        app.cycle_watchlist(1);
        update(
            &mut app,
            Event::WatchlistUpdated(watchlist_with_id("b", &["TSLA", "NVDA"])),
        );

        assert_eq!(
            app.watchlist.as_ref().map(|w| w.id),
            Some(WatchlistId::from_name("b"))
        );
        assert_eq!(app.watchlist_state.selected(), Some(0));
        assert_eq!(*symbol_rx.borrow(), vec!["TSLA", "NVDA"]);
    }

    #[test]
    fn a_stale_update_for_the_list_just_left_is_ignored() {
        let (symbol_tx, symbol_rx) = tokio::sync::watch::channel(vec!["KEEP".to_string()]);
        let mut app = app_on_watchlist_tab(&[("a", "Alpha"), ("b", "Beta")]);
        app.symbol_tx = symbol_tx;

        // The user cycles to "b" while a poll for "a" is still in flight.
        update(&mut app, key(KeyCode::Char(']')));
        update(
            &mut app,
            Event::WatchlistUpdated(watchlist_with_id("a", &["AAPL"])),
        );

        assert!(app.watchlist.is_none(), "the old list must not reappear");
        assert_eq!(
            *symbol_rx.borrow(),
            vec!["KEEP"],
            "stream subscription untouched"
        );
    }

    #[test]
    fn the_first_update_is_accepted_before_any_list_is_known() {
        let mut app = make_test_app();
        update(
            &mut app,
            Event::WatchlistUpdated(watchlist_with_id("anything", &["AAPL"])),
        );
        assert!(app.watchlist.is_some());
    }

    // ── Trade history panel (tab 5) ───────────────────────────────────────────

    fn closed_order(
        id: &str,
        symbol: &str,
        side: &str,
        price: &str,
        at: &str,
    ) -> crate::types::Order {
        crate::types::Order {
            client_order_id: None,
            id: OrderId::from_name(id),
            symbol: symbol.into(),
            side: side.into(),
            qty: Some(dec!(1)),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            stop_price: None,
            status: "filled".into(),
            submitted_at: Some(at.into()),
            filled_at: Some(at.into()),
            filled_qty: dec!(1),
            filled_avg_price: Some(price.parse().unwrap()),
            time_in_force: "day".into(),
        }
    }

    #[test]
    fn key_5_switches_to_history_from_any_tab_including_orders() {
        let mut app = make_test_app();
        update(&mut app, key(KeyCode::Char('5')));
        assert_eq!(app.active_tab, Tab::History);
        app.active_tab = Tab::Orders;
        update(&mut app, key(KeyCode::Char('5')));
        assert_eq!(app.active_tab, Tab::History);
    }

    #[test]
    fn key_5_clears_the_equity_crosshair() {
        let mut app = make_test_app();
        app.equity_chart_cursor = Some(3);
        update(&mut app, key(KeyCode::Char('5')));
        assert_eq!(app.equity_chart_cursor, None);
    }

    #[test]
    fn tab_key_reaches_history_from_orders() {
        let mut app = make_test_app();
        app.active_tab = Tab::Orders;
        update(&mut app, key(KeyCode::Tab));
        assert_eq!(app.active_tab, Tab::History);
        update(&mut app, key(KeyCode::Tab));
        assert_eq!(app.active_tab, Tab::Account);
    }

    #[test]
    fn entering_history_requests_the_closed_orders_once() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('5')));
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
        assert!(app.history.loading);
        // Further events while the load is in flight must not queue another.
        update(&mut app, Event::Tick);
        update(&mut app, Event::Tick);
        assert!(rx.try_recv().is_err(), "one request per load");
    }

    #[test]
    fn other_tabs_never_request_the_history() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('3')));
        update(&mut app, Event::Tick);
        assert!(rx.try_recv().is_err());
        assert!(!app.history.loading);
    }

    #[test]
    fn arriving_by_mouse_also_requests_the_history() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, mut rx) = app_with_rx();
        app.hit_areas.tab_bar = ratatui::layout::Rect::new(0, 0, 80, 1);
        // "5:History" is the fifth tab: 11+13+13+10 columns plus four dividers in.
        update(
            &mut app,
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 56,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }),
        );
        assert_eq!(app.active_tab, Tab::History);
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
    }

    #[test]
    fn loaded_orders_become_trades_and_stop_the_loading_state() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('5')));
        let _ = rx.try_recv();
        update(
            &mut app,
            Event::TradeHistoryLoaded {
                orders: vec![
                    closed_order("1", "AAPL", "buy", "100", "2026-03-02T15:00:00Z"),
                    closed_order("2", "AAPL", "sell", "110", "2026-03-03T15:00:00Z"),
                ],
                truncated: true,
            },
        );
        assert!(app.history.loaded && !app.history.loading);
        assert!(app.history.truncated);
        assert_eq!(app.history.trades.len(), 2);
        assert_eq!(app.history.trades[0].pnl, Some(dec!(10)));
        // Loaded: staying on the tab must not fetch again.
        update(&mut app, Event::Tick);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_failed_load_is_not_retried_until_the_user_asks() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('5')));
        let _ = rx.try_recv();
        update(&mut app, Event::TradeHistoryFailed("boom".into()));
        assert_eq!(app.history.error.as_deref(), Some("boom"));
        assert!(!app.history.loading);
        update(&mut app, Event::Tick);
        assert!(rx.try_recv().is_err(), "no automatic retry loop");

        update(&mut app, key(KeyCode::Char('r')));
        assert!(app.history.error.is_none());
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
    }

    #[test]
    fn r_on_the_history_tab_reloads_after_a_successful_load() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('5')));
        let _ = rx.try_recv();
        update(
            &mut app,
            Event::TradeHistoryLoaded {
                orders: vec![],
                truncated: false,
            },
        );
        update(&mut app, key(KeyCode::Char('r')));
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
    }

    #[test]
    fn r_on_another_tab_defers_the_reload_until_history_is_visited() {
        let (mut app, mut rx) = app_with_rx();
        app.history.set_orders(&[], false);
        update(&mut app, key(KeyCode::Char('r')));
        assert!(rx.try_recv().is_err(), "not on the History tab");
        update(&mut app, key(KeyCode::Char('5')));
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
    }

    #[test]
    fn a_full_command_queue_leaves_the_fetch_for_the_next_event() {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let (command_tx, mut rx) = tokio::sync::mpsc::channel(1);
        command_tx.try_send(Command::FetchNews("X".into())).unwrap();
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        update(&mut app, key(KeyCode::Char('5')));
        assert!(!app.history.loading, "nothing was sent");
        assert!(app.history.error.is_none(), "a busy queue is not a failure");

        let _ = rx.try_recv(); // the handler catches up
        update(&mut app, Event::Tick);
        assert!(app.history.loading);
        assert!(matches!(rx.try_recv(), Ok(Command::FetchTradeHistory)));
    }

    #[test]
    fn a_stopped_command_handler_is_reported_not_retried_forever() {
        let mut app = make_test_app(); // its command receiver is already dropped
        update(&mut app, key(KeyCode::Char('5')));
        assert!(app
            .history
            .error
            .as_deref()
            .is_some_and(|e| e.contains("command handler stopped")));
        assert!(!app.history.needs_fetch());
    }

    #[test]
    fn slash_on_history_opens_the_symbol_prompt_not_global_search() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::History;
        app.history.set_orders(&[], false);
        update(&mut app, key(KeyCode::Char('/')));
        assert!(app.modal.is_none(), "global search must not open");
        assert!(app.history.prompt.is_some());
    }

    #[test]
    fn an_open_prompt_takes_every_key_including_global_shortcuts() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::History;
        app.history.set_orders(&[], false);
        update(&mut app, key(KeyCode::Char('/')));
        for c in ['q', '?', 'T', '5', 'r'] {
            update(&mut app, key(KeyCode::Char(c)));
        }
        assert!(!app.should_quit, "q is typed, not quit");
        assert!(app.modal.is_none(), "? is typed, not help");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "QT5R");
        update(&mut app, key(KeyCode::Esc));
        assert!(app.history.prompt.is_none());
    }

    #[test]
    fn a_stale_prompt_does_not_capture_keys_on_other_tabs() {
        let mut app = make_test_app();
        app.history.prompt = Some(crate::history::HistoryPrompt {
            filter: crate::history::HistoryFilter::Symbol,
            input: String::new(),
            error: None,
        });
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn history_keys_reach_the_panel_handler() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::History;
        app.history.set_orders(
            &[
                closed_order("1", "AAPL", "buy", "100", "2026-03-02T15:00:00Z"),
                closed_order("2", "TSLA", "buy", "300", "2026-03-03T15:00:00Z"),
            ],
            false,
        );
        update(&mut app, key(KeyCode::Char('j')));
        assert_eq!(app.history.table.selected(), Some(1));
        update(&mut app, key(KeyCode::Char('d')));
        assert!(app.history.prompt.is_some());
    }

    #[test]
    fn c_copies_nothing_when_no_history_row_is_selected() {
        let (mut app, _rx) = app_with_rx();
        app.active_tab = Tab::History;
        app.history.set_orders(&[], false);
        update(&mut app, key(KeyCode::Char('c')));
        assert_eq!(app.current_status_text(), "No symbol selected");
    }

    // ── equity chart view ─────────────────────────────────────────────────────

    #[test]
    fn e_on_the_account_tab_opens_the_equity_chart_and_requests_data() {
        let (mut app, mut rx) = app_with_rx();
        assert_eq!(app.active_tab, Tab::Account);
        update(&mut app, key(KeyCode::Char('e')));
        assert!(matches!(app.modal, Some(Modal::EquityChart)));
        assert!(app.equity_view.loading);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::FetchEquityChart { period, timeframe }) if period == "1D" && timeframe == "5Min"
        ));
    }

    #[test]
    fn e_works_even_before_the_small_chart_has_any_data() {
        let (mut app, _rx) = app_with_rx();
        assert!(app.equity_history.is_empty());
        update(&mut app, key(KeyCode::Char('e')));
        assert!(matches!(app.modal, Some(Modal::EquityChart)));
    }

    #[test]
    fn e_reopens_on_the_range_last_viewed() {
        let (mut app, mut rx) = app_with_rx();
        app.equity_view.range = crate::equity_view::ChartRange::OneMonth;
        update(&mut app, key(KeyCode::Char('e')));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::FetchEquityChart { period, .. }) if period == "1M"
        ));
    }

    #[test]
    fn e_on_other_tabs_does_not_open_the_chart() {
        let (mut app, mut rx) = app_with_rx();
        app.active_tab = Tab::Positions;
        update(&mut app, key(KeyCode::Char('e')));
        assert!(app.modal.is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_loaded_series_reaches_the_view_with_its_none_points() {
        let mut app = make_test_app();
        update(
            &mut app,
            Event::EquityChartLoaded {
                period: "1D".into(),
                equity: vec![Some(1.0), None, Some(3.0)],
                timestamps: vec![10, 20, 30],
            },
        );
        assert_eq!(app.equity_view.equity, vec![Some(1.0), None, Some(3.0)]);
        assert_eq!(app.equity_view.timestamps, vec![10, 20, 30]);
        assert_eq!(
            app.equity_view.loaded_for,
            Some(crate::equity_view::ChartRange::OneDay)
        );
    }

    #[test]
    fn a_reply_for_a_range_the_user_left_is_ignored() {
        let mut app = make_test_app();
        app.equity_view
            .select(crate::equity_view::ChartRange::OneYear);
        update(
            &mut app,
            Event::EquityChartLoaded {
                period: "1D".into(),
                equity: vec![Some(1.0)],
                timestamps: vec![],
            },
        );
        assert!(app.equity_view.equity.is_empty());
        update(
            &mut app,
            Event::EquityChartFailed {
                period: "1D".into(),
                message: "late".into(),
            },
        );
        assert!(app.equity_view.error.is_none());
    }

    #[test]
    fn a_failed_load_is_recorded_for_the_current_range() {
        let mut app = make_test_app();
        app.equity_view.loading = true;
        update(
            &mut app,
            Event::EquityChartFailed {
                period: "1D".into(),
                message: "boom".into(),
            },
        );
        assert_eq!(app.equity_view.error.as_deref(), Some("boom"));
        assert!(!app.equity_view.loading);
    }

    #[test]
    fn the_small_account_chart_range_key_is_unaffected() {
        let (mut app, mut rx) = app_with_rx();
        update(&mut app, key(KeyCode::Char('p')));
        assert!(app.modal.is_none());
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::FetchPortfolioHistory { .. })
        ));
    }
}
