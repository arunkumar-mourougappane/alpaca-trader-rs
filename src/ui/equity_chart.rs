//! Full-size equity curve, opened with `e` on the Account tab.
use crate::ui::formatting::eastern;
use chrono::DateTime;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, BorderType, Borders, Chart, Clear, Dataset, GraphType, Paragraph},
    Frame,
};

use crate::app::App;
use crate::equity_view::{
    self, format_axis_time, format_money, format_signed_money, format_signed_pct, ChartRange,
    EquityStats,
};
use crate::ui::{charts, popup_area};

/// The range selector: `1D  1W  [1M]  3M  1Y`, with the active one highlighted.
fn range_bar(selected: ChartRange, app: &App) -> Line<'static> {
    let c = app.current_theme.colors();
    let mut spans = vec![Span::styled(" Range  ", c.dim_style())];
    for range in ChartRange::ALL {
        let style = if range == selected {
            Style::default()
                .fg(c.accent)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            c.dim_style()
        };
        spans.push(Span::styled(format!(" {} ", range.label()), style));
        spans.push(Span::raw(" "));
    }
    Line::from(spans)
}

/// Period return, high, low and latest value.
fn stats_line(stats: &EquityStats, app: &App) -> Line<'static> {
    let c = app.current_theme.colors();
    let change = stats.change();
    let change_style = if change < 0.0 {
        c.negative_style()
    } else {
        c.positive_style()
    };
    let pct = stats
        .change_pct()
        .map(format_signed_pct)
        .unwrap_or_else(|| "n/a".into());
    Line::from(vec![
        Span::styled(" Return ", c.dim_style()),
        Span::styled(
            format!("{} ({pct})", format_signed_money(change)),
            change_style.add_modifier(Modifier::BOLD),
        ),
        Span::styled("   High ", c.dim_style()),
        Span::styled(format_money(stats.high.1), c.positive_style()),
        Span::styled("   Low ", c.dim_style()),
        Span::styled(format_money(stats.low.1), c.negative_style()),
        Span::styled("   Latest ", c.dim_style()),
        Span::styled(format_money(stats.last), c.bold_style()),
    ])
}

/// X-axis end labels from the series' timestamps, falling back to words when
/// the API sent none.
fn x_labels(app: &App) -> [String; 2] {
    let view = &app.equity_view;
    let label = |ts: Option<&i64>| {
        ts.and_then(|&ts| {
            let zone = eastern(DateTime::from_timestamp(ts, 0)?).timezone();
            format_axis_time(ts, view.range, &zone)
        })
    };
    [
        label(view.timestamps.first()).unwrap_or_else(|| "start".into()),
        label(view.timestamps.last()).unwrap_or_else(|| "now".into()),
    ]
}

fn render_message(frame: &mut Frame, area: Rect, text: &str, style: Style) {
    frame.render_widget(Paragraph::new(format!("  {text}")).style(style), area);
}

fn render_chart(frame: &mut Frame, area: Rect, stats: &EquityStats, app: &App) {
    let c = app.current_theme.colors();
    let view = &app.equity_view;
    let data = equity_view::points(&view.equity);
    let [y_min, y_max] = charts::y_bounds(&data);
    let x_max = (view.equity.len().saturating_sub(1)).max(1) as f64;

    let high = [(stats.high.0 as f64, stats.high.1)];
    let low = [(stats.low.0 as f64, stats.low.1)];
    let datasets = vec![
        Dataset::default()
            .marker(app.prefs.ui.chart_marker.to_ratatui())
            .graph_type(GraphType::Line)
            .style(Style::default().fg(charts::trend_color(&data, &c)))
            .data(&data),
        // Drawn after the line so the markers sit on top of it.
        Dataset::default()
            .marker(Marker::Dot)
            .graph_type(GraphType::Scatter)
            .style(Style::default().fg(c.positive).add_modifier(Modifier::BOLD))
            .data(&high),
        Dataset::default()
            .marker(Marker::Dot)
            .graph_type(GraphType::Scatter)
            .style(Style::default().fg(c.negative).add_modifier(Modifier::BOLD))
            .data(&low),
    ];

    let [x_start, x_end] = x_labels(app);
    let chart = Chart::new(datasets)
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .labels([x_start, x_end]),
        )
        .y_axis(
            Axis::default()
                .bounds([y_min, y_max])
                .labels([format_money(y_min), format_money(y_max)]),
        );
    frame.render_widget(chart, area);
}

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.current_theme.colors();
    let popup = popup_area(area, 92, 90);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(" Equity Curve ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // range selector
            Constraint::Length(1), // return / high / low
            Constraint::Length(1), // blank
            Constraint::Min(1),    // chart or message
            Constraint::Length(1), // hint
        ])
        .split(inner);

    let view = &app.equity_view;
    frame.render_widget(Paragraph::new(range_bar(view.range, app)), rows[0]);

    if view.loaded_for.is_none() {
        match &view.error {
            Some(e) => render_message(
                frame,
                rows[3],
                &format!("Could not load equity history: {e}  (r to retry)"),
                c.negative_style(),
            ),
            None => render_message(frame, rows[3], "Loading equity history…", c.dim_style()),
        }
    } else if let Some(stats) = view.stats() {
        frame.render_widget(Paragraph::new(stats_line(&stats, app)), rows[1]);
        render_chart(frame, rows[3], &stats, app);
    } else {
        render_message(
            frame,
            rows[3],
            "No equity history for this range.",
            c.dim_style(),
        );
    }

    frame.render_widget(
        Paragraph::new("  ←/→ h/l </>: range   r: reload   Esc: close").style(c.dim_style()),
        rows[4],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_helpers::make_test_app;
    use crate::app::Modal;
    use crate::prefs::ChartMarker;
    use crate::ui::test_helpers::render_to_string;

    fn draw(app: &App) -> String {
        render_to_string(120, 32, |f| render(f, f.area(), app))
    }

    /// 2023-07-10 and 2023-07-11 (UTC), clear of any year boundary in any zone.
    const T0: i64 = 1_689_000_000;

    fn loaded(range: ChartRange, equity: &[Option<f64>]) -> App {
        let mut app = make_test_app();
        app.modal = Some(Modal::EquityChart);
        app.equity_view.select(range);
        let n = equity.len() as i64;
        let ts: Vec<i64> = (0..n).map(|i| T0 + i * 86_400).collect();
        app.equity_view
            .accept(range.api_params().0, equity.to_vec(), ts);
        app
    }

    fn rising() -> Vec<Option<f64>> {
        vec![
            Some(10_000.0),
            Some(10_400.0),
            Some(9_900.0),
            Some(10_500.0),
        ]
    }

    // ── states ───────────────────────────────────────────────────────────────

    #[test]
    fn before_any_data_it_says_it_is_loading() {
        let mut app = make_test_app();
        app.equity_view.loading = true;
        let out = draw(&app);
        assert!(out.contains("Loading equity history"), "{out}");
        assert!(out.contains("Equity Curve"), "{out}");
    }

    #[test]
    fn a_failure_shows_the_reason_and_how_to_retry() {
        let mut app = make_test_app();
        app.equity_view
            .fail("1D", "GET /account/portfolio/history was rejected".into());
        let out = draw(&app);
        assert!(out.contains("Could not load equity history"), "{out}");
        assert!(out.contains("rejected"), "{out}");
        assert!(out.contains("r to retry"), "{out}");
    }

    #[test]
    fn an_empty_series_says_there_is_no_history() {
        let app = loaded(ChartRange::OneMonth, &[]);
        let out = draw(&app);
        assert!(out.contains("No equity history for this range"), "{out}");
        assert!(!out.contains("Return"), "{out}");
    }

    #[test]
    fn a_series_of_only_none_points_is_the_same_as_empty() {
        let app = loaded(ChartRange::OneWeek, &[None, None, None]);
        assert!(draw(&app).contains("No equity history for this range"));
    }

    // ── content ──────────────────────────────────────────────────────────────

    #[test]
    fn it_shows_the_period_return_in_dollars_and_percent() {
        let app = loaded(ChartRange::OneMonth, &rising());
        let out = draw(&app);
        // 10,000 -> 10,500
        assert!(out.contains("Return +$500.00 (+5.00%)"), "{out}");
    }

    #[test]
    fn a_losing_period_is_signed_negative() {
        let app = loaded(ChartRange::OneMonth, &[Some(10_000.0), Some(9_000.0)]);
        let out = draw(&app);
        assert!(out.contains("Return -$1,000.00 (-10.00%)"), "{out}");
    }

    #[test]
    fn it_shows_the_high_low_and_latest_values() {
        let app = loaded(ChartRange::OneMonth, &rising());
        let out = draw(&app);
        assert!(out.contains("High $10,500.00"), "{out}");
        assert!(out.contains("Low $9,900.00"), "{out}");
        assert!(out.contains("Latest $10,500.00"), "{out}");
    }

    #[test]
    fn a_series_starting_at_zero_shows_no_percentage() {
        let app = loaded(ChartRange::OneMonth, &[Some(0.0), Some(100.0)]);
        let out = draw(&app);
        assert!(out.contains("+$100.00 (n/a)"), "{out}");
    }

    #[test]
    fn none_points_are_skipped_without_breaking_the_stats() {
        let app = loaded(
            ChartRange::OneWeek,
            &[None, Some(100.0), None, Some(110.0), None],
        );
        let out = draw(&app);
        assert!(out.contains("Return +$10.00 (+10.00%)"), "{out}");
    }

    #[test]
    fn a_single_point_draws_without_panicking() {
        let app = loaded(ChartRange::OneDay, &[Some(5_000.0)]);
        let out = draw(&app);
        assert!(out.contains("Return +$0.00 (+0.00%)"), "{out}");
    }

    #[test]
    fn a_flat_series_draws_without_panicking() {
        let app = loaded(ChartRange::OneDay, &[Some(5.0), Some(5.0), Some(5.0)]);
        assert!(draw(&app).contains("Return +$0.00"));
    }

    #[test]
    fn the_y_axis_is_labelled_with_the_value_bounds() {
        let app = loaded(ChartRange::OneMonth, &rising());
        let out = draw(&app);
        // The axis is padded slightly beyond 9,900 and 10,500.
        assert!(out.contains("$9,890"), "{out}");
        assert!(out.contains("$10,510"), "{out}");
    }

    // ── range selector and axis ──────────────────────────────────────────────

    #[test]
    fn every_range_is_listed_in_the_selector() {
        let out = draw(&loaded(ChartRange::ThreeMonths, &rising()));
        for label in ["1D", "1W", "1M", "3M", "1Y"] {
            assert!(out.contains(label), "missing {label}:\n{out}");
        }
    }

    #[test]
    fn the_x_axis_shows_the_dates_of_the_first_and_last_point() {
        let out = draw(&loaded(ChartRange::OneMonth, &rising()));
        assert!(out.contains("Jul 10"), "{out}");
        assert!(out.contains("Jul 13"), "{out}");
    }

    #[test]
    fn a_one_year_axis_includes_the_year() {
        let out = draw(&loaded(ChartRange::OneYear, &rising()));
        assert!(out.contains("Jul 10 2023"), "{out}");
    }

    #[test]
    fn without_timestamps_the_axis_falls_back_to_words() {
        let mut app = loaded(ChartRange::OneMonth, &rising());
        app.equity_view.timestamps.clear();
        let out = draw(&app);
        assert!(out.contains("start"), "{out}");
        assert!(out.contains("now"), "{out}");
    }

    // ── markers ──────────────────────────────────────────────────────────────

    #[test]
    fn high_and_low_are_marked_on_the_curve() {
        let mut app = loaded(ChartRange::OneMonth, &rising());
        app.prefs.ui.chart_marker = ChartMarker::Block;
        let out = draw(&app);
        assert!(out.contains('•'), "no high/low dots:\n{out}");
    }

    #[test]
    fn the_curve_honours_the_chart_marker_preference() {
        let mut braille = loaded(ChartRange::OneMonth, &rising());
        braille.prefs.ui.chart_marker = ChartMarker::Braille;
        let mut block = loaded(ChartRange::OneMonth, &rising());
        block.prefs.ui.chart_marker = ChartMarker::Block;
        let (b, k) = (draw(&braille), draw(&block));
        assert_ne!(b, k, "the marker setting must change how the line is drawn");
        assert!(k.contains('█'), "block marker draws solid cells:\n{k}");
    }

    // ── robustness ───────────────────────────────────────────────────────────

    #[test]
    fn a_tiny_terminal_does_not_panic() {
        let app = loaded(ChartRange::OneMonth, &rising());
        render_to_string(20, 6, |f| render(f, f.area(), &app));
        render_to_string(4, 2, |f| render(f, f.area(), &app));
        let empty = make_test_app();
        render_to_string(20, 6, |f| render(f, f.area(), &empty));
    }

    #[test]
    fn a_series_with_non_finite_values_does_not_panic() {
        let app = loaded(
            ChartRange::OneMonth,
            &[Some(1.0), Some(f64::NAN), Some(f64::INFINITY), Some(2.0)],
        );
        let out = draw(&app);
        assert!(out.contains("Return +$1.00"), "{out}");
    }
}
