//! CSV export of the account's positions and trade history.
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, SecondsFormat};

use crate::logging::expand_tilde;
use crate::prefs::ExportSection;
use crate::trades::Trade;
use crate::types::Position;

/// Column header of a snapshot file.
pub const CSV_HEADER: &str =
    "timestamp,symbol,qty,market_value,avg_cost,unrealized_pl,unrealized_plpc,current_price";

/// Quote `field` if it holds a comma, quote or line break (RFC 4180).
fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Render `positions` as CSV, every row carrying the same `timestamp`.
///
/// Amounts are written exactly as Alpaca returned them: a [`Decimal`] keeps
/// the scale it was parsed with, so `"150.00"` stays `150.00` and nothing is
/// lost to floating point.
///
/// [`Decimal`]: rust_decimal::Decimal
pub fn positions_csv(positions: &[Position], timestamp: &str) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    for p in positions {
        let row = [
            timestamp.to_string(),
            p.symbol.clone(),
            p.qty.to_string(),
            p.market_value.to_string(),
            p.avg_entry_price.to_string(),
            p.unrealized_pl.to_string(),
            p.unrealized_plpc.to_string(),
            p.current_price.to_string(),
        ];
        let row: Vec<String> = row.iter().map(|f| csv_field(f)).collect();
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// Column header of a trade history file.
pub const TRADES_CSV_HEADER: &str = "date,symbol,side,qty,avg_fill,realized_pl";

/// Render `trades` as CSV, in the order given.
///
/// Quantities and prices are written as parsed from Alpaca; `realized_pl` is
/// rounded to cents and left empty for trades that only opened a position.
pub fn trades_csv(trades: &[&Trade]) -> String {
    let mut out = String::from(TRADES_CSV_HEADER);
    out.push('\n');
    for t in trades {
        let row = [
            t.date.to_string(),
            t.symbol.clone(),
            t.side.clone(),
            t.qty.to_string(),
            t.avg_fill.to_string(),
            t.pnl.map(crate::types::format_cents).unwrap_or_default(),
        ];
        let row: Vec<String> = row.iter().map(|f| csv_field(f)).collect();
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// `<dir>/trades_YYYY-MM-DD_HH-MM-SS.csv` for the local time `now`.
pub fn trades_path(dir: &Path, now: DateTime<Local>) -> PathBuf {
    dir.join(now.format("trades_%Y-%m-%d_%H-%M-%S.csv").to_string())
}

/// Write `trades` into the configured snapshot directory, creating it if
/// needed, and return the file's path.
///
/// # Errors
///
/// Fails when there are no trades, no directory can be determined, or the
/// file cannot be written.
pub fn export_trades(
    cfg: &ExportSection,
    trades: &[&Trade],
    now: DateTime<Local>,
) -> Result<PathBuf> {
    if trades.is_empty() {
        bail!("no trades to export");
    }
    let dir = snapshot_dir(cfg).context("could not determine a snapshot directory")?;
    let path = trades_path(&dir, now);
    ensure_parent_dir(&path)?;
    write_private(&path, &trades_csv(trades))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// The platform's default snapshot directory: `alpaca-trader/snapshots` under
/// the user data directory (`~/.local/share` on Linux,
/// `~/Library/Application Support` on macOS, `%APPDATA%` on Windows).
pub fn default_snapshot_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("alpaca-trader").join("snapshots"))
}

/// The directory snapshots are written to: the configured one with `~`
/// expanded, otherwise [`default_snapshot_dir`].
pub fn snapshot_dir(cfg: &ExportSection) -> Option<PathBuf> {
    match &cfg.csv_snapshot_dir {
        Some(dir) => Some(expand_tilde(dir, dirs::home_dir().as_deref())),
        None => default_snapshot_dir(),
    }
}

/// `<dir>/YYYY-MM-DD_HH-MM-SS.csv` for the local time `now`.
pub fn snapshot_path(dir: &Path, now: DateTime<Local>) -> PathBuf {
    dir.join(now.format("%Y-%m-%d_%H-%M-%S.csv").to_string())
}

/// Write `contents` to `path`, replacing any file there. On Unix a new file
/// is readable by its owner only, since it holds account data.
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(contents.as_bytes())
}

/// Create the directory `path` lives in. A bare file name has none to create.
fn ensure_parent_dir(path: &Path) -> Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display())),
        _ => Ok(()),
    }
}

/// Write a snapshot of `positions` to `path`, creating missing directories.
pub fn write_positions_csv(
    positions: &[Position],
    path: &Path,
    now: DateTime<Local>,
) -> Result<()> {
    ensure_parent_dir(path)?;
    let timestamp = now.to_rfc3339_opts(SecondsFormat::Secs, false);
    write_private(path, &positions_csv(positions, &timestamp))
        .with_context(|| format!("writing {}", path.display()))
}

/// Write a timestamped snapshot into the configured snapshot directory and
/// return the file's path.
///
/// # Errors
///
/// Fails when there are no positions, no directory can be determined, or the
/// file cannot be written.
pub fn export_positions(
    cfg: &ExportSection,
    positions: &[Position],
    now: DateTime<Local>,
) -> Result<PathBuf> {
    if positions.is_empty() {
        bail!("no positions to export");
    }
    let dir = snapshot_dir(cfg).context("could not determine a snapshot directory")?;
    let path = snapshot_path(&dir, now);
    write_positions_csv(positions, &path, now)?;
    Ok(path)
}

/// The snapshot to take when the app quits: `None` when
/// `csv_snapshot_on_exit` is off or there are no positions (no empty files).
pub fn snapshot_on_exit(
    cfg: &ExportSection,
    positions: &[Position],
    now: DateTime<Local>,
) -> Option<Result<PathBuf>> {
    if cfg.csv_snapshot_on_exit && !positions.is_empty() {
        Some(export_positions(cfg, positions, now))
    } else {
        None
    }
}

/// `path` for display, with the home directory shortened to `~`.
pub fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rust_decimal_macros::dec;

    fn position(symbol: &str) -> Position {
        Position {
            symbol: symbol.into(),
            qty: dec!(10),
            avg_entry_price: dec!(150.00),
            current_price: dec!(155.50),
            market_value: dec!(1555.00),
            unrealized_pl: dec!(55.00),
            unrealized_plpc: dec!(0.0366666667),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }
    }

    fn noon() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 30, 9, 5, 7).unwrap()
    }

    fn cfg_in(dir: &Path) -> ExportSection {
        ExportSection {
            csv_snapshot_on_exit: true,
            csv_snapshot_dir: Some(dir.to_path_buf()),
        }
    }

    // ── positions_csv ────────────────────────────────────────────────────────

    #[test]
    fn csv_has_the_documented_header_and_column_order() {
        let csv = positions_csv(&[position("AAPL")], "T");
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("timestamp,symbol,qty,market_value,avg_cost,unrealized_pl,unrealized_plpc,current_price")
        );
        // avg_cost is the average entry price.
        assert_eq!(
            lines.next(),
            Some("T,AAPL,10,1555.00,150.00,55.00,0.0366666667,155.50")
        );
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn csv_repeats_the_same_timestamp_on_every_row() {
        let csv = positions_csv(
            &[position("AAPL"), position("TSLA")],
            "2026-11-30T09:05:07-06:00",
        );
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .all(|r| r.starts_with("2026-11-30T09:05:07-06:00,")));
    }

    #[test]
    fn csv_with_no_positions_is_just_the_header() {
        assert_eq!(positions_csv(&[], "T"), format!("{CSV_HEADER}\n"));
    }

    #[test]
    fn csv_quotes_fields_with_commas_quotes_or_line_breaks() {
        assert_eq!(csv_field("BRK.B"), "BRK.B");
        assert_eq!(csv_field("BTC/USD"), "BTC/USD");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("a\nb"), "\"a\nb\"");
        let csv = positions_csv(&[position("A,B")], "T");
        assert!(csv.contains(",\"A,B\","), "got: {csv}");
    }

    // ── paths ────────────────────────────────────────────────────────────────

    #[test]
    fn snapshot_path_is_dated_to_the_second() {
        let p = snapshot_path(Path::new("/snaps"), noon());
        assert_eq!(p, Path::new("/snaps").join("2026-11-30_09-05-07.csv"));
    }

    #[test]
    fn default_snapshot_dir_is_under_the_user_data_dir() {
        let ok = default_snapshot_dir()
            .is_none_or(|dir| dir.ends_with(Path::new("alpaca-trader").join("snapshots")));
        assert!(ok);
    }

    #[test]
    fn snapshot_dir_uses_the_default_when_unconfigured() {
        assert_eq!(
            snapshot_dir(&ExportSection::default()),
            default_snapshot_dir()
        );
    }

    #[test]
    fn snapshot_dir_expands_a_leading_tilde_and_keeps_other_paths() {
        let abs = std::env::temp_dir().join("snaps");
        assert_eq!(snapshot_dir(&cfg_in(&abs)), Some(abs));

        let tilde = ExportSection {
            csv_snapshot_dir: Some(PathBuf::from("~/trading/logs")),
            ..ExportSection::default()
        };
        let expected = dirs::home_dir().map_or(PathBuf::from("~/trading/logs"), |home| {
            home.join("trading").join("logs")
        });
        assert_eq!(snapshot_dir(&tilde), Some(expected));
    }

    #[test]
    fn display_path_shortens_the_home_directory() {
        let home = Path::new("home").join("me");
        let inside = home.join("snaps").join("a.csv");
        assert_eq!(
            display_path(&inside, Some(&home)),
            Path::new("~")
                .join("snaps")
                .join("a.csv")
                .display()
                .to_string()
        );
        let outside = Path::new("other").join("a.csv");
        assert_eq!(
            display_path(&outside, Some(&home)),
            outside.display().to_string()
        );
        assert_eq!(display_path(&inside, None), inside.display().to_string());
    }

    // ── writing ──────────────────────────────────────────────────────────────

    #[test]
    fn write_creates_missing_directories_and_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a").join("b").join("snap.csv");
        write_positions_csv(&[position("AAPL")], &path, noon()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(CSV_HEADER));
        assert!(text.contains(",AAPL,10,1555.00,150.00,55.00,0.0366666667,155.50"));
        assert!(text.contains("2026-11-30T09:05:07"), "got: {text}");
    }

    #[test]
    fn write_replaces_an_existing_file_completely() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("snap.csv");
        std::fs::write(&path, "x".repeat(10_000)).unwrap();
        write_positions_csv(&[position("AAPL")], &path, noon()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains('x'), "old content must be truncated away");
    }

    #[cfg(unix)]
    #[test]
    fn a_new_snapshot_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("snap.csv");
        write_positions_csv(&[position("AAPL")], &path, noon()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn write_reports_which_path_failed() {
        let tmp = tempfile::tempdir().unwrap();
        // A directory where the file should go.
        let err = write_positions_csv(&[position("AAPL")], tmp.path(), noon()).unwrap_err();
        assert!(format!("{err:#}").contains("writing"), "got: {err:#}");

        // A file where a parent directory should go.
        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        let err =
            write_positions_csv(&[position("AAPL")], &file.join("snap.csv"), noon()).unwrap_err();
        assert!(format!("{err:#}").contains("creating"), "got: {err:#}");
    }

    #[test]
    fn a_bare_file_name_has_no_directory_to_create() {
        // Checked directly so nothing is written into the working directory.
        assert!(ensure_parent_dir(Path::new("snap.csv")).is_ok());
        assert!(ensure_parent_dir(Path::new("")).is_ok());
    }

    // ── export_positions / snapshot_on_exit ──────────────────────────────────

    #[test]
    fn export_writes_a_timestamped_file_into_the_configured_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("snaps");
        let path = export_positions(&cfg_in(&dir), &[position("AAPL")], noon()).unwrap();
        assert_eq!(path, dir.join("2026-11-30_09-05-07.csv"));
        assert!(path.exists());
    }

    #[test]
    fn export_refuses_to_write_an_empty_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let err = export_positions(&cfg_in(tmp.path()), &[], noon()).unwrap_err();
        assert!(err.to_string().contains("no positions"), "got: {err}");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn snapshot_on_exit_is_off_by_default_and_skips_empty_portfolios() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = cfg_in(tmp.path());

        cfg.csv_snapshot_on_exit = false;
        assert!(snapshot_on_exit(&cfg, &[position("AAPL")], noon()).is_none());

        cfg.csv_snapshot_on_exit = true;
        assert!(snapshot_on_exit(&cfg, &[], noon()).is_none());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);

        let written = snapshot_on_exit(&cfg, &[position("AAPL")], noon())
            .expect("enabled with positions")
            .unwrap();
        assert!(written.exists());
    }
    // ── trade history ────────────────────────────────────────────────────────

    fn trade(symbol: &str, side: &str, pnl: Option<rust_decimal::Decimal>) -> Trade {
        let at = chrono::Utc.with_ymd_and_hms(2026, 3, 2, 15, 0, 0).unwrap();
        Trade {
            filled_at: at,
            date: at.date_naive(),
            symbol: symbol.into(),
            side: side.into(),
            qty: dec!(10),
            avg_fill: dec!(150.25),
            pnl,
        }
    }

    #[test]
    fn trades_csv_has_the_documented_header_and_rounds_pnl_to_cents() {
        let t = trade("AAPL", "sell", Some(dec!(12.3456)));
        let csv = trades_csv(&[&t]);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("date,symbol,side,qty,avg_fill,realized_pl")
        );
        assert_eq!(lines.next(), Some("2026-03-02,AAPL,sell,10,150.25,12.35"));
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn trades_csv_leaves_pnl_empty_for_opening_trades_and_keeps_losses_signed() {
        let open = trade("AAPL", "buy", None);
        let loss = trade("TSLA", "sell", Some(dec!(-4.5)));
        let csv = trades_csv(&[&open, &loss]);
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(rows[0], "2026-03-02,AAPL,buy,10,150.25,");
        assert_eq!(rows[1], "2026-03-02,TSLA,sell,10,150.25,-4.50");
    }

    #[test]
    fn trades_csv_keeps_the_order_given_and_quotes_awkward_symbols() {
        let a = trade("B,C", "buy", None);
        let b = trade("AAPL", "buy", None);
        let csv = trades_csv(&[&a, &b]);
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert!(rows[0].contains("\"B,C\""), "{}", rows[0]);
        assert!(rows[1].contains("AAPL"));
    }

    #[test]
    fn trades_csv_of_nothing_is_just_the_header() {
        assert_eq!(trades_csv(&[]), format!("{TRADES_CSV_HEADER}\n"));
    }

    #[test]
    fn trades_path_is_prefixed_and_dated_to_the_second() {
        let p = trades_path(Path::new("/snaps"), noon());
        assert_eq!(
            p,
            Path::new("/snaps").join("trades_2026-11-30_09-05-07.csv")
        );
    }

    #[test]
    fn export_trades_writes_a_file_next_to_the_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nested");
        let t = trade("AAPL", "sell", Some(dec!(5.0)));
        let path = export_trades(&cfg_in(&dir), &[&t], noon()).unwrap();
        assert_eq!(path, dir.join("trades_2026-11-30_09-05-07.csv"));
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(written, trades_csv(&[&t]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "account data is owner-only");
        }
    }

    #[test]
    fn export_trades_refuses_to_write_an_empty_file() {
        let tmp = tempfile::tempdir().unwrap();
        let err = export_trades(&cfg_in(tmp.path()), &[], noon()).unwrap_err();
        assert!(err.to_string().contains("no trades"), "{err}");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn export_trades_reports_an_unwritable_directory() {
        let tmp = tempfile::tempdir().unwrap();
        // A file where the directory should be.
        let blocker = tmp.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let t = trade("AAPL", "buy", None);
        assert!(export_trades(&cfg_in(&blocker.join("sub")), &[&t], noon()).is_err());
    }

    // ── exactness from the wire ──────────────────────────────────────────────

    #[test]
    fn the_csv_writes_amounts_exactly_as_alpaca_returned_them() {
        // Straight from a JSON response: scale, trailing zeros and precision
        // must survive the trip through Decimal and into the file.
        let json = r#"{"symbol":"AAPL","qty":"5.50","avg_entry_price":"100.0",
            "current_price":"120.000","market_value":"660.00","unrealized_pl":"110.0000",
            "unrealized_plpc":"0.2000","side":"long","asset_class":"us_equity"}"#;
        let p: Position = serde_json::from_str(json).unwrap();
        let csv = positions_csv(&[p], "T");
        assert_eq!(
            csv.lines().nth(1),
            Some("T,AAPL,5.50,660.00,100.0,110.0000,0.2000,120.000")
        );
    }

    #[test]
    fn a_whole_number_amount_is_not_given_a_decimal_point() {
        let json = r#"{"symbol":"AAPL","qty":"10","avg_entry_price":"100","current_price":"100",
            "market_value":"1000","unrealized_pl":"0","unrealized_plpc":"0","side":"long"}"#;
        let p: Position = serde_json::from_str(json).unwrap();
        assert_eq!(
            positions_csv(&[p], "T").lines().nth(1),
            Some("T,AAPL,10,1000,100,0,0,100")
        );
    }

    #[test]
    fn trade_amounts_keep_their_exact_precision_in_the_csv() {
        let mut t = trade("AAPL", "buy", None);
        t.qty = dec!(0.123456789);
        t.avg_fill = dec!(1234.5600);
        assert_eq!(
            trades_csv(&[&t]).lines().nth(1),
            Some("2026-03-02,AAPL,buy,0.123456789,1234.5600,")
        );
    }

    #[test]
    fn trade_pnl_in_the_csv_rounds_to_cents_not_truncates() {
        let t = trade("AAPL", "sell", Some(dec!(0.999)));
        assert_eq!(
            trades_csv(&[&t]).lines().nth(1),
            Some("2026-03-02,AAPL,sell,10,150.25,1.00")
        );
    }
}
