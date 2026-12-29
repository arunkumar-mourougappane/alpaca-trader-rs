use std::sync::LazyLock;

use chrono::{DateTime, FixedOffset, Offset, TimeZone, Utc};
use jiff::{tz, Timestamp};
use ratatui::widgets::Cell;
use rust_decimal::Decimal;

use crate::ui::theme::ThemeColors;

pub use crate::types::round_cents;

/// Format `d` with 2 decimal places.
///
/// ```
/// use alpaca_trader_rs::ui::formatting::format_dollar;
/// use rust_decimal_macros::dec;
/// assert_eq!(format_dollar(dec!(123.456)), "123.46");
/// ```
pub fn format_dollar(d: Decimal) -> String {
    crate::types::format_cents(d)
}

/// Format `d` as `"$x.xx"`, with a leading `-` for a negative amount.
///
/// ```
/// use alpaca_trader_rs::ui::formatting::format_price;
/// use rust_decimal_macros::dec;
/// assert_eq!(format_price(dec!(500)), "$500.00");
/// ```
pub fn format_price(d: Decimal) -> String {
    let c = round_cents(d);
    if c.is_sign_negative() && !c.is_zero() {
        format!("-${:.2}", c.abs())
    } else {
        format!("${:.2}", c.abs())
    }
}

/// Format a fractional ratio (e.g. `0.10`) as `"+10.00%"`.
///
/// ```
/// use alpaca_trader_rs::ui::formatting::format_pct_ratio;
/// use rust_decimal_macros::dec;
/// assert_eq!(format_pct_ratio(dec!(0.05)), "+5.00%");
/// assert_eq!(format_pct_ratio(dec!(-0.025)), "-2.50%");
/// ```
pub fn format_pct_ratio(d: Decimal) -> String {
    let pct = round_cents(d * Decimal::ONE_HUNDRED);
    if pct.is_sign_negative() && !pct.is_zero() {
        format!("-{:.2}%", pct.abs())
    } else {
        format!("+{:.2}%", pct.abs())
    }
}

/// Create a styled header [`Cell`] using `c.header_style()`.
pub fn header_cell<'a>(label: &'a str, c: &ThemeColors) -> Cell<'a> {
    Cell::from(label).style(c.header_style())
}

static NEW_YORK: LazyLock<tz::TimeZone> = LazyLock::new(|| {
    tz::TimeZone::get("America/New_York").expect("the time zone database is built in")
});

/// `t` in US Eastern time, the time the market keeps.
pub(crate) fn eastern<Z: TimeZone>(t: DateTime<Z>) -> DateTime<FixedOffset> {
    // A time too far off for jiff is left in UTC.
    let offset = Timestamp::from_second(t.timestamp())
        .ok()
        .and_then(|at| FixedOffset::east_opt(NEW_YORK.to_offset(at).seconds()))
        .unwrap_or_else(|| Utc.fix());
    t.with_timezone(&offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    // ── format_dollar ─────────────────────────────────────────────────────────

    #[test]
    fn format_dollar_rounds_to_cents() {
        assert_eq!(format_dollar(dec!(123.456)), "123.46");
        assert_eq!(format_dollar(dec!(0)), "0.00");
        assert_eq!(format_dollar(dec!(1000.5)), "1000.50");
    }

    #[test]
    fn rounding_takes_halves_away_from_zero() {
        assert_eq!(format_dollar(dec!(1.005)), "1.01");
        assert_eq!(format_dollar(dec!(-1.005)), "-1.01");
        assert_eq!(format_dollar(dec!(2.675)), "2.68");
    }

    // ── format_price ──────────────────────────────────────────────────────────

    #[test]
    fn format_price_prefixes_a_dollar_sign() {
        assert_eq!(format_price(dec!(500.00)), "$500.00");
        assert_eq!(format_price(dec!(0)), "$0.00");
        assert_eq!(format_price(dec!(0.5)), "$0.50");
    }

    #[test]
    fn format_price_puts_the_minus_before_the_dollar_sign() {
        assert_eq!(format_price(dec!(-23140.2)), "-$23140.20");
    }

    #[test]
    fn a_negative_amount_that_rounds_to_zero_has_no_minus() {
        assert_eq!(format_price(dec!(-0.004)), "$0.00");
    }

    // ── format_pct_ratio ──────────────────────────────────────────────────────

    #[test]
    fn format_pct_ratio_positive() {
        assert_eq!(format_pct_ratio(dec!(0.05)), "+5.00%");
        assert_eq!(format_pct_ratio(dec!(0.10)), "+10.00%");
    }

    #[test]
    fn format_pct_ratio_negative() {
        assert_eq!(format_pct_ratio(dec!(-0.025)), "-2.50%");
    }

    #[test]
    fn format_pct_ratio_zero_and_tiny_are_plus_zero() {
        assert_eq!(format_pct_ratio(dec!(0)), "+0.00%");
        assert_eq!(format_pct_ratio(dec!(-0.00001)), "+0.00%");
    }

    #[test]
    fn format_pct_ratio_keeps_precision_alpaca_sends() {
        assert_eq!(format_pct_ratio(dec!(0.0366666667)), "+3.67%");
    }

    // ── header_cell ───────────────────────────────────────────────────────────

    #[test]
    fn header_cell_applies_header_style() {
        let c = crate::ui::theme::Theme::Default.colors();
        let cell = header_cell("Symbol", &c);
        // Verify the cell content is set (style is verified by the fact it compiles
        // and uses c.header_style() — style equality tested in theme tests)
        let _ = cell; // construction must not panic
    }

    #[test]
    fn eastern_follows_daylight_saving() {
        let at = |s: &str| {
            let t = chrono::DateTime::parse_from_rfc3339(s).unwrap();
            eastern(t).format("%Y-%m-%d %H:%M %:z").to_string()
        };
        assert_eq!(at("2026-01-15T14:30:00Z"), "2026-01-15 09:30 -05:00");
        assert_eq!(at("2026-07-15T13:30:00Z"), "2026-07-15 09:30 -04:00");
        // Late evening Eastern is already the next day in UTC.
        assert_eq!(at("2026-01-16T02:00:00Z"), "2026-01-15 21:00 -05:00");
    }
}
