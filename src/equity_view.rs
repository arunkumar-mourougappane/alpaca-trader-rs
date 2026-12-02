//! State and statistics for the full-size equity chart (`e` on the Account tab).
use chrono::{DateTime, TimeZone};

/// Time span shown by the equity chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChartRange {
    /// Current trading day.
    #[default]
    OneDay,
    /// Past week.
    OneWeek,
    /// Past month.
    OneMonth,
    /// Past three months.
    ThreeMonths,
    /// Past year.
    OneYear,
}

impl ChartRange {
    /// Every range, shortest first.
    pub const ALL: [ChartRange; 5] = [
        Self::OneDay,
        Self::OneWeek,
        Self::OneMonth,
        Self::ThreeMonths,
        Self::OneYear,
    ];

    /// Short label for the range selector.
    pub fn label(self) -> &'static str {
        match self {
            Self::OneDay => "1D",
            Self::OneWeek => "1W",
            Self::OneMonth => "1M",
            Self::ThreeMonths => "3M",
            Self::OneYear => "1Y",
        }
    }

    /// `(period, timeframe)` for `GET /account/portfolio/history`.
    ///
    /// Alpaca spells a year `1A`, and only accepts the `1D` timeframe beyond 30
    /// days, which is why every range from a month up uses it.
    pub fn api_params(self) -> (&'static str, &'static str) {
        match self {
            Self::OneDay => ("1D", "5Min"),
            Self::OneWeek => ("1W", "1H"),
            Self::OneMonth => ("1M", "1D"),
            Self::ThreeMonths => ("3M", "1D"),
            Self::OneYear => ("1A", "1D"),
        }
    }

    /// The next longer range, or `None` at the longest.
    pub fn longer(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    /// The next shorter range, or `None` at the shortest.
    pub fn shorter(self) -> Option<Self> {
        self.index().checked_sub(1).map(|i| Self::ALL[i])
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|r| *r == self)
            .expect("ALL lists every range")
    }
}

/// Summary of one equity series.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EquityStats {
    /// First value present.
    pub first: f64,
    /// Last value present.
    pub last: f64,
    /// Highest value and its index in the series.
    pub high: (usize, f64),
    /// Lowest value and its index in the series.
    pub low: (usize, f64),
    /// Number of points that were not `None`.
    pub points: usize,
}

impl EquityStats {
    /// Dollar change from the first to the last value.
    pub fn change(&self) -> f64 {
        self.last - self.first
    }

    /// Percentage change from the first to the last value; `None` when the
    /// series starts at zero, where a percentage is meaningless.
    pub fn change_pct(&self) -> Option<f64> {
        (self.first.abs() > f64::EPSILON).then(|| self.change() / self.first * 100.0)
    }
}

/// Summarise `equity`, ignoring `None` (market closed) and non-finite points.
/// Returns `None` when no point is usable. Ties keep the earliest index.
pub fn stats(equity: &[Option<f64>]) -> Option<EquityStats> {
    let mut valid = equity
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.filter(|v| v.is_finite()).map(|v| (i, v)));
    let (i0, first) = valid.next()?;
    let mut out = EquityStats {
        first,
        last: first,
        high: (i0, first),
        low: (i0, first),
        points: 1,
    };
    for (i, v) in valid {
        out.last = v;
        out.points += 1;
        if v > out.high.1 {
            out.high = (i, v);
        }
        if v < out.low.1 {
            out.low = (i, v);
        }
    }
    Some(out)
}

/// `(index, value)` chart points, skipping `None` so a closed-market gap is
/// bridged by the line instead of dropping to zero. The index is the position
/// in the full series, so spacing along the x axis stays true to time.
pub fn points(equity: &[Option<f64>]) -> Vec<(f64, f64)> {
    equity
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.filter(|v| v.is_finite()).map(|v| (i as f64, v)))
        .collect()
}

/// `$12,345.67`, or `-$12,345.67` for a negative amount.
pub fn format_money(v: f64) -> String {
    let neg = v < 0.0 && format!("{:.2}", v.abs()) != "0.00";
    let fixed = format!("{:.2}", v.abs());
    let (whole, frac) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let mut grouped = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{}${grouped}.{frac}", if neg { "-" } else { "" })
}

/// `+$1,234.56`, `-$1,234.56`; a change that rounds to zero is `+$0.00`.
pub fn format_signed_money(v: f64) -> String {
    let m = format_money(v);
    if m.starts_with('-') {
        m
    } else {
        format!("+{m}")
    }
}

/// `+1.23%` / `-1.23%`.
pub fn format_signed_pct(p: f64) -> String {
    let p = if p.abs() < 0.005 { 0.0 } else { p };
    format!("{p:+.2}%")
}

/// X-axis label for a unix timestamp in `tz`: the time of day for a one-day
/// range, the date otherwise (with the year for a one-year range).
pub fn format_axis_time<Tz: TimeZone>(ts: i64, range: ChartRange, tz: &Tz) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let t = DateTime::from_timestamp(ts, 0)?.with_timezone(tz);
    Some(
        match range {
            ChartRange::OneDay => t.format("%H:%M"),
            ChartRange::OneYear => t.format("%b %d %Y"),
            _ => t.format("%b %d"),
        }
        .to_string(),
    )
}

/// The equity chart's data and load state.
#[derive(Debug, Default)]
pub struct EquityView {
    /// Range being shown or loaded.
    pub range: ChartRange,
    /// The series for `loaded_for`, one value per bucket.
    pub equity: Vec<Option<f64>>,
    /// Unix timestamps matching `equity`; may be empty.
    pub timestamps: Vec<i64>,
    /// The range `equity` belongs to, `None` before the first load.
    pub loaded_for: Option<ChartRange>,
    /// `true` while a request is in flight.
    pub loading: bool,
    /// Why the last request failed.
    pub error: Option<String>,
}

impl EquityView {
    /// Switch to `range`: the old series is dropped (it would be mislabelled)
    /// and the caller should request the new one.
    pub fn select(&mut self, range: ChartRange) {
        self.range = range;
        self.equity.clear();
        self.timestamps.clear();
        self.loaded_for = None;
        self.error = None;
    }

    /// Accept a reply for `period`. A reply for a range the user has since
    /// left is dropped. Returns `true` when it was accepted.
    pub fn accept(&mut self, period: &str, equity: Vec<Option<f64>>, timestamps: Vec<i64>) -> bool {
        if period != self.range.api_params().0 {
            return false;
        }
        self.equity = equity;
        self.timestamps = timestamps;
        self.loaded_for = Some(self.range);
        self.loading = false;
        self.error = None;
        true
    }

    /// Record a failure for `period`, ignoring one for a range already left.
    pub fn fail(&mut self, period: &str, message: String) -> bool {
        if period != self.range.api_params().0 {
            return false;
        }
        self.loading = false;
        self.error = Some(message);
        true
    }

    /// Statistics of the loaded series.
    pub fn stats(&self) -> Option<EquityStats> {
        stats(&self.equity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn series(v: &[Option<f64>]) -> Vec<Option<f64>> {
        v.to_vec()
    }

    // ── ranges ───────────────────────────────────────────────────────────────

    #[test]
    fn ranges_are_ordered_shortest_first_with_labels() {
        let labels: Vec<_> = ChartRange::ALL.iter().map(|r| r.label()).collect();
        assert_eq!(labels, ["1D", "1W", "1M", "3M", "1Y"]);
    }

    #[test]
    fn each_range_asks_for_the_matching_period_and_timeframe() {
        assert_eq!(ChartRange::OneDay.api_params(), ("1D", "5Min"));
        assert_eq!(ChartRange::OneWeek.api_params(), ("1W", "1H"));
        assert_eq!(ChartRange::OneMonth.api_params(), ("1M", "1D"));
        assert_eq!(ChartRange::ThreeMonths.api_params(), ("3M", "1D"));
        // Alpaca writes a year as 1A.
        assert_eq!(ChartRange::OneYear.api_params(), ("1A", "1D"));
    }

    #[test]
    fn every_range_has_its_own_period() {
        let mut periods: Vec<_> = ChartRange::ALL.iter().map(|r| r.api_params().0).collect();
        periods.sort_unstable();
        periods.dedup();
        assert_eq!(periods.len(), 5, "periods identify replies, so must differ");
    }

    #[test]
    fn longer_and_shorter_walk_the_list_and_stop_at_the_ends() {
        assert_eq!(ChartRange::OneDay.longer(), Some(ChartRange::OneWeek));
        assert_eq!(ChartRange::ThreeMonths.longer(), Some(ChartRange::OneYear));
        assert_eq!(ChartRange::OneYear.longer(), None);
        assert_eq!(ChartRange::OneYear.shorter(), Some(ChartRange::ThreeMonths));
        assert_eq!(ChartRange::OneWeek.shorter(), Some(ChartRange::OneDay));
        assert_eq!(ChartRange::OneDay.shorter(), None);
    }

    // ── stats ────────────────────────────────────────────────────────────────

    #[test]
    fn empty_and_all_none_series_have_no_stats() {
        assert_eq!(stats(&[]), None);
        assert_eq!(stats(&[None, None]), None);
        assert_eq!(stats(&[Some(f64::NAN), Some(f64::INFINITY)]), None);
    }

    #[test]
    fn stats_report_first_last_high_low_and_their_positions() {
        let s = stats(&series(&[
            Some(100.0),
            Some(120.0),
            Some(90.0),
            Some(110.0),
        ]))
        .unwrap();
        assert_eq!((s.first, s.last), (100.0, 110.0));
        assert_eq!(s.high, (1, 120.0));
        assert_eq!(s.low, (2, 90.0));
        assert_eq!(s.points, 4);
        assert_eq!(s.change(), 10.0);
        assert!((s.change_pct().unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn none_points_are_skipped_but_indices_stay_true() {
        let s = stats(&series(&[
            None,
            Some(100.0),
            None,
            Some(80.0),
            Some(105.0),
            None,
        ]))
        .unwrap();
        assert_eq!((s.first, s.last), (100.0, 105.0));
        assert_eq!(s.low, (3, 80.0));
        assert_eq!(s.high, (4, 105.0));
        assert_eq!(s.points, 3);
    }

    #[test]
    fn a_single_point_is_its_own_everything() {
        let s = stats(&[Some(50.0)]).unwrap();
        assert_eq!(
            (s.first, s.last, s.high, s.low),
            (50.0, 50.0, (0, 50.0), (0, 50.0))
        );
        assert_eq!(s.change(), 0.0);
        assert_eq!(s.change_pct(), Some(0.0));
    }

    #[test]
    fn ties_keep_the_earliest_high_and_low() {
        let s = stats(&series(&[Some(10.0), Some(20.0), Some(20.0), Some(10.0)])).unwrap();
        assert_eq!(s.high.0, 1);
        assert_eq!(s.low.0, 0);
    }

    #[test]
    fn a_falling_series_has_a_negative_change() {
        let s = stats(&series(&[Some(200.0), Some(150.0)])).unwrap();
        assert_eq!(s.change(), -50.0);
        assert!((s.change_pct().unwrap() + 25.0).abs() < 1e-9);
    }

    #[test]
    fn a_series_starting_at_zero_has_no_percentage() {
        let s = stats(&series(&[Some(0.0), Some(10.0)])).unwrap();
        assert_eq!(s.change(), 10.0);
        assert_eq!(s.change_pct(), None);
    }

    // ── points ───────────────────────────────────────────────────────────────

    #[test]
    fn points_skip_none_and_keep_the_original_index() {
        let p = points(&series(&[Some(1.0), None, Some(3.0), Some(f64::NAN)]));
        assert_eq!(p, vec![(0.0, 1.0), (2.0, 3.0)]);
        assert!(points(&[]).is_empty());
        assert!(points(&[None]).is_empty());
    }

    // ── formatting ───────────────────────────────────────────────────────────

    #[test]
    fn money_has_thousands_separators_and_cents() {
        assert_eq!(format_money(0.0), "$0.00");
        assert_eq!(format_money(5.5), "$5.50");
        assert_eq!(format_money(999.999), "$1,000.00");
        assert_eq!(format_money(1234.5), "$1,234.50");
        assert_eq!(format_money(1_234_567.891), "$1,234,567.89");
        assert_eq!(format_money(100_000.0), "$100,000.00");
        assert_eq!(format_money(-1234.5), "-$1,234.50");
    }

    #[test]
    fn money_that_rounds_to_zero_has_no_minus_sign() {
        assert_eq!(format_money(-0.004), "$0.00");
    }

    #[test]
    fn signed_money_always_carries_a_sign() {
        assert_eq!(format_signed_money(12.5), "+$12.50");
        assert_eq!(format_signed_money(-12.5), "-$12.50");
        assert_eq!(format_signed_money(0.0), "+$0.00");
        assert_eq!(format_signed_money(-0.001), "+$0.00");
    }

    #[test]
    fn percentages_carry_a_sign_and_never_show_negative_zero() {
        assert_eq!(format_signed_pct(1.234), "+1.23%");
        assert_eq!(format_signed_pct(-1.234), "-1.23%");
        assert_eq!(format_signed_pct(0.0), "+0.00%");
        assert_eq!(format_signed_pct(-0.001), "+0.00%");
    }

    #[test]
    fn axis_times_follow_the_range() {
        // 2023-11-14 22:13:20 UTC
        let ts = 1_700_000_000;
        assert_eq!(
            format_axis_time(ts, ChartRange::OneDay, &Utc).unwrap(),
            "22:13"
        );
        assert_eq!(
            format_axis_time(ts, ChartRange::OneWeek, &Utc).unwrap(),
            "Nov 14"
        );
        assert_eq!(
            format_axis_time(ts, ChartRange::ThreeMonths, &Utc).unwrap(),
            "Nov 14"
        );
        assert_eq!(
            format_axis_time(ts, ChartRange::OneYear, &Utc).unwrap(),
            "Nov 14 2023"
        );
    }

    #[test]
    fn axis_times_use_the_given_zone() {
        let ts = 1_700_000_000;
        let est = chrono::FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(
            format_axis_time(ts, ChartRange::OneDay, &est).unwrap(),
            "17:13"
        );
    }

    #[test]
    fn an_out_of_range_timestamp_has_no_label() {
        assert_eq!(format_axis_time(i64::MAX, ChartRange::OneDay, &Utc), None);
    }

    // ── view state ───────────────────────────────────────────────────────────

    #[test]
    fn a_new_view_is_one_day_and_empty() {
        let v = EquityView::default();
        assert_eq!(v.range, ChartRange::OneDay);
        assert!(v.equity.is_empty() && v.loaded_for.is_none() && !v.loading);
        assert_eq!(v.stats(), None);
    }

    #[test]
    fn a_reply_for_the_current_range_is_kept() {
        let mut v = EquityView {
            loading: true,
            ..Default::default()
        };
        assert!(v.accept(
            "1D",
            series(&[Some(1.0), None, Some(3.0)]),
            vec![10, 20, 30]
        ));
        assert_eq!(v.loaded_for, Some(ChartRange::OneDay));
        assert!(!v.loading && v.error.is_none());
        assert_eq!(v.equity.len(), 3);
        assert_eq!(v.timestamps, vec![10, 20, 30]);
        assert_eq!(v.stats().unwrap().last, 3.0);
    }

    #[test]
    fn a_late_reply_for_a_range_already_left_is_dropped() {
        let mut v = EquityView::default();
        v.select(ChartRange::OneMonth);
        v.loading = true;
        assert!(!v.accept("1D", series(&[Some(1.0)]), vec![]));
        assert!(v.equity.is_empty());
        assert!(v.loading, "still waiting for the 1M reply");
        assert!(v.accept("1M", series(&[Some(2.0)]), vec![]));
    }

    #[test]
    fn selecting_a_range_discards_the_old_series_and_error() {
        let mut v = EquityView::default();
        v.accept("1D", series(&[Some(1.0)]), vec![1]);
        v.error = Some("old".into());
        v.select(ChartRange::OneYear);
        assert_eq!(v.range, ChartRange::OneYear);
        assert!(v.equity.is_empty() && v.timestamps.is_empty());
        assert_eq!(v.loaded_for, None);
        assert_eq!(v.error, None);
    }

    #[test]
    fn a_failure_for_the_current_range_is_recorded_and_a_stale_one_ignored() {
        let mut v = EquityView {
            loading: true,
            ..Default::default()
        };
        assert!(!v.fail("1A", "late".into()));
        assert!(v.loading && v.error.is_none());
        assert!(v.fail("1D", "boom".into()));
        assert!(!v.loading);
        assert_eq!(v.error.as_deref(), Some("boom"));
    }

    #[test]
    fn a_later_success_clears_an_earlier_error() {
        let mut v = EquityView::default();
        v.fail("1D", "boom".into());
        v.accept("1D", series(&[Some(1.0)]), vec![]);
        assert_eq!(v.error, None);
    }
}
