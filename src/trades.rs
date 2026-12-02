//! Trade history: closed orders turned into trades with realised P&L.
//!
//! Alpaca reports no realised P&L per order, so it is derived here by matching
//! fills against each other per symbol, **first in, first out**: a sell closes
//! the oldest open long lots first, a buy closes the oldest open short lots.
//!
//! Limits of the derivation, all inherent to working from orders alone:
//!
//! - Only the orders handed to [`build_trades`] are matched. A sell whose
//!   opening buy lies before the oldest loaded order is treated as opening a
//!   short, and shows no P&L.
//! - Share transfers, splits and other corporate actions are not orders and
//!   are not matched.
//! - Fees and commissions are not included.
use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use crate::types::Order;

/// Quantities below this are treated as zero (fractional-share rounding noise).
const QTY_EPSILON: f64 = 1e-9;

/// One executed order, with the P&L it realised.
#[derive(Debug, Clone, PartialEq)]
pub struct Trade {
    /// When the order finished filling, used to order the matching.
    pub filled_at: DateTime<Utc>,
    /// Calendar date of the fill in the time zone given to [`build_trades`].
    pub date: NaiveDate,
    /// Ticker symbol.
    pub symbol: String,
    /// `"buy"` or `"sell"`.
    pub side: String,
    /// Shares filled.
    pub qty: f64,
    /// Average fill price.
    pub avg_fill: f64,
    /// Realised profit or loss of the part of this trade that closed earlier
    /// lots. `None` when the trade only opened or added to a position.
    pub pnl: Option<f64>,
}

/// Which way an open lot points.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LotSide {
    Long,
    Short,
}

/// Shares still open from an earlier fill.
#[derive(Debug, Clone, Copy)]
struct Lot {
    side: LotSide,
    qty: f64,
    price: f64,
}

/// When an order filled: its `filled_at`, falling back to `submitted_at`.
fn fill_time(order: &Order) -> Option<DateTime<Utc>> {
    let raw = order
        .filled_at
        .as_deref()
        .or(order.submitted_at.as_deref())?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// An order that executed at least partly, as `(time, qty, price)`.
///
/// Cancelled or expired orders that filled in part still count for the part
/// that filled. Orders that never filled, or that lack a price or time, yield
/// `None`.
fn fill_of(order: &Order) -> Option<(DateTime<Utc>, f64, f64)> {
    let qty: f64 = order.filled_qty.parse().ok()?;
    let price: f64 = order.filled_avg_price.as_deref()?.parse().ok()?;
    if qty <= QTY_EPSILON || !price.is_finite() || price <= 0.0 {
        return None;
    }
    Some((fill_time(order)?, qty, price))
}

/// Turn closed `orders` into trades with FIFO-matched realised P&L.
///
/// `tz` decides which calendar date a fill belongs to (the app passes
/// `Local`). The result is ordered newest first.
pub fn build_trades<Tz: TimeZone>(orders: &[Order], tz: &Tz) -> Vec<Trade> {
    let mut fills: Vec<(&Order, DateTime<Utc>, f64, f64)> = orders
        .iter()
        .filter_map(|o| fill_of(o).map(|(t, q, p)| (o, t, q, p)))
        .collect();
    // Oldest first; the order id keeps equal timestamps deterministic.
    fills.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.id.cmp(&b.0.id)));

    let mut books: HashMap<&str, VecDeque<Lot>> = HashMap::new();
    let mut trades = Vec::with_capacity(fills.len());

    for (order, filled_at, qty, price) in fills {
        let is_buy = order.side.eq_ignore_ascii_case("buy");
        let closes = if is_buy {
            LotSide::Short
        } else {
            LotSide::Long
        };
        let book = books.entry(order.symbol.as_str()).or_default();

        let mut remaining = qty;
        let mut matched = 0.0;
        let mut pnl = 0.0;
        while remaining > QTY_EPSILON {
            let Some(lot) = book.front_mut().filter(|l| l.side == closes) else {
                break;
            };
            let take = remaining.min(lot.qty);
            pnl += match lot.side {
                LotSide::Long => (price - lot.price) * take,
                LotSide::Short => (lot.price - price) * take,
            };
            matched += take;
            remaining -= take;
            lot.qty -= take;
            if lot.qty <= QTY_EPSILON {
                book.pop_front();
            }
        }
        if remaining > QTY_EPSILON {
            book.push_back(Lot {
                side: if is_buy {
                    LotSide::Long
                } else {
                    LotSide::Short
                },
                qty: remaining,
                price,
            });
        }

        trades.push(Trade {
            filled_at,
            date: filled_at.with_timezone(tz).date_naive(),
            symbol: order.symbol.clone(),
            side: order.side.to_ascii_lowercase(),
            qty,
            avg_fill: price,
            pnl: (matched > QTY_EPSILON).then_some(pnl),
        });
    }

    trades.reverse();
    trades
}

/// Inclusive date bounds; either end may be open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DateRange {
    /// First day included, or no lower bound.
    pub from: Option<NaiveDate>,
    /// Last day included, or no upper bound.
    pub to: Option<NaiveDate>,
}

impl DateRange {
    /// `true` when neither end is set.
    pub fn is_unbounded(&self) -> bool {
        self.from.is_none() && self.to.is_none()
    }

    /// `true` when `date` lies within the bounds, ends included.
    pub fn contains(&self, date: NaiveDate) -> bool {
        self.from.is_none_or(|f| date >= f) && self.to.is_none_or(|t| date <= t)
    }

    /// Parse a range typed by the user.
    ///
    /// Accepts `FROM..TO`, `FROM` alone (that day onwards), `..TO` (up to that
    /// day) and `FROM..` (same as `FROM`), with dates as `YYYY-MM-DD`. Blank
    /// input means no bounds.
    ///
    /// # Errors
    ///
    /// Returns a message for a date that does not parse or a range that ends
    /// before it starts.
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(Self::default());
        }
        let (from, to) = match input.split_once("..") {
            Some((from, to)) => (from, to),
            None => (input, ""),
        };
        let day = |s: &str| -> Result<Option<NaiveDate>, String> {
            let s = s.trim();
            if s.is_empty() {
                return Ok(None);
            }
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(Some)
                .map_err(|_| format!("'{s}' is not a date (use YYYY-MM-DD)"))
        };
        let range = Self {
            from: day(from)?,
            to: day(to)?,
        };
        match (range.from, range.to) {
            (Some(f), Some(t)) if t < f => Err(format!("{t} is before {f}")),
            _ => Ok(range),
        }
    }

    /// The range as the user would type it back; empty when unbounded.
    pub fn label(&self) -> String {
        match (self.from, self.to) {
            (None, None) => String::new(),
            (Some(f), None) => format!("{f}.."),
            (None, Some(t)) => format!("..{t}"),
            (Some(f), Some(t)) => format!("{f}..{t}"),
        }
    }
}

/// `true` when `trade` passes the symbol and date filters.
///
/// `symbol` matches as a case-insensitive substring; an empty one matches all.
pub fn matches(trade: &Trade, symbol: &str, range: &DateRange) -> bool {
    (symbol.is_empty() || trade.symbol.to_uppercase().contains(&symbol.to_uppercase()))
        && range.contains(trade.date)
}

/// Sum of the realised P&L of `trades`.
pub fn total_pnl<'a>(trades: impl IntoIterator<Item = &'a Trade>) -> f64 {
    trades.into_iter().filter_map(|t| t.pnl).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(id: &str, symbol: &str, side: &str, qty: &str, price: &str, at: &str) -> Order {
        Order {
            id: id.into(),
            symbol: symbol.into(),
            side: side.into(),
            qty: Some(qty.into()),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            status: "filled".into(),
            submitted_at: Some(at.into()),
            filled_at: Some(at.into()),
            filled_qty: qty.into(),
            filled_avg_price: Some(price.into()),
            time_in_force: "day".into(),
        }
    }

    fn day(n: u32) -> String {
        format!("2026-03-{n:02}T15:00:00Z")
    }

    fn build(orders: &[Order]) -> Vec<Trade> {
        build_trades(orders, &Utc)
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    // ── FIFO matching ────────────────────────────────────────────────────────

    #[test]
    fn a_round_trip_realises_the_price_difference() {
        let t = build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "AAPL", "sell", "10", "110", &day(3)),
        ]);
        assert_eq!(t.len(), 2);
        // Newest first: the sell, then the buy.
        assert_eq!(t[0].side, "sell");
        assert_eq!(t[0].pnl, Some(100.0));
        assert_eq!(t[1].side, "buy");
        assert_eq!(t[1].pnl, None, "opening a position realises nothing");
    }

    #[test]
    fn a_losing_round_trip_is_negative() {
        let t = build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "AAPL", "sell", "10", "95", &day(3)),
        ]);
        assert_eq!(t[0].pnl, Some(-50.0));
    }

    #[test]
    fn sells_close_the_oldest_lots_first() {
        let t = build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "AAPL", "buy", "10", "120", &day(3)),
            order("3", "AAPL", "sell", "10", "130", &day(4)),
        ]);
        // FIFO closes the $100 lot: 10 * (130 - 100). LIFO would give 100.
        assert_eq!(t[0].pnl, Some(300.0));
    }

    #[test]
    fn a_sell_spanning_two_lots_sums_both() {
        let t = build(&[
            order("1", "AAPL", "buy", "5", "100", &day(2)),
            order("2", "AAPL", "buy", "5", "120", &day(3)),
            order("3", "AAPL", "sell", "8", "130", &day(4)),
        ]);
        // 5 * (130 - 100) + 3 * (130 - 120)
        assert_eq!(t[0].pnl, Some(180.0));
    }

    #[test]
    fn the_unsold_remainder_of_a_lot_stays_open_for_the_next_sell() {
        let t = build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "AAPL", "sell", "4", "110", &day(3)),
            order("3", "AAPL", "sell", "6", "120", &day(4)),
        ]);
        assert_eq!(t[1].pnl, Some(40.0));
        assert_eq!(t[0].pnl, Some(120.0));
    }

    #[test]
    fn symbols_are_matched_independently() {
        let t = build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "TSLA", "sell", "10", "300", &day(3)),
        ]);
        assert!(
            t.iter().all(|x| x.pnl.is_none()),
            "a TSLA sell must not close an AAPL lot"
        );
    }

    #[test]
    fn selling_more_than_held_opens_a_short_with_pnl_on_the_closed_part_only() {
        let t = build(&[
            order("1", "AAPL", "buy", "5", "100", &day(2)),
            order("2", "AAPL", "sell", "8", "110", &day(3)),
        ]);
        // 5 shares close the long (+50); the other 3 open a short.
        assert_eq!(t[0].pnl, Some(50.0));
        assert_eq!(t[0].qty, 8.0);
    }

    #[test]
    fn covering_a_short_profits_when_the_price_fell() {
        let t = build(&[
            order("1", "AAPL", "sell", "10", "100", &day(2)),
            order("2", "AAPL", "buy", "10", "90", &day(3)),
        ]);
        assert_eq!(t[1].pnl, None, "opening the short realises nothing");
        assert_eq!(t[0].pnl, Some(100.0));
    }

    #[test]
    fn covering_a_short_loses_when_the_price_rose() {
        let t = build(&[
            order("1", "AAPL", "sell", "10", "100", &day(2)),
            order("2", "AAPL", "buy", "10", "104", &day(3)),
        ]);
        assert_eq!(t[0].pnl, Some(-40.0));
    }

    #[test]
    fn a_buy_larger_than_the_short_flips_to_long() {
        let t = build(&[
            order("1", "AAPL", "sell", "4", "100", &day(2)),
            order("2", "AAPL", "buy", "10", "90", &day(3)),
            order("3", "AAPL", "sell", "6", "95", &day(4)),
        ]);
        // Buy: 4 cover the short (+40), 6 open a long at 90.
        assert_eq!(t[1].pnl, Some(40.0));
        // Sell: closes that long, 6 * (95 - 90).
        assert_eq!(t[0].pnl, Some(30.0));
    }

    #[test]
    fn fractional_shares_match_without_leaving_dust() {
        let t = build(&[
            order("1", "AAPL", "buy", "0.1", "100", &day(2)),
            order("2", "AAPL", "buy", "0.2", "100", &day(3)),
            order("3", "AAPL", "sell", "0.3", "110", &day(4)),
            order("4", "AAPL", "sell", "1", "110", &day(5)),
        ]);
        assert!((t[1].pnl.unwrap() - 3.0).abs() < 1e-9);
        // The book is empty after the 0.3 sell, so the next sell opens a short.
        assert_eq!(t[0].pnl, None);
    }

    #[test]
    fn input_order_does_not_matter_only_fill_time() {
        let sell = order("2", "AAPL", "sell", "10", "110", &day(3));
        let buy = order("1", "AAPL", "buy", "10", "100", &day(2));
        let t = build(&[sell, buy]);
        assert_eq!(t[0].side, "sell");
        assert_eq!(t[0].pnl, Some(100.0));
    }

    #[test]
    fn equal_timestamps_match_deterministically_by_order_id() {
        let at = day(2);
        let a = build(&[
            order("b", "AAPL", "sell", "1", "110", &at),
            order("a", "AAPL", "buy", "1", "100", &at),
        ]);
        let b = build(&[
            order("a", "AAPL", "buy", "1", "100", &at),
            order("b", "AAPL", "sell", "1", "110", &at),
        ]);
        assert_eq!(a, b);
        assert_eq!(a[0].pnl, Some(10.0));
    }

    #[test]
    fn side_is_matched_and_stored_case_insensitively() {
        let t = build(&[
            order("1", "AAPL", "BUY", "1", "100", &day(2)),
            order("2", "AAPL", "Sell", "1", "101", &day(3)),
        ]);
        assert_eq!(t[0].side, "sell");
        assert_eq!(t[0].pnl, Some(1.0));
    }

    // ── which orders count ───────────────────────────────────────────────────

    #[test]
    fn a_partly_filled_cancelled_order_counts_for_what_filled() {
        let mut o = order("1", "AAPL", "buy", "10", "100", &day(2));
        o.status = "canceled".into();
        o.filled_qty = "3".into();
        let t = build(&[o]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].qty, 3.0);
    }

    #[test]
    fn orders_that_never_filled_are_skipped() {
        let mut cancelled = order("1", "AAPL", "buy", "10", "100", &day(2));
        cancelled.status = "canceled".into();
        cancelled.filled_qty = "0".into();
        cancelled.filled_avg_price = None;
        assert!(build(&[cancelled]).is_empty());
    }

    #[test]
    fn orders_with_unusable_numbers_or_times_are_skipped() {
        let mut bad_qty = order("1", "A", "buy", "x", "1", &day(2));
        bad_qty.filled_qty = "x".into();
        let mut bad_price = order("2", "A", "buy", "1", "x", &day(2));
        bad_price.filled_avg_price = Some("x".into());
        let mut zero_price = order("3", "A", "buy", "1", "0", &day(2));
        zero_price.filled_avg_price = Some("0".into());
        let mut no_price = order("4", "A", "buy", "1", "1", &day(2));
        no_price.filled_avg_price = None;
        let mut no_time = order("5", "A", "buy", "1", "1", &day(2));
        no_time.filled_at = None;
        no_time.submitted_at = None;
        let mut bad_time = order("6", "A", "buy", "1", "1", "yesterday");
        bad_time.submitted_at = Some("yesterday".into());
        assert!(build(&[bad_qty, bad_price, zero_price, no_price, no_time, bad_time]).is_empty());
    }

    #[test]
    fn submitted_at_stands_in_when_filled_at_is_missing() {
        let mut o = order("1", "AAPL", "buy", "1", "100", &day(2));
        o.filled_at = None;
        let t = build(&[o]);
        assert_eq!(t[0].date, date("2026-03-02"));
    }

    #[test]
    fn the_date_follows_the_given_time_zone() {
        // 02:30 UTC is still the previous evening in New York (UTC-5 in March, pre-DST).
        let o = order("1", "AAPL", "buy", "1", "100", "2026-03-03T02:30:00Z");
        let est = chrono::FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(
            build_trades(std::slice::from_ref(&o), &Utc)[0].date,
            date("2026-03-03")
        );
        assert_eq!(build_trades(&[o], &est)[0].date, date("2026-03-02"));
    }

    #[test]
    fn no_orders_give_no_trades() {
        assert!(build(&[]).is_empty());
    }

    // ── DateRange ────────────────────────────────────────────────────────────

    #[test]
    fn blank_input_is_unbounded() {
        let r = DateRange::parse("  ").unwrap();
        assert!(r.is_unbounded());
        assert!(r.contains(date("1999-01-01")));
    }

    #[test]
    fn a_full_range_includes_both_ends() {
        let r = DateRange::parse("2026-03-02..2026-03-04").unwrap();
        assert!(!r.contains(date("2026-03-01")));
        assert!(r.contains(date("2026-03-02")));
        assert!(r.contains(date("2026-03-04")));
        assert!(!r.contains(date("2026-03-05")));
    }

    #[test]
    fn a_lone_date_means_from_that_day_onwards() {
        let r = DateRange::parse("2026-03-02").unwrap();
        assert_eq!(r.from, Some(date("2026-03-02")));
        assert_eq!(r.to, None);
        assert!(r.contains(date("2030-01-01")));
        assert!(!r.contains(date("2026-03-01")));
    }

    #[test]
    fn open_ended_ranges_parse_either_way() {
        let upto = DateRange::parse("..2026-03-04").unwrap();
        assert_eq!((upto.from, upto.to), (None, Some(date("2026-03-04"))));
        let from = DateRange::parse("2026-03-02..").unwrap();
        assert_eq!((from.from, from.to), (Some(date("2026-03-02")), None));
    }

    #[test]
    fn a_single_day_range_is_allowed() {
        let r = DateRange::parse("2026-03-02..2026-03-02").unwrap();
        assert!(r.contains(date("2026-03-02")));
        assert!(!r.contains(date("2026-03-03")));
    }

    #[test]
    fn whitespace_around_dates_is_ignored() {
        let r = DateRange::parse(" 2026-03-02 .. 2026-03-04 ").unwrap();
        assert_eq!(r.from, Some(date("2026-03-02")));
        assert_eq!(r.to, Some(date("2026-03-04")));
    }

    #[test]
    fn bad_dates_are_rejected_with_the_offending_text() {
        let err = DateRange::parse("2026-13-40").unwrap_err();
        assert!(err.contains("2026-13-40"), "{err}");
        assert!(DateRange::parse("..tomorrow").is_err());
        assert!(DateRange::parse("03/02/2026").is_err());
    }

    #[test]
    fn a_range_ending_before_it_starts_is_rejected() {
        let err = DateRange::parse("2026-03-04..2026-03-02").unwrap_err();
        assert!(err.contains("before"), "{err}");
    }

    #[test]
    fn label_round_trips_through_parse() {
        for text in ["", "2026-03-02..", "..2026-03-04", "2026-03-02..2026-03-04"] {
            let r = DateRange::parse(text).unwrap();
            assert_eq!(r.label(), text);
            assert_eq!(DateRange::parse(&r.label()).unwrap(), r);
        }
    }

    // ── matches / total_pnl ──────────────────────────────────────────────────

    fn sample() -> Vec<Trade> {
        build(&[
            order("1", "AAPL", "buy", "10", "100", &day(2)),
            order("2", "AAPL", "sell", "10", "110", &day(3)),
            order("3", "TSLA", "buy", "1", "300", &day(4)),
            order("4", "TSLA", "sell", "1", "290", &day(5)),
        ])
    }

    fn visible(symbol: &str, range: &DateRange) -> Vec<(String, String)> {
        sample()
            .iter()
            .filter(|t| matches(t, symbol, range))
            .map(|t| (t.symbol.clone(), t.side.clone()))
            .collect()
    }

    #[test]
    fn an_empty_symbol_filter_matches_everything() {
        assert_eq!(visible("", &DateRange::default()).len(), 4);
    }

    #[test]
    fn the_symbol_filter_is_a_case_insensitive_substring() {
        assert_eq!(visible("aap", &DateRange::default()).len(), 2);
        assert_eq!(visible("SLA", &DateRange::default()).len(), 2);
        assert!(visible("MSFT", &DateRange::default()).is_empty());
    }

    #[test]
    fn the_date_filter_narrows_by_fill_date() {
        let r = DateRange::parse("2026-03-03..2026-03-04").unwrap();
        let got = visible("", &r);
        assert_eq!(got.len(), 2);
        assert!(got.contains(&("AAPL".into(), "sell".into())));
        assert!(got.contains(&("TSLA".into(), "buy".into())));
    }

    #[test]
    fn symbol_and_date_filters_combine() {
        let r = DateRange::parse("2026-03-03..").unwrap();
        assert_eq!(visible("TSLA", &r).len(), 2);
        assert_eq!(visible("AAPL", &r).len(), 1);
    }

    #[test]
    fn filtering_does_not_change_the_pnl_of_what_remains() {
        // The AAPL sell closes a lot opened on a day the date filter hides.
        let r = DateRange::parse("2026-03-03..2026-03-03").unwrap();
        let all = sample();
        let sell = all
            .iter()
            .find(|t| matches(t, "", &r))
            .expect("the AAPL sell is on the 3rd");
        assert_eq!(sell.pnl, Some(100.0));
    }

    #[test]
    fn total_pnl_sums_realised_trades_and_ignores_openers() {
        let all = sample();
        // +100 (AAPL) and -10 (TSLA).
        assert_eq!(total_pnl(&all), 90.0);
        assert_eq!(total_pnl(all.iter().filter(|t| t.symbol == "TSLA")), -10.0);
        assert_eq!(total_pnl(&[]), 0.0);
    }
}
