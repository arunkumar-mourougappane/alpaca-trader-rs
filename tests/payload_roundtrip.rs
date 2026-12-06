//! Round-trip serde tests against payloads shaped like Alpaca's documented
//! responses (see `tests/fixtures/README.md`).
//!
//! Each fixture is decoded into the library type, encoded again, and compared
//! with the original JSON: every field the type models must come back exactly
//! as it arrived, which is what keeps money amounts (`"107.00"`, not `107`)
//! and IDs intact.
use std::collections::{BTreeSet, HashMap};
use std::fmt::Debug;

use alpaca_trader_rs::types::{
    AccountInfo, Asset, BarsResponse, HistoricalBarsResponse, MarketClock, NewsResponse, Order,
    OrderId, PortfolioHistory, Position, Snapshot, Watchlist, WatchlistSummary,
};
use rust_decimal_macros::dec;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {path}: {e}"))
}

/// Every field present in `again` that is also in `original` must be equal,
/// recursively. Fields only in `original` are ones the type does not model.
fn assert_modelled_fields_preserved(original: &Value, again: &Value, at: &str) {
    match (original, again) {
        (Value::Object(o), Value::Object(a)) => {
            for (k, av) in a {
                if let Some(ov) = o.get(k) {
                    assert_modelled_fields_preserved(ov, av, &format!("{at}.{k}"));
                }
            }
        }
        (Value::Array(o), Value::Array(a)) => {
            assert_eq!(o.len(), a.len(), "{at}: array length");
            for (i, (ov, av)) in o.iter().zip(a).enumerate() {
                assert_modelled_fields_preserved(ov, av, &format!("{at}[{i}]"));
            }
        }
        // A null list is read as an empty one.
        (Value::Null, Value::Array(a)) => assert!(a.is_empty(), "{at}: null became {a:?}"),
        // JSON numbers: compare by value, not by integer-or-float spelling.
        (Value::Number(o), Value::Number(a)) => {
            assert_eq!(o.as_f64(), a.as_f64(), "{at}");
        }
        (o, a) => assert_eq!(o, a, "{at}"),
    }
}

/// Decode `name` into `T`, encode it back, decode that again, and check both
/// the typed value and the JSON survived. Returns the decoded value and the
/// re-encoded JSON.
fn roundtrip<T>(name: &str) -> (T, Value)
where
    T: DeserializeOwned + Serialize + PartialEq + Debug,
{
    let text = fixture(name);
    let original: Value = serde_json::from_str(&text).unwrap();
    let decoded: T = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "{name} does not decode into {}: {e}",
            std::any::type_name::<T>()
        )
    });
    let encoded = serde_json::to_value(&decoded).unwrap();
    let again: T = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded, again, "{name}: decode(encode(x)) != x");
    assert_modelled_fields_preserved(&original, &encoded, name);
    (decoded, encoded)
}

// ── account ───────────────────────────────────────────────────────────────────

#[test]
fn account_amounts_keep_their_exact_text() {
    let (a, json): (AccountInfo, _) = roundtrip("account.json");
    assert_eq!(a.buying_power, dec!(262113.632));
    assert_eq!(
        a.cash,
        dec!(-23140.2),
        "a margin account's cash is negative"
    );
    assert_eq!(a.equity, dec!(103820.56));
    assert_eq!(a.last_equity, Some(dec!(103529.24)));
    assert_eq!(a.short_market_value, Some(dec!(0)));
    assert_eq!(a.portfolio_value, Some(dec!(103820.56)));
    // Exact text, not a reformatted number.
    assert_eq!(json["buying_power"], "262113.632");
    assert_eq!(json["cash"], "-23140.2");
    assert_eq!(json["short_market_value"], "0");
    assert_eq!(a.account_number, "010203ABCD");
    assert_eq!(a.daytrade_count, Some(0));
    assert_eq!(a.pattern_day_trader, Some(false));
}

#[test]
fn day_pl_from_the_account_is_exact() {
    let (a, _): (AccountInfo, _) = roundtrip("account.json");
    assert_eq!(a.equity - a.last_equity.unwrap(), dec!(291.32));
}

#[test]
fn an_account_without_the_optional_fields_still_decodes() {
    let (a, json): (AccountInfo, _) = roundtrip("account_minimal.json");
    assert_eq!(a.last_equity, None);
    assert_eq!(a.short_market_value, None);
    assert_eq!(a.portfolio_value, None);
    assert_eq!(a.daytrade_count, None);
    assert_eq!(a.pattern_day_trader, None);
    assert_eq!(json["last_equity"], Value::Null);
}

// ── positions ─────────────────────────────────────────────────────────────────

#[test]
fn positions_keep_scale_sign_and_precision() {
    let (p, json): (Vec<Position>, _) = roundtrip("positions.json");
    assert_eq!(p.len(), 2);
    assert_eq!(p[0].avg_entry_price.to_string(), "100.0");
    assert_eq!(json[0]["avg_entry_price"], "100.0");
    assert_eq!(p[0].unrealized_plpc, dec!(0.20));
    assert_eq!(json[0]["unrealized_plpc"], "0.20");

    assert_eq!(
        p[1].qty,
        dec!(-2.5),
        "a short position has a negative quantity"
    );
    assert_eq!(json[1]["qty"], "-2.5");
    assert_eq!(json[1]["avg_entry_price"], "250.125");
    assert_eq!(json[1]["unrealized_plpc"], "0.0204899");
    assert_eq!(p[1].side, "short");
}

// ── orders ────────────────────────────────────────────────────────────────────

#[test]
fn an_open_limit_order_keeps_its_price_scale_and_its_nulls() {
    let (o, json): (Order, _) = roundtrip("order_limit_new.json");
    assert_eq!(o.id.to_string(), "61e69015-8549-4bfd-b9c3-01e75843f47d");
    assert_eq!(o.qty, Some(dec!(15)));
    assert_eq!(o.limit_price.unwrap().to_string(), "107.00");
    assert_eq!(json["limit_price"], "107.00");
    assert_eq!(o.notional, None);
    assert_eq!(o.filled_avg_price, None);
    assert_eq!(o.filled_qty, dec!(0));
    assert_eq!(o.status, "new");
}

#[test]
fn a_filled_market_order_keeps_four_decimal_fill_prices() {
    let (o, json): (Order, _) = roundtrip("order_market_filled.json");
    assert_eq!(o.filled_avg_price.unwrap().to_string(), "107.2345");
    assert_eq!(json["filled_avg_price"], "107.2345");
    assert_eq!(o.filled_qty, dec!(15));
    assert_eq!(o.limit_price, None);
    assert!(o.filled_at.is_some());
}

#[test]
fn a_resting_stop_order_keeps_its_stop_price_scale() {
    let (o, json): (Order, _) = roundtrip("order_stop_new.json");
    assert_eq!(o.order_type, "stop");
    assert_eq!(o.stop_price, Some(dec!(96.00)));
    assert_eq!(o.stop_price.unwrap().to_string(), "96.00");
    assert_eq!(
        json["stop_price"], "96.00",
        "written back as the same string"
    );
    assert_eq!(o.limit_price, None, "a plain stop has no limit price");
}

#[test]
fn orders_keep_their_client_order_id() {
    for name in [
        "order_limit_new.json",
        "order_market_filled.json",
        "order_stop_new.json",
    ] {
        let original: Value = serde_json::from_str(&fixture(name)).unwrap();
        let (order, _) = roundtrip::<Order>(name);
        let expected = original["client_order_id"].as_str();
        assert!(expected.is_some(), "{name}");
        assert_eq!(order.client_order_id.as_deref(), expected, "{name}");
    }
    // order_notional.json has no "client_order_id" key.
    let (order, _) = roundtrip::<Order>("order_notional.json");
    assert_eq!(order.client_order_id, None);
}

#[test]
fn orders_that_are_not_stops_have_no_stop_price() {
    for name in [
        "order_limit_new.json",
        "order_market_filled.json",
        "order_bracket.json",
    ] {
        let (o, json): (Order, _) = roundtrip(name);
        assert_eq!(o.stop_price, None, "{name}");
        assert_eq!(json["stop_price"], Value::Null, "{name}");
    }
}

#[test]
fn an_order_payload_without_a_stop_price_key_at_all_still_decodes() {
    // order_notional.json predates the field and has no "stop_price" key.
    let (o, json): (Order, _) = roundtrip("order_notional.json");
    assert_eq!(o.stop_price, None);
    assert_eq!(json["stop_price"], Value::Null);
}

#[test]
fn a_notional_order_has_no_quantity() {
    let (o, json): (Order, _) = roundtrip("order_notional.json");
    assert_eq!(o.qty, None);
    assert_eq!(o.notional, Some(dec!(500)));
    assert_eq!(json["notional"], "500");
    assert_eq!(json["qty"], Value::Null);
}

#[test]
fn a_bracket_order_decodes_and_ignores_its_legs() {
    let (o, _): (Order, _) = roundtrip("order_bracket.json");
    assert_eq!(
        o.id,
        "e4c3f7a1-8d2b-4f6e-a1c5-3b9d7e2f6a10"
            .parse::<OrderId>()
            .unwrap()
    );
    assert_eq!(o.limit_price, Some(dec!(150.00)));
}

#[test]
fn an_order_id_is_returned_in_the_form_alpaca_sent_it() {
    let (_, json): (Order, _) = roundtrip("order_limit_new.json");
    assert_eq!(json["id"], "61e69015-8549-4bfd-b9c3-01e75843f47d");
}

// ── watchlists and assets ─────────────────────────────────────────────────────

#[test]
fn an_asset_keeps_its_id_and_flags() {
    let (a, json): (Asset, _) = roundtrip("asset.json");
    assert_eq!(a.symbol, "AAPL");
    assert_eq!(json["id"], "904837e3-3b76-47ec-b432-046db621571b");
    assert!(a.tradable && a.shortable && a.fractionable && a.easy_to_borrow);
}

#[test]
fn a_watchlist_round_trips_with_its_assets_including_class_shares() {
    let (w, json): (Watchlist, _) = roundtrip("watchlist.json");
    assert_eq!(w.name, "Monday List");
    assert_eq!(w.assets.len(), 2);
    assert_eq!(w.assets[1].symbol, "BRK.B");
    assert!(!w.assets[1].shortable);
    assert_eq!(json["id"], "fb306e55-16d3-4118-8c3d-d1bc0f4e1e5d");
}

#[test]
fn a_watchlist_with_null_assets_is_empty() {
    let (w, json): (Watchlist, _) = roundtrip("watchlist_empty.json");
    assert!(w.assets.is_empty());
    assert_eq!(json["assets"], Value::Array(vec![]));
}

#[test]
fn the_watchlist_list_decodes_into_summaries() {
    let (w, _): (Vec<WatchlistSummary>, _) = roundtrip("watchlists.json");
    assert_eq!(w.len(), 2);
    assert_ne!(w[0].id, w[1].id);
    assert_eq!(w[1].name, "Empty");
}

// ── account-level data ────────────────────────────────────────────────────────

#[test]
fn the_clock_round_trips() {
    let (c, _): (MarketClock, _) = roundtrip("clock.json");
    assert!(!c.is_open);
    assert_eq!(c.next_open, "2022-02-01T09:30:00-05:00");
}

#[test]
fn portfolio_history_keeps_its_closed_market_gaps() {
    let (h, _): (PortfolioHistory, _) = roundtrip("portfolio_history.json");
    assert_eq!(
        h.equity,
        vec![Some(27423.73), None, Some(27408.19), Some(27401.61)]
    );
    assert_eq!(h.timestamp.len(), 4);
}

// ── market data ───────────────────────────────────────────────────────────────

#[test]
fn snapshots_round_trip_including_symbols_with_no_data() {
    let (s, _): (HashMap<String, Snapshot>, _) = roundtrip("snapshots.json");
    assert_eq!(s["AAPL"].latest_trade.as_ref().unwrap().p, 125.91);
    assert_eq!(s["AAPL"].daily_bar.as_ref().unwrap().c, 125.91);
    assert_eq!(s["AAPL"].prev_daily_bar.as_ref().unwrap().c, 126.85);
    assert!(s["TSLA"].latest_trade.is_none() && s["TSLA"].daily_bar.is_none());
}

#[test]
fn a_page_of_bars_keeps_its_token() {
    let (b, _): (HistoricalBarsResponse, _) = roundtrip("bars_page.json");
    assert_eq!(b.bars.len(), 2);
    assert_eq!(b.bars[0].timestamp, "2021-05-11T13:30:00Z");
    assert!(b.next_page_token.is_some());
    let (m, _): (BarsResponse, _) = roundtrip("bars_page.json");
    assert_eq!(m.bars.len(), 2);
}

#[test]
fn a_null_bars_page_is_an_empty_one() {
    let (b, json): (HistoricalBarsResponse, _) = roundtrip("bars_empty.json");
    assert!(b.bars.is_empty());
    assert_eq!(b.next_page_token, None);
    assert_eq!(json["bars"], Value::Array(vec![]));
}

#[test]
fn news_round_trips_with_and_without_links() {
    let (n, _): (NewsResponse, _) = roundtrip("news.json");
    assert_eq!(n.news.len(), 2);
    assert!(n.news[0].url.is_some());
    assert_eq!(n.news[1].url, None);
}

// ── the fixtures themselves ───────────────────────────────────────────────────

#[test]
fn every_fixture_is_exercised_by_a_test() {
    let used: BTreeSet<&str> = [
        "account.json",
        "account_minimal.json",
        "positions.json",
        "order_limit_new.json",
        "order_market_filled.json",
        "order_notional.json",
        "order_stop_new.json",
        "order_bracket.json",
        "asset.json",
        "watchlist.json",
        "watchlist_empty.json",
        "watchlists.json",
        "clock.json",
        "portfolio_history.json",
        "snapshots.json",
        "bars_page.json",
        "bars_empty.json",
        "news.json",
    ]
    .into_iter()
    .collect();
    let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".json"))
        .collect();
    let on_disk: BTreeSet<&str> = on_disk.iter().map(String::as_str).collect();
    assert_eq!(on_disk, used, "add a test for a new fixture, or delete it");
}

#[test]
fn the_checker_would_catch_a_money_amount_that_lost_its_scale() {
    // The comparison used above must itself be strict about strings.
    let original: Value = serde_json::json!({"limit_price": "107.00"});
    let lossy: Value = serde_json::json!({"limit_price": "107"});
    let caught = std::panic::catch_unwind(|| {
        assert_modelled_fields_preserved(&original, &lossy, "x");
    });
    assert!(caught.is_err(), "107.00 vs 107 must not pass");
}
