use chrono::{DateTime, Utc};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Tabs},
    Frame,
};

use crate::app::{App, Tab};
use crate::types::MarketState;
use crate::ui::formatting::eastern;

/// The header's clock and date, in Eastern time.
fn header_time(now: DateTime<Utc>) -> String {
    eastern(now).format("%H:%M:%S ET  %Y-%m-%d").to_string()
}

pub fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.current_theme.colors();
    let env_label = app.config.env_label();
    let env_color = if env_label == "PAPER" {
        c.accent
    } else {
        c.negative
    };

    let (market_status, market_color, market_glyph) = app
        .clock
        .as_ref()
        .map(|cl| {
            let state = cl.market_state();
            let color = match &state {
                MarketState::Open => c.positive,
                MarketState::PreMarket => c.neutral,
                MarketState::AfterHours => Color::Magenta,
                MarketState::Closed => c.dim,
            };
            let glyph = if state == MarketState::Closed {
                "○"
            } else {
                "●"
            };
            (state.as_str(), color, glyph)
        })
        .unwrap_or(("—", c.dim, "○"));

    // "closes in 2h 14m" / "opens in 17h 5m", computed against the wall clock so
    // it stays accurate between clock polls.
    let market_countdown = app
        .clock
        .as_ref()
        .and_then(|cl| cl.countdown(Utc::now()))
        .map(|s| format!("  {s}"))
        .unwrap_or_default();

    let now = header_time(Utc::now());

    // Right-side indicator: spinner while fetching, or "Updated HH:MM:SS" when idle.
    let fetch_indicator = if app.pending_requests > 0 {
        format!("  {} Fetching…", app.spinner_frame())
    } else if let Some(updated_at) = app.last_updated {
        format!("  Updated {}", eastern(updated_at).format("%H:%M:%S"))
    } else {
        String::new()
    };

    let mut spans = vec![
        Span::styled(
            format!(" [{}] ", env_label),
            Style::default().fg(env_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "alpaca-trader-rs",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw("   "),
        Span::styled("Market: ", c.dim_style()),
        Span::styled(
            format!("{market_glyph} {market_status}"),
            Style::default()
                .fg(market_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(market_countdown, c.dim_style()),
        Span::styled(format!("   {}", now), c.dim_style()),
        Span::styled(fetch_indicator, c.dim_style()),
    ];

    if app.config.dry_run {
        spans.insert(
            1,
            Span::styled(
                " [DRY-RUN]",
                Style::default().fg(c.neutral).add_modifier(Modifier::BOLD),
            ),
        );
    }

    if !app.market_stream_ok || !app.account_stream_ok {
        // Build separate indicators for each stream so per-stream state is clear.
        for (ok, reconnecting, attempt, label) in [
            (
                app.market_stream_ok,
                app.market_stream_reconnecting,
                app.market_reconnect_attempt,
                "MARKET",
            ),
            (
                app.account_stream_ok,
                app.account_stream_reconnecting,
                app.account_reconnect_attempt,
                "ACCOUNT",
            ),
        ] {
            if ok {
                continue;
            }
            let (text, color) = if reconnecting {
                (
                    format!(" ⟳ {} reconnecting… ({})", label, attempt),
                    c.neutral,
                )
            } else if attempt > 0 {
                // Max attempts exhausted — stream is permanently offline.
                (format!(" ✗ {} OFFLINE", label), c.negative)
            } else {
                // Still on the initial connect attempt.
                (format!(" ⚠ {}", label), c.neutral)
            };
            spans.push(Span::styled(
                text,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }
    }

    let line = Line::from(spans);

    let paragraph = Paragraph::new(line)
        .block(Block::default().borders(Borders::ALL))
        .alignment(Alignment::Left);

    frame.render_widget(paragraph, area);
}

pub fn render_tabs(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.current_theme.colors();
    let titles = vec![
        "1:Account",
        "2:Watchlist",
        "3:Positions",
        "4:Orders",
        "5:History",
    ];
    let tabs = Tabs::new(titles)
        .select(app.active_tab.index())
        .highlight_style(
            Style::default()
                .fg(c.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        )
        .divider("|");
    frame.render_widget(tabs, area);
}

pub fn render_status(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.current_theme.colors();
    let panel_hints = match app.active_tab {
        Tab::Account => " p:Range  e:Equity chart  r:Refresh  T:Theme  A:About  ?:Help  q:Quit",
        Tab::Watchlist => {
            " j/k:Navigate  Enter:Detail  o:Order  a:Add  d:Remove  c:Copy  /:Search  T:Theme  A:About  ?:Help  q:Quit"
        }
        Tab::Positions => {
            " j/k:Navigate  Enter:Detail  o:Order  c:Copy  s:Sort  S:SortDir  T:Theme  A:About  ?:Help  q:Quit"
        }
        Tab::Orders => " j/k:Navigate  o:New  c:Cancel  f:Filter  F:ClearFilter  s:Sort  S:SortDir  1-3:Filter  T:Theme  A:About  ?:Help  q:Quit",
        Tab::History => {
            " j/k:Navigate  /:Symbol  d:Dates  F:ClearFilter  X:Export  c:Copy  r:Reload  T:Theme  ?:Help  q:Quit"
        }
    };

    let status = if app.current_status_text().is_empty() {
        panel_hints.to_string()
    } else {
        format!("  {}  │{}", app.current_status_text(), panel_hints)
    };

    let para = Paragraph::new(status).style(c.dim_style());
    frame.render_widget(para, area);
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, Terminal};

    use super::*;
    use crate::app::test_helpers::make_test_app;

    fn render_status_to_string(app: &App) -> String {
        let backend = TestBackend::new(120, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_status(frame, frame.area(), app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().width as usize)
            .map(|col| {
                buffer
                    .cell(ratatui::layout::Position {
                        x: col as u16,
                        y: 0,
                    })
                    .map(|c| c.symbol().to_string())
                    .unwrap_or_default()
            })
            .collect()
    }

    fn render_header_to_string(app: &App) -> String {
        let backend = TestBackend::new(120, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_header(frame, frame.area(), app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        let mut out = String::with_capacity(width * height);
        for row in 0..height {
            for col in 0..width {
                let sym = buffer
                    .cell(ratatui::layout::Position {
                        x: col as u16,
                        y: row as u16,
                    })
                    .map(|c| c.symbol().to_string())
                    .unwrap_or_default();
                out.push_str(&sym);
            }
        }
        out
    }

    #[test]
    fn status_bar_account_tab_shows_about_hint() {
        let mut app = make_test_app();
        app.active_tab = Tab::Account;
        let output = render_status_to_string(&app);
        assert!(
            output.contains("A:About"),
            "Account status bar should show A:About"
        );
    }

    #[test]
    fn status_bar_watchlist_tab_shows_about_hint() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        let output = render_status_to_string(&app);
        assert!(
            output.contains("A:About"),
            "Watchlist status bar should show A:About"
        );
    }

    #[test]
    fn status_bar_positions_tab_shows_about_hint() {
        let mut app = make_test_app();
        app.active_tab = Tab::Positions;
        let output = render_status_to_string(&app);
        assert!(
            output.contains("A:About"),
            "Positions status bar should show A:About"
        );
    }

    #[test]
    fn status_bar_orders_tab_shows_about_hint() {
        let mut app = make_test_app();
        app.active_tab = Tab::Orders;
        let output = render_status_to_string(&app);
        assert!(
            output.contains("A:About"),
            "Orders status bar should show A:About"
        );
    }

    #[test]
    fn header_shows_dry_run_badge_when_enabled() {
        let mut app = make_test_app();
        app.config.dry_run = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("[DRY-RUN]"),
            "header should show [DRY-RUN] badge when dry_run is true; got: {output:?}"
        );
    }

    #[test]
    fn header_hides_dry_run_badge_when_disabled() {
        let app = make_test_app(); // dry_run: false by default
        let output = render_header_to_string(&app);
        assert!(
            !output.contains("[DRY-RUN]"),
            "header must not show [DRY-RUN] badge when dry_run is false"
        );
    }

    #[test]
    fn status_bar_empty_queue_shows_only_hints() {
        let mut app = make_test_app();
        app.active_tab = Tab::Account;
        // queue starts empty → only hints should appear
        let output = render_status_to_string(&app);
        assert!(output.contains("q:Quit"), "should show hints");
        assert!(
            !output.contains("│"),
            "should not show separator when no status message"
        );
    }

    #[test]
    fn status_bar_with_queue_message_shows_message_and_separator() {
        use crate::app::StatusMessage;
        let mut app = make_test_app();
        app.active_tab = Tab::Account;
        app.push_status(StatusMessage::persistent("Refreshing…"));
        let output = render_status_to_string(&app);
        assert!(output.contains("Refreshing…"), "should show status message");
        assert!(
            output.contains("│"),
            "should show separator between message and hints"
        );
    }

    #[test]
    fn status_bar_shows_front_of_queue() {
        let mut app = make_test_app();
        app.push_transient_status("First");
        app.push_transient_status("Second");
        let output = render_status_to_string(&app);
        assert!(
            output.contains("First"),
            "should show first (front) message"
        );
        assert!(
            !output.contains("Second"),
            "should not show queued second message"
        );
    }

    #[test]
    fn header_shows_fetching_spinner_when_pending() {
        let mut app = make_test_app();
        app.pending_requests = 1;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("Fetching"),
            "header should show 'Fetching…' while requests are in-flight; got: {output:?}"
        );
    }

    #[test]
    fn header_time_is_eastern_whatever_the_machine_is_set_to() {
        let utc = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        assert_eq!(
            header_time(utc("2026-01-16T02:43:00Z")),
            "21:43:00 ET  2026-01-15"
        );
        assert_eq!(
            header_time(utc("2026-07-15T13:30:00Z")),
            "09:30:00 ET  2026-07-15"
        );
    }

    #[test]
    fn header_shows_updated_time_when_idle_with_last_updated() {
        let mut app = make_test_app();
        app.pending_requests = 0;
        app.last_updated = Some(chrono::Local::now());
        let output = render_header_to_string(&app);
        assert!(
            output.contains("Updated"),
            "header should show 'Updated HH:MM:SS' when idle with last_updated set; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_no_fetch_indicator_when_idle_and_no_last_updated() {
        let app = make_test_app();
        assert_eq!(app.pending_requests, 0);
        assert!(app.last_updated.is_none());
        let output = render_header_to_string(&app);
        assert!(
            !output.contains("Fetching"),
            "header must not show spinner when idle"
        );
        assert!(
            !output.contains("Updated"),
            "header must not show 'Updated' when last_updated is None"
        );
    }

    // ── Stream status indicators ──────────────────────────────────────────────

    #[test]
    fn header_shows_no_stream_indicator_when_both_connected() {
        let mut app = make_test_app();
        app.market_stream_ok = true;
        app.account_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            !output.contains("MARKET") && !output.contains("ACCOUNT") && !output.contains("STREAM"),
            "no stream indicator when both streams are connected; got: {output:?}"
        );
    }

    fn header_with_clock(is_open: bool, now: &str, next_open: &str) -> String {
        let mut app = make_test_app();
        app.clock = Some(crate::types::MarketClock {
            is_open,
            timestamp: now.into(),
            next_open: next_open.into(),
            next_close: "2026-05-13T20:00:00Z".into(),
        });
        render_header_to_string(&app)
    }

    #[test]
    fn header_shows_market_state_open() {
        let output = header_with_clock(true, "2026-05-12T15:00:00Z", "2026-05-13T13:30:00Z");
        assert!(output.contains("OPEN"), "got: {output:?}");
    }

    #[test]
    fn header_shows_market_state_pre_market() {
        let output = header_with_clock(false, "2026-05-13T11:30:00Z", "2026-05-13T13:30:00Z");
        assert!(output.contains("PRE-MARKET"), "got: {output:?}");
    }

    #[test]
    fn header_shows_market_state_after_hours() {
        let output = header_with_clock(false, "2026-05-12T21:00:00Z", "2026-05-13T13:30:00Z");
        assert!(output.contains("AFTER-HOURS"), "got: {output:?}");
    }

    #[test]
    fn header_shows_market_state_closed() {
        let output = header_with_clock(false, "2026-05-16T00:00:00Z", "2026-05-18T13:30:00Z");
        assert!(output.contains("CLOSED"), "got: {output:?}");
    }

    #[test]
    fn header_shows_market_initial_loading_indicator() {
        let mut app = make_test_app();
        // Initial state: not ok, not reconnecting, attempt=0
        app.market_stream_ok = false;
        app.market_stream_reconnecting = false;
        app.market_reconnect_attempt = 0;
        app.account_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("MARKET"),
            "header should show MARKET indicator during initial loading; got: {output:?}"
        );
        assert!(
            !output.contains("reconnecting"),
            "should not say reconnecting during initial load; got: {output:?}"
        );
        assert!(
            !output.contains("OFFLINE"),
            "should not say OFFLINE during initial load; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_market_reconnecting_indicator_with_attempt() {
        let mut app = make_test_app();
        app.market_stream_ok = false;
        app.market_stream_reconnecting = true;
        app.market_reconnect_attempt = 2;
        app.account_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("reconnecting"),
            "header should show reconnecting label; got: {output:?}"
        );
        assert!(
            output.contains('2'),
            "header should include attempt count; got: {output:?}"
        );
        assert!(
            !output.contains("OFFLINE"),
            "should not show OFFLINE while reconnecting; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_account_reconnecting_indicator_with_attempt() {
        let mut app = make_test_app();
        app.account_stream_ok = false;
        app.account_stream_reconnecting = true;
        app.account_reconnect_attempt = 3;
        app.market_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("reconnecting"),
            "header should show reconnecting label for account; got: {output:?}"
        );
        assert!(
            output.contains('3'),
            "header should include attempt count; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_market_offline_after_max_attempts() {
        let mut app = make_test_app();
        // Permanent offline: not ok, not reconnecting, but attempt > 0
        app.market_stream_ok = false;
        app.market_stream_reconnecting = false;
        app.market_reconnect_attempt = 5;
        app.account_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("OFFLINE"),
            "header should show OFFLINE after exhausting reconnect attempts; got: {output:?}"
        );
        assert!(
            !output.contains("reconnecting"),
            "should not show reconnecting when permanently offline; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_account_offline_after_max_attempts() {
        let mut app = make_test_app();
        app.account_stream_ok = false;
        app.account_stream_reconnecting = false;
        app.account_reconnect_attempt = 3;
        app.market_stream_ok = true;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("OFFLINE"),
            "header should show OFFLINE for account stream; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_both_streams_reconnecting_independently() {
        let mut app = make_test_app();
        app.market_stream_ok = false;
        app.market_stream_reconnecting = true;
        app.market_reconnect_attempt = 1;
        app.account_stream_ok = false;
        app.account_stream_reconnecting = true;
        app.account_reconnect_attempt = 2;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("MARKET"),
            "should show MARKET indicator; got: {output:?}"
        );
        assert!(
            output.contains("ACCOUNT"),
            "should show ACCOUNT indicator; got: {output:?}"
        );
        assert!(
            output.contains("reconnecting"),
            "should show reconnecting label; got: {output:?}"
        );
    }

    #[test]
    fn header_shows_both_streams_offline() {
        let mut app = make_test_app();
        app.market_stream_ok = false;
        app.market_stream_reconnecting = false;
        app.market_reconnect_attempt = 3;
        app.account_stream_ok = false;
        app.account_stream_reconnecting = false;
        app.account_reconnect_attempt = 3;
        let output = render_header_to_string(&app);
        assert!(
            output.contains("MARKET"),
            "should show MARKET OFFLINE; got: {output:?}"
        );
        assert!(
            output.contains("ACCOUNT"),
            "should show ACCOUNT OFFLINE; got: {output:?}"
        );
    }

    #[test]
    fn header_live_env_renders_live_label() {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let mut app = make_test_app();
        app.config = AlpacaConfig {
            base_url: "https://api.alpaca.markets/v2".into(),
            key: "k".into(),
            secret: "s".into(),
            env: AlpacaEnv::Live,
            dry_run: false,
            data_feed: Default::default(),
        };
        let output = render_header_to_string(&app);
        assert!(
            output.contains("LIVE"),
            "expected LIVE label in header; got: {output:?}"
        );
    }

    #[test]
    fn render_tabs_includes_tab_labels() {
        let backend = TestBackend::new(80, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        let app = make_test_app();
        terminal
            .draw(|frame| render_tabs(frame, frame.area(), &app))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let output: String = (0..buf.area.width)
            .map(|col| buf[(col, 0)].symbol().to_string())
            .collect();
        assert!(
            output.contains("Account"),
            "render_tabs should include tab labels; got: {output:?}"
        );
    }

    fn clock_in(is_open: bool, secs: i64) -> crate::types::MarketClock {
        let target = (Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339();
        crate::types::MarketClock {
            is_open,
            timestamp: Utc::now().to_rfc3339(),
            next_open: target.clone(),
            next_close: target,
        }
    }

    #[test]
    fn header_open_shows_filled_glyph_and_closes_in() {
        let mut app = make_test_app();
        app.clock = Some(clock_in(true, 2 * 3600 + 30 * 60));
        let output = render_header_to_string(&app);
        assert!(output.contains("● OPEN"), "got: {output:?}");
        assert!(output.contains("closes in 2h"), "got: {output:?}");
    }

    #[test]
    fn header_closed_shows_hollow_glyph_and_opens_in() {
        let mut app = make_test_app();
        let mut clock = clock_in(false, 40 * 3600);
        // A Saturday, so the state does not depend on when the test runs.
        clock.timestamp = "2000-01-01T12:00:00-05:00".into();
        app.clock = Some(clock);
        let output = render_header_to_string(&app);
        assert!(output.contains("○ CLOSED"), "got: {output:?}");
        assert!(output.contains("opens in 1d"), "got: {output:?}");
    }

    #[test]
    fn header_without_clock_shows_dash_and_no_countdown() {
        let app = make_test_app();
        let output = render_header_to_string(&app);
        assert!(output.contains("○ —"), "got: {output:?}");
        assert!(!output.contains(" in "), "got: {output:?}");
    }
}
