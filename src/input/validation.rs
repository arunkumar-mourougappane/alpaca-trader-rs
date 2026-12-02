use chrono::{DateTime, Duration, NaiveDate, Utc};
use rust_decimal::Decimal;

use crate::types::format_cents;

use crate::app::{App, FullOrderType, OrderEntryState, OrderSide, TrailType};

/// Validates an [`OrderEntryState`] before a submit command is dispatched.
///
/// Returns `None` when the state is valid, or `Some(error_message)` describing
/// the first validation failure encountered.
///
/// `market_open` reflects `app.clock.as_ref().map(|c| c.is_open).unwrap_or(true)`.
/// `extended_hours_ok` is `true` when the market is in pre- or after-hours
/// (i.e. `MarketState::PreMarket` or `MarketState::AfterHours`).
/// DAY orders are blocked when the market is closed; GTC orders are always allowed.
/// Extended-hours limit orders are allowed when `extended_hours_ok` is `true`.
pub(crate) fn validate(
    state: &OrderEntryState,
    buying_power: Decimal,
    market_open: bool,
    extended_hours_ok: bool,
) -> Option<String> {
    // 1. Symbol must be non-empty and look like a ticker.
    if state.symbol.trim().is_empty() {
        return Some("Symbol cannot be empty".into());
    }
    if !is_valid_symbol(&state.symbol) {
        return Some(format!(
            "'{}' is not a valid symbol (letters and digits, e.g. AAPL, BRK.B or BTC/USD)",
            state.symbol
        ));
    }

    // 2. Block DAY orders when market is closed, unless extended-hours limit is active.
    if !market_open && !state.gtc_order {
        let ext_hours_allowed =
            state.extended_hours && extended_hours_ok && state.order_type == FullOrderType::Limit;
        if !ext_hours_allowed {
            return Some("Market is closed — switch to GTC or wait for market open".into());
        }
    }

    // 3. Extended-hours validation.
    if state.extended_hours {
        if state.order_type != FullOrderType::Limit {
            return Some("Extended hours is only available for limit orders".into());
        }
        if state.gtc_order {
            return Some("Extended hours requires DAY time-in-force".into());
        }
    }

    // 4. Quantity must be a positive number (if provided).
    let qty: Option<Decimal> = if state.qty_input.is_empty() {
        None
    } else {
        match state.qty_input.parse::<Decimal>() {
            Ok(v) if v > Decimal::ZERO => Some(v),
            Ok(_) => return Some("Quantity must be greater than zero".into()),
            Err(_) => return Some("Quantity is not a valid number".into()),
        }
    };

    // 5. Limit price — required for Limit and StopLimit orders.
    let price: Option<Decimal> = match state.order_type {
        FullOrderType::Limit | FullOrderType::StopLimit => {
            match state.price_input.parse::<Decimal>() {
                Ok(v) if v > Decimal::ZERO => Some(v),
                Ok(_) => return Some("Price must be greater than zero".into()),
                Err(_) => return Some("Price is not a valid number for a LIMIT order".into()),
            }
        }
        _ => None,
    };

    // 6. Stop price — required for Stop and StopLimit orders.
    if matches!(
        state.order_type,
        FullOrderType::Stop | FullOrderType::StopLimit
    ) {
        match state.stop_price_input.parse::<Decimal>() {
            Ok(v) if v > Decimal::ZERO => {}
            Ok(_) => return Some("Stop price must be greater than zero".into()),
            Err(_) => return Some("Stop price is not a valid number".into()),
        }
    }

    // 7. Trail amount — required for TrailingStop orders.
    if state.order_type == FullOrderType::TrailingStop {
        match state.trail_input.parse::<Decimal>() {
            Ok(v) if v > Decimal::ZERO => {}
            Ok(_) => {
                let unit = if state.trail_type == TrailType::Percent {
                    "%"
                } else {
                    "$"
                };
                return Some(format!("Trail amount ({unit}) must be greater than zero"));
            }
            Err(_) => return Some("Trail amount is not a valid number".into()),
        }
    }

    // 8. Estimated total must not exceed buying power (limit orders only).
    if let (Some(q), Some(p)) = (qty, price) {
        let est_total = q * p;
        if est_total > buying_power {
            return Some(format!(
                "Order total ${} exceeds buying power ${}",
                format_cents(est_total),
                format_cents(buying_power)
            ));
        }
    }

    // 9. Bracket order validation.
    if state.bracket {
        use crate::app::OrderSide;
        if state.side == OrderSide::SellShort {
            return Some("Bracket orders are not available for sell-short positions".into());
        }
        if !matches!(
            state.order_type,
            FullOrderType::Market | FullOrderType::Limit
        ) {
            return Some("Bracket orders require a Market or Limit entry type".into());
        }
        let tp: Decimal = match state.take_profit_price.parse::<Decimal>() {
            Ok(v) if v > Decimal::ZERO => v,
            Ok(_) => return Some("Take-profit price must be greater than zero".into()),
            Err(_) => return Some("Take-profit price is not a valid number".into()),
        };
        let sl: Decimal = match state.stop_loss_price.parse::<Decimal>() {
            Ok(v) if v > Decimal::ZERO => v,
            Ok(_) => return Some("Stop-loss price must be greater than zero".into()),
            Err(_) => return Some("Stop-loss price is not a valid number".into()),
        };
        if !state.stop_loss_limit_price.is_empty() {
            match state.stop_loss_limit_price.parse::<Decimal>() {
                Ok(v) if v > Decimal::ZERO => {}
                Ok(_) => return Some("Stop-loss limit price must be greater than zero".into()),
                Err(_) => return Some("Stop-loss limit price is not a valid number".into()),
            }
        }
        // Directional validation: for buy orders TP must be above SL.
        if state.side == OrderSide::Buy {
            if tp <= sl {
                return Some("Take-profit must be above stop-loss for a buy bracket order".into());
            }
            // If we have a limit entry price, TP must be above it and SL must be below.
            if let Ok(entry) = state.price_input.parse::<Decimal>() {
                if entry > Decimal::ZERO && tp <= entry {
                    return Some("Take-profit must be above the limit entry price".into());
                }
                if entry > Decimal::ZERO && sl >= entry {
                    return Some("Stop-loss must be below the limit entry price".into());
                }
            }
        } else {
            // Sell bracket: TP below SL.
            if tp >= sl {
                return Some("Take-profit must be below stop-loss for a sell bracket order".into());
            }
        }
    }

    None
}

/// Longest accepted ticker or crypto leg, e.g. `GOOGL`, `BRK.B`, `DOGE`.
const MAX_SYMBOL_PART: usize = 10;

/// `true` when `symbol` looks like something Alpaca can trade: a ticker such
/// as `AAPL`, a class share such as `BRK.B`, or a crypto pair such as
/// `BTC/USD`.
///
/// This is a format check only. It cannot know whether the symbol exists, but
/// it catches empty input, spaces, stray punctuation and malformed pairs
/// before a request is sent. Either letter case passes.
pub(crate) fn is_valid_symbol(symbol: &str) -> bool {
    // One part for a ticker, exactly two for a pair.
    let mut parts = symbol.split('/');
    let (first, second, rest) = (parts.next(), parts.next(), parts.next());
    let part_ok = |p: &str| {
        let bytes = p.as_bytes();
        (1..=MAX_SYMBOL_PART).contains(&bytes.len())
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'.')
            && !p.contains("..")
    };
    match (first, second, rest) {
        (Some(a), None, _) => part_ok(a),
        (Some(a), Some(b), None) => part_ok(a) && part_ok(b),
        _ => false,
    }
}

/// Day-trade count at which one more round trip would flag the account
/// (the pattern-day-trader rule is more than three in five business days).
const DAY_TRADE_LIMIT: u32 = 3;

/// Equity below which the pattern-day-trader rule applies.
const PDT_MIN_EQUITY: Decimal = Decimal::from_parts(25_000, 0, 0, false, 0);

/// What the pre-flight checks need to know about the account and market.
///
/// Every field is optional or boolean so that missing data means "no check"
/// rather than a failure: the account fields are `Option` in the API types
/// since 0.9.0.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Preflight {
    /// Buying power, `None` when the account is not loaded.
    pub buying_power: Option<Decimal>,
    /// Account equity, `None` when unknown.
    pub equity: Option<Decimal>,
    /// Day trades in the rolling five business days, `None` when unreported.
    pub daytrade_count: Option<u32>,
    /// Whether the account is flagged as a pattern day trader, `None` when unreported.
    pub pattern_day_trader: Option<bool>,
    /// `true` when the market clock has been loaded.
    pub clock_known: bool,
    /// Most recent price for the symbol, `None` when no quote or trade is known.
    pub last_price: Option<Decimal>,
    /// `true` when the account already traded the symbol the other way today,
    /// so this order would probably complete a same-day round trip.
    pub same_day_round_trip: bool,
}

/// Outcome of the pre-flight checks.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Findings {
    /// Risks worth stopping for; the user confirms before the order is sent.
    pub warnings: Vec<String>,
    /// Checks that could not run, shown but never blocking.
    pub notices: Vec<String>,
}

/// The date of `t` in US Eastern standard time (UTC−5).
///
/// Used only to decide whether two fills fall on the same trading day.
/// Daylight saving moves the true boundary by an hour, which only matters
/// around midnight Eastern, when US equities are not trading.
fn trading_date(t: DateTime<Utc>) -> NaiveDate {
    (t - Duration::hours(5)).date_naive()
}

/// Run the advisory checks that need account and market data.
///
/// The hard failures stay in [`validate`]. These never reject an order: a
/// warning asks for confirmation, a notice only says a check was skipped.
pub(crate) fn preflight(state: &OrderEntryState, ctx: &Preflight) -> Findings {
    let mut out = Findings::default();
    let qty = state
        .qty_input
        .parse::<Decimal>()
        .ok()
        .filter(|q| *q > Decimal::ZERO);
    let is_market = state.order_type == FullOrderType::Market;
    let spends_buying_power = state.side != OrderSide::Sell;

    if !ctx.clock_known {
        out.notices
            .push("Market clock unavailable — market hours were not checked".into());
    }

    // Market orders have no price of their own, so estimate from the last one.
    if is_market && spends_buying_power {
        if let Some(q) = qty {
            match (ctx.buying_power, ctx.last_price) {
                (None, _) => out
                    .notices
                    .push("Buying power unavailable — order total was not checked".into()),
                (Some(_), None) => out.notices.push(format!(
                    "No recent price for {} — order total was not checked",
                    state.symbol
                )),
                (Some(bp), Some(price)) => {
                    let est = q * price;
                    if est > bp {
                        out.warnings.push(format!(
                            "Estimated total ${} ({q} × last ${}) exceeds buying power ${}",
                            format_cents(est),
                            format_cents(price),
                            format_cents(bp)
                        ));
                    }
                }
            }
        }
    } else if spends_buying_power && ctx.buying_power.is_none() {
        // Limit orders are checked exactly in `validate`, which needs the number.
        let has_total = qty.is_some()
            && matches!(
                state.order_type,
                FullOrderType::Limit | FullOrderType::StopLimit
            );
        if has_total {
            out.notices
                .push("Buying power unavailable — order total was not checked".into());
        }
    }

    if ctx.same_day_round_trip {
        if let Some(w) = pdt_warning(ctx) {
            out.warnings.push(w);
        }
    }
    out
}

/// The pattern-day-trader warning for an order that would complete a same-day
/// round trip, or `None` when the account data does not call for one.
fn pdt_warning(ctx: &Preflight) -> Option<String> {
    let under_limit = ctx.equity.is_some_and(|e| e < PDT_MIN_EQUITY);
    if ctx.pattern_day_trader == Some(true) && under_limit {
        let equity = ctx.equity.unwrap_or_default();
        return Some(format!(
            "Account is flagged as a pattern day trader with equity ${} under $25,000 — a same-day round trip may be rejected or restrict the account",
            format_cents(equity)
        ));
    }
    // With equity of $25,000 or more the rule does not apply.
    let rule_applies = ctx.equity.is_none_or(|e| e < PDT_MIN_EQUITY);
    match ctx.daytrade_count {
        Some(n) if rule_applies && n == DAY_TRADE_LIMIT => Some(format!(
            "{n} day trades in the last 5 business days — this round trip would be the next and could flag the account as a pattern day trader"
        )),
        Some(n) if rule_applies && n > DAY_TRADE_LIMIT => Some(format!(
            "{n} day trades in the last 5 business days — already over the limit; another round trip risks restrictions"
        )),
        _ => None,
    }
}

/// `true` when `app` has a fill today for `symbol` on the other side of `side`.
///
/// Only a fill that opened the position makes a round trip, and fills carry
/// no lot data, so this errs towards warning: it may flag a closing fill.
fn traded_opposite_side_today(
    app: &App,
    symbol: &str,
    side: &OrderSide,
    now: DateTime<Utc>,
) -> bool {
    let today = trading_date(now);
    let opposite = if *side == OrderSide::Buy {
        "sell"
    } else {
        "buy"
    };
    app.orders.iter().any(|o| {
        o.symbol.eq_ignore_ascii_case(symbol)
            && o.side.eq_ignore_ascii_case(opposite)
            && o.filled_qty > Decimal::ZERO
            && o.filled_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .is_some_and(|t| trading_date(t.with_timezone(&Utc)) == today)
    })
}

/// Latest known price for `symbol`: the live ask, else the bid, else the last
/// trade from the snapshot.
///
/// Market data arrives as floating-point numbers, so this is where a price
/// becomes an exact [`Decimal`].
fn last_price(app: &App, symbol: &str) -> Option<Decimal> {
    let positive = |v: Option<f64>| {
        v.filter(|p| *p > 0.0)
            .and_then(|p| Decimal::try_from(p).ok())
    };
    app.quotes
        .get(symbol)
        .and_then(|q| positive(q.ap).or(positive(q.bp)))
        .or_else(|| {
            app.snapshots
                .get(symbol)
                .and_then(|s| s.latest_trade.as_ref())
                .and_then(|t| positive(Some(t.p)))
        })
}

impl Preflight {
    /// Collect what the checks need for `state` from the app.
    pub(crate) fn gather(app: &App, state: &OrderEntryState) -> Self {
        let account = app.account.as_ref();
        let now = app
            .clock
            .as_ref()
            .and_then(|c| DateTime::parse_from_rfc3339(&c.timestamp).ok())
            .map_or_else(Utc::now, |t| t.with_timezone(&Utc));
        let symbol = state.symbol.trim().to_uppercase();
        Self {
            buying_power: account.map(|a| a.buying_power),
            equity: account.map(|a| a.equity),
            daytrade_count: account.and_then(|a| a.daytrade_count),
            pattern_day_trader: account.and_then(|a| a.pattern_day_trader),
            clock_known: app.clock.is_some(),
            last_price: last_price(app, &symbol),
            same_day_round_trip: traded_opposite_side_today(app, &symbol, &state.side, now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{FullOrderType, OrderEntryState, TrailType};
    use rust_decimal_macros::dec;

    fn base_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Limit;
        s.gtc_order = false; // DAY
        s.qty_input = "10".into();
        s.price_input = "150.00".into();
        s
    }

    fn base_market_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.gtc_order = false;
        s.qty_input = "10".into();
        s
    }

    fn base_stop_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Stop;
        s.gtc_order = false;
        s.qty_input = "10".into();
        s.stop_price_input = "145.00".into();
        s
    }

    fn base_stop_limit_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::StopLimit;
        s.gtc_order = false;
        s.qty_input = "10".into();
        s.stop_price_input = "145.00".into();
        s.price_input = "144.00".into();
        s
    }

    fn base_trailing_stop_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::TrailingStop;
        s.gtc_order = false;
        s.qty_input = "10".into();
        s.trail_input = "5.00".into();
        s.trail_type = TrailType::Price;
        s
    }

    #[test]
    fn valid_limit_order_returns_none() {
        let state = base_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn valid_market_order_returns_none() {
        let state = base_market_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn empty_symbol_fails() {
        let mut state = base_state();
        state.symbol.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn whitespace_only_symbol_fails() {
        let mut state = base_state();
        state.symbol = "   ".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn zero_qty_fails() {
        let mut state = base_state();
        state.qty_input = "0".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn negative_qty_fails() {
        let mut state = base_state();
        state.qty_input = "-5".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn non_numeric_qty_fails() {
        let mut state = base_state();
        state.qty_input = "abc".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn empty_qty_is_allowed_as_notional() {
        let mut state = base_state();
        state.qty_input.clear();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn zero_price_on_limit_fails() {
        let mut state = base_state();
        state.price_input = "0".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn negative_price_on_limit_fails() {
        let mut state = base_state();
        state.price_input = "-1.0".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn non_numeric_price_on_limit_fails() {
        let mut state = base_state();
        state.price_input = "abc".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn price_not_required_for_market_order() {
        let state = base_market_state();
        // price_input is ignored for MARKET orders
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn total_exceeding_buying_power_fails() {
        let state = base_state(); // 10 shares × $150 = $1500
        assert!(validate(&state, dec!(1000.0), true, false).is_some());
    }

    #[test]
    fn total_exactly_at_buying_power_passes() {
        let state = base_state(); // 10 × 150 = 1500
        assert_eq!(validate(&state, dec!(1500.0), true, false), None);
    }

    #[test]
    fn error_message_contains_amounts_when_exceeding_buying_power() {
        let state = base_state(); // 10 × 150 = $1500
        let msg = validate(&state, dec!(500.0), true, false).expect("should fail");
        assert!(msg.contains("1500.00"), "got: {msg}");
        assert!(msg.contains("500.00"), "got: {msg}");
    }

    // ── Market-closed checks ──────────────────────────────────────────────────

    #[test]
    fn day_order_when_market_closed_fails() {
        let mut state = base_state();
        state.gtc_order = false; // DAY
        let msg = validate(&state, dec!(10000.0), false, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("closed") || msg.to_lowercase().contains("gtc"),
            "expected closed/GTC mention, got: {msg}"
        );
    }

    #[test]
    fn gtc_order_when_market_closed_passes() {
        let mut state = base_state();
        state.gtc_order = true; // GTC — valid outside market hours
        assert_eq!(validate(&state, dec!(10000.0), false, false), None);
    }

    #[test]
    fn day_order_when_market_open_passes() {
        let state = base_state(); // DAY, market open
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn market_closed_error_checked_before_other_errors() {
        let mut state = base_state();
        state.gtc_order = false;
        state.qty_input = "-99".into();
        let msg = validate(&state, dec!(10000.0), false, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("closed") || msg.to_lowercase().contains("gtc"),
            "market-closed check should run before qty check; got: {msg}"
        );
    }

    // ── Stop order ────────────────────────────────────────────────────────────

    #[test]
    fn valid_stop_order_returns_none() {
        let state = base_stop_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn stop_order_missing_stop_price_fails() {
        let mut state = base_stop_state();
        state.stop_price_input.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn stop_order_zero_stop_price_fails() {
        let mut state = base_stop_state();
        state.stop_price_input = "0".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn stop_order_invalid_stop_price_fails() {
        let mut state = base_stop_state();
        state.stop_price_input = "abc".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("stop"),
            "error should mention stop; got: {msg}"
        );
    }

    // ── Stop-limit order ──────────────────────────────────────────────────────

    #[test]
    fn valid_stop_limit_order_returns_none() {
        let state = base_stop_limit_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn stop_limit_missing_limit_price_fails() {
        let mut state = base_stop_limit_state();
        state.price_input.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn stop_limit_missing_stop_price_fails() {
        let mut state = base_stop_limit_state();
        state.stop_price_input.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    // ── Trailing stop order ───────────────────────────────────────────────────

    #[test]
    fn valid_trailing_stop_dollar_returns_none() {
        let state = base_trailing_stop_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn valid_trailing_stop_percent_returns_none() {
        let mut state = base_trailing_stop_state();
        state.trail_type = TrailType::Percent;
        state.trail_input = "2.0".into();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn trailing_stop_missing_trail_amount_fails() {
        let mut state = base_trailing_stop_state();
        state.trail_input.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn trailing_stop_zero_trail_amount_fails() {
        let mut state = base_trailing_stop_state();
        state.trail_input = "0".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn trailing_stop_invalid_trail_amount_fails() {
        let mut state = base_trailing_stop_state();
        state.trail_input = "bad".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn trailing_stop_zero_percent_trail_fails() {
        let mut state = base_trailing_stop_state();
        state.trail_type = TrailType::Percent;
        state.trail_input = "0".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.contains('%'), "error should mention % unit; got: {msg}");
    }

    // ── Extended hours ────────────────────────────────────────────────────────

    #[test]
    fn extended_hours_limit_day_in_premarket_passes() {
        let mut state = base_state();
        state.extended_hours = true;
        state.gtc_order = false;
        assert_eq!(validate(&state, dec!(10000.0), false, true), None);
    }

    #[test]
    fn extended_hours_limit_day_when_fully_closed_fails() {
        let mut state = base_state();
        state.extended_hours = true;
        state.gtc_order = false;
        // extended_hours_ok = false → fully closed
        let msg = validate(&state, dec!(10000.0), false, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("closed") || msg.to_lowercase().contains("gtc"),
            "got: {msg}"
        );
    }

    #[test]
    fn extended_hours_on_non_limit_order_fails() {
        let mut state = base_stop_state();
        state.extended_hours = true;
        let msg = validate(&state, dec!(10000.0), true, true).expect("should fail");
        assert!(msg.to_lowercase().contains("extended"), "got: {msg}");
    }

    #[test]
    fn extended_hours_with_gtc_fails() {
        let mut state = base_state();
        state.extended_hours = true;
        state.gtc_order = true;
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("extended") || msg.to_lowercase().contains("day"),
            "got: {msg}"
        );
    }

    // ── Bracket order ─────────────────────────────────────────────────────────

    fn base_bracket_state() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.gtc_order = true;
        s.qty_input = "10".into();
        s.bracket = true;
        s.take_profit_price = "185.00".into();
        s.stop_loss_price = "165.00".into();
        s
    }

    #[test]
    fn valid_bracket_market_buy_returns_none() {
        let state = base_bracket_state();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn valid_bracket_limit_buy_returns_none() {
        let mut state = base_bracket_state();
        state.order_type = FullOrderType::Limit;
        state.price_input = "175.00".into();
        assert_eq!(validate(&state, dec!(100000.0), true, false), None);
    }

    #[test]
    fn bracket_sell_short_fails() {
        use crate::app::OrderSide;
        let mut state = base_bracket_state();
        state.side = OrderSide::SellShort;
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("bracket") || msg.to_lowercase().contains("short"),
            "got: {msg}"
        );
    }

    #[test]
    fn bracket_trailing_stop_fails() {
        let mut state = base_bracket_state();
        state.order_type = FullOrderType::TrailingStop;
        state.trail_input = "5.00".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("bracket"), "got: {msg}");
    }

    #[test]
    fn bracket_missing_take_profit_fails() {
        let mut state = base_bracket_state();
        state.take_profit_price.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn bracket_missing_stop_loss_fails() {
        let mut state = base_bracket_state();
        state.stop_loss_price.clear();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn bracket_buy_tp_below_sl_fails() {
        let mut state = base_bracket_state();
        // Inverted: TP below SL for a buy order
        state.take_profit_price = "160.00".into();
        state.stop_loss_price = "170.00".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(
            msg.to_lowercase().contains("take-profit") || msg.to_lowercase().contains("stop-loss"),
            "got: {msg}"
        );
    }

    #[test]
    fn bracket_buy_tp_above_entry_sl_below_entry_passes() {
        let mut state = base_bracket_state();
        state.order_type = FullOrderType::Limit;
        state.price_input = "175.00".into();
        state.take_profit_price = "185.00".into();
        state.stop_loss_price = "165.00".into();
        assert_eq!(validate(&state, dec!(100000.0), true, false), None);
    }

    #[test]
    fn bracket_buy_tp_below_limit_entry_fails() {
        let mut state = base_bracket_state();
        state.order_type = FullOrderType::Limit;
        state.price_input = "175.00".into();
        state.take_profit_price = "170.00".into(); // below entry
        state.stop_loss_price = "160.00".into();
        let msg = validate(&state, dec!(100000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("take-profit"), "got: {msg}");
    }

    #[test]
    fn bracket_buy_sl_above_limit_entry_fails() {
        let mut state = base_bracket_state();
        state.order_type = FullOrderType::Limit;
        state.price_input = "175.00".into();
        state.take_profit_price = "185.00".into();
        state.stop_loss_price = "180.00".into(); // above entry
        let msg = validate(&state, dec!(100000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("stop-loss"), "got: {msg}");
    }

    #[test]
    fn bracket_optional_sl_limit_price_valid() {
        let mut state = base_bracket_state();
        state.stop_loss_limit_price = "164.00".into();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn bracket_invalid_sl_limit_price_fails() {
        let mut state = base_bracket_state();
        state.stop_loss_limit_price = "bad".into();
        assert!(validate(&state, dec!(10000.0), true, false).is_some());
    }

    #[test]
    fn bracket_zero_take_profit_fails() {
        let mut state = base_bracket_state();
        state.take_profit_price = "0".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("take-profit"), "got: {msg}");
    }

    #[test]
    fn bracket_zero_stop_loss_fails() {
        let mut state = base_bracket_state();
        state.stop_loss_price = "0".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("stop-loss"), "got: {msg}");
    }

    #[test]
    fn bracket_zero_sl_limit_price_fails() {
        let mut state = base_bracket_state();
        state.stop_loss_limit_price = "0".into();
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("stop-loss limit"), "got: {msg}");
    }

    #[test]
    fn bracket_sell_tp_above_sl_fails() {
        use crate::app::OrderSide;
        let mut state = base_bracket_state();
        state.side = OrderSide::Sell;
        // For a sell bracket, TP must be below SL. TP=185, SL=165 → TP > SL → should fail.
        let msg = validate(&state, dec!(10000.0), true, false).expect("should fail");
        assert!(msg.to_lowercase().contains("take-profit"), "got: {msg}");
    }

    #[test]
    fn bracket_sell_valid_tp_below_sl_passes() {
        use crate::app::OrderSide;
        let mut state = base_bracket_state();
        state.side = OrderSide::Sell;
        state.take_profit_price = "165.00".into();
        state.stop_loss_price = "185.00".into();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    // ── symbol format ────────────────────────────────────────────────────────

    #[test]
    fn tickers_class_shares_and_crypto_pairs_are_valid_symbols() {
        for ok in [
            "A", "AAPL", "aapl", "GOOGL", "BRK.B", "BF.B", "BTC/USD", "ETH/USD", "DOGE/USD", "SPY",
            "T",
        ] {
            assert!(is_valid_symbol(ok), "{ok} should be valid");
        }
    }

    #[test]
    fn malformed_symbols_are_rejected() {
        for bad in [
            "",
            " ",
            "AAPL ",
            " AAPL",
            "A B",
            "AAPL!",
            "$AAPL",
            "AAPL,TSLA",
            "/USD",
            "BTC/",
            "BTC//USD",
            "BTC/USD/EUR",
            ".A",
            "A.",
            "A..B",
            "ABCDEFGHIJK",
            "BTC/ABCDEFGHIJK",
            "ÀAPL",
            "AAPL\n",
            "A-B",
            "AAPL/",
        ] {
            assert!(!is_valid_symbol(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn validate_names_the_malformed_symbol() {
        let mut state = base_state();
        state.symbol = "AA PL".into();
        let msg = validate(&state, dec!(10000.0), true, false).unwrap();
        assert!(msg.contains("'AA PL'"), "{msg}");
        assert!(msg.contains("not a valid symbol"), "{msg}");
    }

    #[test]
    fn validate_still_reports_an_empty_symbol_as_empty() {
        let mut state = base_state();
        state.symbol = "  ".into();
        assert_eq!(
            validate(&state, dec!(10000.0), true, false),
            Some("Symbol cannot be empty".into())
        );
    }

    #[test]
    fn validate_accepts_class_shares_and_crypto_pairs() {
        let mut state = base_state();
        state.symbol = "BRK.B".into();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
        state.symbol = "BTC/USD".into();
        assert_eq!(validate(&state, dec!(10000.0), true, false), None);
    }

    #[test]
    fn zero_quantity_is_still_a_hard_failure() {
        let mut state = base_state();
        state.qty_input = "0".into();
        assert_eq!(
            validate(&state, dec!(10000.0), true, false),
            Some("Quantity must be greater than zero".into())
        );
    }

    // ── preflight: PDT ───────────────────────────────────────────────────────

    fn ctx() -> Preflight {
        Preflight {
            buying_power: Some(dec!(10000.0)),
            equity: Some(dec!(10000.0)),
            clock_known: true,
            same_day_round_trip: true,
            ..Default::default()
        }
    }

    fn warnings(state: &OrderEntryState, c: &Preflight) -> Vec<String> {
        preflight(state, c).warnings
    }

    #[test]
    fn absent_pdt_fields_mean_no_warning() {
        let c = Preflight {
            daytrade_count: None,
            pattern_day_trader: None,
            ..ctx()
        };
        assert_eq!(preflight(&base_state(), &c), Findings::default());
    }

    #[test]
    fn a_low_day_trade_count_does_not_warn() {
        for n in 0..3 {
            let c = Preflight {
                daytrade_count: Some(n),
                ..ctx()
            };
            assert!(warnings(&base_state(), &c).is_empty(), "count {n}");
        }
    }

    #[test]
    fn the_third_day_trade_warns_that_the_next_would_flag_the_account() {
        let c = Preflight {
            daytrade_count: Some(3),
            ..ctx()
        };
        let w = warnings(&base_state(), &c);
        assert_eq!(w.len(), 1);
        assert!(w[0].starts_with("3 day trades"), "{}", w[0]);
        assert!(w[0].contains("could flag"), "{}", w[0]);
    }

    #[test]
    fn being_over_the_day_trade_limit_warns_differently() {
        let c = Preflight {
            daytrade_count: Some(5),
            ..ctx()
        };
        let w = warnings(&base_state(), &c);
        assert!(w[0].starts_with("5 day trades"), "{}", w[0]);
        assert!(w[0].contains("already over"), "{}", w[0]);
    }

    #[test]
    fn a_flagged_account_under_25k_warns_with_its_equity() {
        let c = Preflight {
            pattern_day_trader: Some(true),
            equity: Some(dec!(12345.67)),
            ..ctx()
        };
        let w = warnings(&base_state(), &c);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("pattern day trader"), "{}", w[0]);
        assert!(w[0].contains("$12345.67"), "{}", w[0]);
    }

    #[test]
    fn a_flagged_account_prefers_the_flag_message_over_the_count() {
        let c = Preflight {
            pattern_day_trader: Some(true),
            daytrade_count: Some(4),
            ..ctx()
        };
        assert_eq!(warnings(&base_state(), &c).len(), 1);
    }

    #[test]
    fn a_flagged_account_with_25k_or_more_does_not_warn() {
        let c = Preflight {
            pattern_day_trader: Some(true),
            equity: Some(dec!(25000.0)),
            daytrade_count: Some(4),
            ..ctx()
        };
        assert!(warnings(&base_state(), &c).is_empty());
    }

    #[test]
    fn the_flag_alone_with_unknown_equity_does_not_warn() {
        let c = Preflight {
            pattern_day_trader: Some(true),
            equity: None,
            ..ctx()
        };
        assert!(warnings(&base_state(), &c).is_empty());
    }

    #[test]
    fn a_high_count_with_unknown_equity_still_warns() {
        let c = Preflight {
            daytrade_count: Some(3),
            equity: None,
            ..ctx()
        };
        assert_eq!(warnings(&base_state(), &c).len(), 1);
    }

    #[test]
    fn a_flag_set_to_false_does_not_warn() {
        let c = Preflight {
            pattern_day_trader: Some(false),
            ..ctx()
        };
        assert!(warnings(&base_state(), &c).is_empty());
    }

    #[test]
    fn pdt_only_matters_when_the_order_completes_a_same_day_round_trip() {
        let c = Preflight {
            daytrade_count: Some(3),
            pattern_day_trader: Some(true),
            same_day_round_trip: false,
            ..ctx()
        };
        assert!(warnings(&base_state(), &c).is_empty());
    }

    // ── preflight: market order total ────────────────────────────────────────

    fn market_ctx() -> Preflight {
        Preflight {
            same_day_round_trip: false,
            last_price: Some(dec!(100.0)),
            ..ctx()
        }
    }

    #[test]
    fn a_market_buy_over_buying_power_warns_with_the_estimate() {
        let mut state = base_market_state();
        state.qty_input = "200".into(); // 200 × $100 = $20,000 > $10,000
        let c = market_ctx();
        let w = warnings(&state, &c);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("$20000.00"), "{}", w[0]);
        assert!(w[0].contains("200 × last $100.00"), "{}", w[0]);
        assert!(w[0].contains("$10000.00"), "{}", w[0]);
    }

    #[test]
    fn a_market_buy_within_buying_power_is_clean() {
        let state = base_market_state(); // 10 × $100
        assert_eq!(preflight(&state, &market_ctx()), Findings::default());
    }

    #[test]
    fn a_market_buy_exactly_at_buying_power_is_clean() {
        let mut state = base_market_state();
        state.qty_input = "100".into(); // $10,000
        assert!(warnings(&state, &market_ctx()).is_empty());
    }

    #[test]
    fn market_sell_short_is_checked_like_a_buy() {
        let mut state = base_market_state();
        state.side = OrderSide::SellShort;
        state.qty_input = "200".into();
        assert_eq!(warnings(&state, &market_ctx()).len(), 1);
    }

    #[test]
    fn a_market_sell_does_not_spend_buying_power() {
        let mut state = base_market_state();
        state.side = OrderSide::Sell;
        state.qty_input = "10000".into();
        assert_eq!(preflight(&state, &market_ctx()), Findings::default());
    }

    #[test]
    fn a_market_order_without_a_known_price_says_it_could_not_check() {
        let c = Preflight {
            last_price: None,
            ..market_ctx()
        };
        let f = preflight(&base_market_state(), &c);
        assert!(f.warnings.is_empty());
        assert_eq!(f.notices.len(), 1);
        assert!(
            f.notices[0].contains("No recent price for AAPL"),
            "{:?}",
            f.notices
        );
    }

    #[test]
    fn a_market_order_without_a_quantity_has_nothing_to_estimate() {
        let mut state = base_market_state();
        state.qty_input.clear();
        let c = Preflight {
            last_price: None,
            ..market_ctx()
        };
        assert_eq!(preflight(&state, &c), Findings::default());
    }

    // ── preflight: notices for unavailable data ──────────────────────────────

    #[test]
    fn an_unknown_clock_is_reported_not_silently_assumed_open() {
        let c = Preflight {
            clock_known: false,
            ..market_ctx()
        };
        let f = preflight(&base_market_state(), &c);
        assert_eq!(f.notices.len(), 1);
        assert!(
            f.notices[0].contains("clock unavailable"),
            "{:?}",
            f.notices
        );
        assert!(f.warnings.is_empty(), "a notice never blocks");
    }

    #[test]
    fn unknown_buying_power_is_reported_for_a_market_buy() {
        let c = Preflight {
            buying_power: None,
            ..market_ctx()
        };
        let f = preflight(&base_market_state(), &c);
        assert_eq!(f.notices.len(), 1);
        assert!(
            f.notices[0].contains("Buying power unavailable"),
            "{:?}",
            f.notices
        );
    }

    #[test]
    fn unknown_buying_power_is_reported_for_a_limit_buy() {
        let c = Preflight {
            buying_power: None,
            ..ctx()
        };
        let mut c = c;
        c.same_day_round_trip = false;
        let f = preflight(&base_state(), &c);
        assert_eq!(f.notices.len(), 1);
        assert!(
            f.notices[0].contains("Buying power unavailable"),
            "{:?}",
            f.notices
        );
    }

    #[test]
    fn unknown_buying_power_is_not_mentioned_when_no_total_is_checked() {
        let mut c = ctx();
        c.buying_power = None;
        c.same_day_round_trip = false;
        let mut sell = base_state();
        sell.side = OrderSide::Sell;
        assert!(preflight(&sell, &c).notices.is_empty());
        let mut no_qty = base_state();
        no_qty.qty_input.clear();
        assert!(preflight(&no_qty, &c).notices.is_empty());
        let stop = base_stop_state();
        assert!(preflight(&stop, &c).notices.is_empty());
    }

    // ── gather ───────────────────────────────────────────────────────────────

    use crate::app::test_helpers::{make_order, make_test_app};
    use crate::types::{AccountInfo, MarketClock, Quote, Snapshot, SnapshotTrade};

    fn filled(symbol: &str, side: &str, at: &str) -> crate::types::Order {
        let mut o = make_order("o1", "filled");
        o.symbol = symbol.into();
        o.side = side.into();
        o.filled_qty = dec!(5);
        o.filled_at = Some(at.into());
        o
    }

    fn clock_at(now: &str) -> MarketClock {
        MarketClock {
            is_open: true,
            timestamp: now.into(),
            next_open: "2026-12-03T14:30:00Z".into(),
            next_close: "2026-12-02T21:00:00Z".into(),
        }
    }

    #[test]
    fn gather_with_nothing_loaded_knows_nothing() {
        let app = make_test_app();
        let g = Preflight::gather(&app, &base_state());
        assert_eq!(
            g,
            Preflight {
                clock_known: false,
                ..Default::default()
            }
        );
    }

    #[test]
    fn gather_reads_the_account_fields() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            buying_power: dec!(5000.50),
            equity: dec!(12000),
            daytrade_count: Some(2),
            pattern_day_trader: Some(false),
            ..Default::default()
        });
        let g = Preflight::gather(&app, &base_state());
        assert_eq!(g.buying_power, Some(dec!(5000.5)));
        assert_eq!(g.equity, Some(dec!(12000.0)));
        assert_eq!(g.daytrade_count, Some(2));
        assert_eq!(g.pattern_day_trader, Some(false));
    }

    #[test]
    fn gather_prefers_the_ask_then_the_bid_then_the_last_trade() {
        let mut app = make_test_app();
        let quote = |ap, bp| Quote {
            symbol: "AAPL".into(),
            ap,
            bp,
            ..Default::default()
        };
        app.snapshots.insert(
            "AAPL".into(),
            Snapshot {
                latest_trade: Some(SnapshotTrade { p: 99.0 }),
                ..Default::default()
            },
        );
        assert_eq!(
            Preflight::gather(&app, &base_state()).last_price,
            Some(dec!(99.0))
        );
        app.quotes.insert("AAPL".into(), quote(None, Some(101.0)));
        assert_eq!(
            Preflight::gather(&app, &base_state()).last_price,
            Some(dec!(101.0))
        );
        app.quotes
            .insert("AAPL".into(), quote(Some(102.0), Some(101.0)));
        assert_eq!(
            Preflight::gather(&app, &base_state()).last_price,
            Some(dec!(102.0))
        );
        // A zero ask (no quote yet) is not a price.
        app.quotes.insert("AAPL".into(), quote(Some(0.0), None));
        assert_eq!(
            Preflight::gather(&app, &base_state()).last_price,
            Some(dec!(99.0))
        );
    }

    #[test]
    fn gather_matches_the_symbol_case_insensitively_and_ignores_spaces() {
        let mut app = make_test_app();
        app.quotes.insert(
            "AAPL".into(),
            Quote {
                symbol: "AAPL".into(),
                ap: Some(150.0),
                ..Default::default()
            },
        );
        let mut state = base_state();
        state.symbol = " aapl ".into();
        assert_eq!(
            Preflight::gather(&app, &state).last_price,
            Some(dec!(150.0))
        );
    }

    #[test]
    fn gather_knows_when_the_clock_is_loaded() {
        let mut app = make_test_app();
        app.clock = Some(clock_at("2026-12-02T15:00:00Z"));
        assert!(Preflight::gather(&app, &base_state()).clock_known);
    }

    #[test]
    fn an_opposite_fill_today_makes_a_same_day_round_trip() {
        let mut app = make_test_app();
        app.clock = Some(clock_at("2026-12-02T18:00:00Z"));
        app.orders = vec![filled("AAPL", "buy", "2026-12-02T15:00:00Z")];
        let mut sell = base_state();
        sell.side = OrderSide::Sell;
        assert!(Preflight::gather(&app, &sell).same_day_round_trip);
        // A buy after a buy is not a round trip.
        assert!(!Preflight::gather(&app, &base_state()).same_day_round_trip);
    }

    #[test]
    fn selling_short_after_buying_today_counts_and_buying_after_selling_does_too() {
        let mut app = make_test_app();
        app.clock = Some(clock_at("2026-12-02T18:00:00Z"));
        app.orders = vec![filled("AAPL", "buy", "2026-12-02T15:00:00Z")];
        let mut short = base_state();
        short.side = OrderSide::SellShort;
        assert!(Preflight::gather(&app, &short).same_day_round_trip);

        app.orders = vec![filled("AAPL", "sell", "2026-12-02T15:00:00Z")];
        assert!(Preflight::gather(&app, &base_state()).same_day_round_trip);
    }

    #[test]
    fn yesterdays_fills_other_symbols_and_unfilled_orders_do_not_count() {
        let mut app = make_test_app();
        app.clock = Some(clock_at("2026-12-02T18:00:00Z"));
        let mut sell = base_state();
        sell.side = OrderSide::Sell;

        app.orders = vec![filled("AAPL", "buy", "2026-12-01T15:00:00Z")];
        assert!(
            !Preflight::gather(&app, &sell).same_day_round_trip,
            "yesterday"
        );

        app.orders = vec![filled("TSLA", "buy", "2026-12-02T15:00:00Z")];
        assert!(
            !Preflight::gather(&app, &sell).same_day_round_trip,
            "other symbol"
        );

        let mut unfilled = filled("AAPL", "buy", "2026-12-02T15:00:00Z");
        unfilled.filled_qty = dec!(0);
        app.orders = vec![unfilled];
        assert!(
            !Preflight::gather(&app, &sell).same_day_round_trip,
            "unfilled"
        );

        let mut no_time = filled("AAPL", "buy", "x");
        no_time.filled_at = None;
        let mut bad_time = filled("AAPL", "buy", "not a time");
        bad_time.filled_at = Some("not a time".into());
        app.orders = vec![no_time, bad_time];
        assert!(
            !Preflight::gather(&app, &sell).same_day_round_trip,
            "unreadable"
        );
    }

    #[test]
    fn the_trading_day_follows_eastern_time_not_utc() {
        let t = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        // 8 pm Eastern is already the next day in UTC but is still the same trading day.
        assert_eq!(
            trading_date(t("2026-12-03T01:00:00Z")),
            trading_date(t("2026-12-02T15:00:00Z"))
        );
        // Early the next morning Eastern is a new day.
        assert_ne!(
            trading_date(t("2026-12-03T11:00:00Z")),
            trading_date(t("2026-12-02T15:00:00Z"))
        );
    }

    #[test]
    fn an_after_hours_fill_and_a_next_morning_order_are_different_days() {
        let mut app = make_test_app();
        app.clock = Some(clock_at("2026-12-03T14:00:00Z")); // 9 am Eastern
        app.orders = vec![filled("AAPL", "buy", "2026-12-03T00:30:00Z")]; // 7:30 pm Eastern yesterday
        let mut sell = base_state();
        sell.side = OrderSide::Sell;
        assert!(!Preflight::gather(&app, &sell).same_day_round_trip);
    }

    #[test]
    fn without_a_clock_today_is_the_system_date() {
        let mut app = make_test_app();
        let now = Utc::now().to_rfc3339();
        app.orders = vec![filled("AAPL", "buy", &now)];
        let mut sell = base_state();
        sell.side = OrderSide::Sell;
        assert!(Preflight::gather(&app, &sell).same_day_round_trip);
    }

    // ── exact amounts ────────────────────────────────────────────────────────

    #[test]
    fn partial_decimals_typed_in_the_form_are_accepted() {
        for qty in ["5.", ".5", "0.000001", "007"] {
            let mut state = base_state();
            state.qty_input = qty.into();
            assert_eq!(
                validate(&state, dec!(10000), true, false),
                None,
                "qty {qty:?}"
            );
        }
    }

    #[test]
    fn a_lone_dot_or_an_overflowing_amount_is_not_a_number() {
        for qty in [".", "99999999999999999999999999999"] {
            let mut state = base_state();
            state.qty_input = qty.into();
            assert_eq!(
                validate(&state, dec!(10000), true, false),
                Some("Quantity is not a valid number".into()),
                "qty {qty:?}"
            );
        }
    }

    #[test]
    fn the_total_check_is_exact_to_the_cent() {
        // 3 x 33.33 = 99.99 exactly; as f64 products this kind of total can
        // land a hair either side of the limit.
        let mut state = base_state();
        state.qty_input = "3".into();
        state.price_input = "33.33".into();
        assert_eq!(validate(&state, dec!(99.99), true, false), None);
        assert!(validate(&state, dec!(99.98), true, false).is_some());
    }

    #[test]
    fn the_total_in_the_message_is_rounded_not_truncated() {
        let mut state = base_state();
        state.qty_input = "3".into();
        state.price_input = "0.3335".into(); // total 1.0005
        let msg = validate(&state, dec!(1), true, false).expect("over buying power");
        assert!(msg.contains("$1.00"), "{msg}");
        let mut state = base_state();
        state.qty_input = "1".into();
        state.price_input = "10.999".into();
        let msg = validate(&state, dec!(5), true, false).expect("over buying power");
        assert!(msg.contains("$11.00"), "rounds up, not 10.99: {msg}");
    }
}
