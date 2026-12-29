use std::io;
use std::sync::Arc;
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand};
use crossterm::{
    event::{EnableBracketedPaste, EnableMouseCapture},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use tokio::sync::{mpsc, watch, Notify};
use tokio_util::sync::CancellationToken;

use alpaca_trader_rs::{
    client::AlpacaClient,
    completions::{write_completions, Shell},
    config::{AlpacaConfig, AlpacaEnv},
    events::Event,
    logging::{LogFormat, LogLevel, LogSettings},
    prefs::AppPrefs,
};

/// Alpaca Markets TUI trading terminal.
///
/// Connects to the **live** account by default. Pass `--paper` to use the
/// paper-trading environment (simulated funds, no real money at risk).
#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Connect to the paper-trading environment (simulated funds).
    /// Omit to use the live account (real money — default).
    #[arg(long)]
    paper: bool,

    /// Simulate order submissions without sending them to Alpaca.
    ///
    /// All read-only operations (account info, positions, watchlist …) still
    /// use the configured environment. Only order submissions are intercepted
    /// and displayed as `[DRY-RUN]` in the UI without being transmitted.
    #[arg(long)]
    dry_run: bool,

    /// Delete stored keychain credentials for the given environment and exit.
    ///
    /// Example: `alpaca-trader --reset paper` or `alpaca-trader --reset live`
    #[arg(long, value_name = "ENV", value_parser = ["paper", "live"])]
    reset: Option<String>,

    /// Write logs to this file instead of the default log directory.
    ///
    /// Rotated daily (`<name>.YYYY-MM-DD`), keeping the last 5 files.
    /// Overrides `log_file` in the config file.
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::FilePath)]
    log_file: Option<std::path::PathBuf>,

    /// Log verbosity. Overrides `log_level` in the config file and `RUST_LOG`.
    #[arg(long, value_enum, value_name = "LEVEL")]
    log_level: Option<LogLevel>,

    /// Log line format: human-readable text or one JSON object per line.
    /// Overrides `log_format` in the config file.
    #[arg(long, value_enum, value_name = "FORMAT")]
    log_format: Option<LogFormat>,
}

#[derive(Subcommand)]
enum Commands {
    /// Print a shell completion script to stdout.
    ///
    /// Example: `alpaca-trader completions zsh > ~/.zsh/completions/_alpaca-trader`
    Completions {
        /// Shell to generate the script for.
        #[arg(value_enum)]
        shell: Shell,
    },
}

// Bridge library modules into the binary crate so sub-modules can use `crate::config` etc.
mod client {
    pub use alpaca_trader_rs::client::*;
}
mod commands {
    pub use alpaca_trader_rs::commands::*;
}
mod config {
    pub use alpaca_trader_rs::config::*;
}
mod events {
    pub use alpaca_trader_rs::events::*;
}
mod export {
    pub use alpaca_trader_rs::export::*;
}
mod market_hours {
    pub use alpaca_trader_rs::market_hours::*;
}
mod prefs {
    pub use alpaca_trader_rs::prefs::*;
}

mod trades {
    pub use alpaca_trader_rs::trades::*;
}
mod types {
    pub use alpaca_trader_rs::types::*;
}

mod app;
mod clipboard;
mod credentials;
mod equity_view;
mod handlers;
mod history;
mod input;
mod ui;
mod update;

use app::{App, WatchlistSelection};
use update::update;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    // `completions` only prints a script: no logging, config or credentials.
    if let Some(Commands::Completions { shell }) = args.command {
        write_completions(shell, &mut Args::command(), &mut io::stdout());
        return Ok(());
    }

    // Load .env in debug builds only; release builds rely solely on the OS keychain.
    #[cfg(debug_assertions)]
    dotenvy::dotenv().ok();

    // ── --reset: delete keychain credentials and exit ──────────────────────────
    if let Some(ref env_str) = args.reset {
        let env = if env_str == "paper" {
            AlpacaEnv::Paper
        } else {
            AlpacaEnv::Live
        };
        credentials::reset(env);
        return Ok(());
    }

    // ── Logging — must come before enable_raw_mode() ───────────────────────────
    // The config is read quietly first: the real load below logs warnings, so the
    // subscriber has to exist before it, yet the log file may be set in the config.
    let (log_settings, log_warnings) = LogSettings::resolve(
        args.log_file.clone(),
        args.log_level,
        args.log_format,
        &AppPrefs::load_quiet().app,
    );
    let _log_guard = alpaca_trader_rs::logging::init(&log_settings).unwrap_or_else(|e| {
        eprintln!("Warning: failed to initialise logging: {e:#}");
        // Return a no-op guard by creating a throwaway channel
        let (_, nb) = tracing_appender::non_blocking(std::io::sink());
        nb
    });
    for warning in log_warnings {
        tracing::warn!("{warning}");
    }

    // ── Load user preferences ──────────────────────────────────────────────────
    let prefs = AppPrefs::load();

    let env = if args.paper || prefs.app.default_env == "paper" {
        AlpacaEnv::Paper
    } else {
        AlpacaEnv::Live
    };

    // Resolve credentials before entering raw-mode (may print/prompt to terminal).
    let creds = credentials::resolve(env).map_err(|e| {
        tracing::error!(error = %e, "credential resolution failed");
        eprintln!("Error: {e}");
        e
    })?;

    let config = AlpacaConfig::from_credentials(creds)
        .map_err(|e| {
            tracing::error!(error = %e, "configuration error");
            eprintln!("Configuration error: {e}");
            e
        })?
        .with_dry_run(args.dry_run)
        .with_data_feed(prefs.stream.data_feed);

    tracing::info!(env = config.env_label(), "alpaca-trader starting");

    let client = Arc::new(
        AlpacaClient::with_proxy(config.clone(), &prefs.proxy).map_err(|e| {
            tracing::error!(error = %e, "proxy configuration error");
            eprintln!("Proxy configuration error: {e}");
            e
        })?,
    );
    let refresh_notify = Arc::new(Notify::new());

    // Command channel — sync update() → async command handler
    let (command_tx, command_rx) = mpsc::channel::<alpaca_trader_rs::commands::Command>(8);

    // Symbol watch channel — pushes watchlist symbols to the market stream
    let (symbol_tx, symbol_rx) = watch::channel::<Vec<String>>(vec![]);

    // ── Terminal setup ─────────────────────────────────────────────────────────
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(
        config.clone(),
        prefs.clone(),
        refresh_notify.clone(),
        command_tx,
        symbol_tx,
    );
    // Show "Loading…" while initial data is being fetched.
    app.push_status(app::StatusMessage::persistent(app::LOADING_STATUS));

    // Event channel
    let (tx, mut rx) = mpsc::channel::<Event>(256);

    // Cancellation token shared by the input and tick tasks (whole app lifetime).
    let cancel = CancellationToken::new();

    // ── Background tasks ───────────────────────────────────────────────────────

    // Input task
    tokio::spawn(handlers::input::run(tx.clone(), cancel.clone()));

    // Tick task — drives clock refresh every 250 ms
    {
        let tx = tx.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(250));
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        if tx.send(Event::Tick).await.is_err() { break; }
                    }
                    _ = cancel.cancelled() => break,
                }
            }
        });
    }

    // Account-bound tasks (REST polling, commands, both WebSocket streams).
    // These are torn down and restarted whenever the user switches account.
    let mut session_cancel = spawn_session(
        &config,
        &prefs,
        client,
        &tx,
        &cancel,
        &refresh_notify,
        command_rx,
        symbol_rx,
        app.watchlist_selection.clone(),
    );

    tracing::info!("all tasks spawned, entering main loop");

    // ── Main loop ──────────────────────────────────────────────────────────────
    loop {
        terminal.draw(|f| ui::render(f, &mut app))?;

        match rx.recv().await {
            Some(Event::Quit) | None => break,
            Some(event) => update(&mut app, event),
        }

        // Drain any additional events that queued up while we were rendering.
        // During market hours the WebSocket stream delivers quote updates at
        // high frequency; without this drain each quote would trigger its own
        // full render, flooding the terminal and starving keyboard input.
        // Processing them all in one pass before the next draw keeps the render
        // rate independent of the quote rate.
        while let Ok(event) = rx.try_recv() {
            update(&mut app, event);
            if app.should_quit {
                break;
            }
        }

        // If the update requested an immediate redraw (e.g. terminal resize),
        // draw again before blocking for the next event so the layout adapts
        // right away instead of waiting for the next periodic tick.
        if app.needs_redraw {
            app.needs_redraw = false;
            terminal.draw(|f| ui::render(f, &mut app))?;
        }

        // A confirmed paper ↔ live switch restarts every account-bound task.
        if let Some(target) = app.pending_account_switch.take() {
            switch_account(
                &mut app,
                target,
                &prefs,
                &tx,
                &mut rx,
                &cancel,
                &mut session_cancel,
                &refresh_notify,
            );
        }

        if app.should_quit {
            break;
        }
    }

    // ── Cleanup ────────────────────────────────────────────────────────────────
    tracing::info!("shutting down");
    if let Some(path) = AppPrefs::default_path() {
        if app.price_alerts != app.prefs.price_alerts {
            app.prefs.price_alerts = app.price_alerts.clone();
            if let Err(e) = app.prefs.write_to(&path) {
                tracing::error!(error = %e, "failed to save price alerts on exit");
            }
        }
    }

    session_cancel.cancel();
    cancel.cancel();
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste
    )?;
    terminal.show_cursor()?;

    // Optional positions snapshot (`csv_snapshot_on_exit`), reported once the
    // terminal is back to normal so the message is visible.
    match export::snapshot_on_exit(&app.prefs.export, &app.positions, chrono::Local::now()) {
        Some(Ok(path)) => println!(
            "Exported positions to {}",
            export::display_path(&path, dirs::home_dir().as_deref())
        ),
        Some(Err(e)) => {
            tracing::error!(error = %e, "snapshot on exit failed");
            eprintln!("Snapshot on exit failed: {e:#}");
        }
        None => {}
    }

    Ok(())
}

/// Spawn every task bound to a single account and return the token that stops them.
///
/// The tasks send through a private channel whose forwarder stops as soon as the
/// returned token is cancelled, so a request still in flight for the old account
/// can never deliver its result into the new account's UI.
#[allow(clippy::too_many_arguments)]
fn spawn_session(
    config: &AlpacaConfig,
    prefs: &AppPrefs,
    client: Arc<AlpacaClient>,
    tx: &mpsc::Sender<Event>,
    root_cancel: &CancellationToken,
    refresh_notify: &Arc<Notify>,
    command_rx: mpsc::Receiver<alpaca_trader_rs::commands::Command>,
    symbol_rx: watch::Receiver<Vec<String>>,
    watchlist_selection: WatchlistSelection,
) -> CancellationToken {
    let session = root_cancel.child_token();
    let (stx, mut srx) = mpsc::channel::<Event>(256);

    // Forwarder: session events → main loop, dropped once the session is cancelled.
    {
        let tx = tx.clone();
        let session = session.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = session.cancelled() => break,
                    ev = srx.recv() => match ev {
                        Some(ev) if !session.is_cancelled() => {
                            if tx.send(ev).await.is_err() { break; }
                        }
                        _ => break,
                    },
                }
            }
        });
    }

    // REST polling task
    tokio::spawn(handlers::rest::run(
        stx.clone(),
        session.clone(),
        client.clone(),
        refresh_notify.clone(),
        prefs.clone(),
        watchlist_selection.clone(),
    ));

    // Command execution task (order submit, cancel, watchlist mutations)
    tokio::spawn(handlers::commands::run(
        command_rx,
        stx.clone(),
        client.clone(),
        refresh_notify.clone(),
        session.clone(),
    ));

    // Market data WebSocket stream
    tokio::spawn(alpaca_trader_rs::stream::market::run(
        stx.clone(),
        session.clone(),
        config.clone(),
        symbol_rx,
        prefs.clone(),
    ));

    // Account/trade updates WebSocket stream
    tokio::spawn(alpaca_trader_rs::stream::account::run(
        stx.clone(),
        session.clone(),
        config.clone(),
        prefs.clone(),
    ));

    // Initial data load before first render
    tokio::spawn(handlers::rest::poll_once(stx, client, watchlist_selection));

    session
}

/// Resolve stored credentials for `target` and build its config and client.
///
/// Never prompts — the TUI owns the terminal while this runs.
fn build_account(
    target: AlpacaEnv,
    dry_run: bool,
    prefs: &AppPrefs,
) -> anyhow::Result<(AlpacaConfig, Arc<AlpacaClient>)> {
    let creds = credentials::resolve_noninteractive(target)?;
    let config = AlpacaConfig::from_credentials(creds)?
        .with_dry_run(dry_run)
        .with_data_feed(prefs.stream.data_feed);
    let client = Arc::new(AlpacaClient::with_proxy(config.clone(), &prefs.proxy)?);
    Ok((config, client))
}

/// Tear down the current account session and start one for `target`.
///
/// If the target's credentials cannot be loaded or the client cannot be built,
/// the current session is left untouched and the error is shown in the status bar.
#[allow(clippy::too_many_arguments)]
fn switch_account(
    app: &mut App,
    target: AlpacaEnv,
    prefs: &AppPrefs,
    tx: &mpsc::Sender<Event>,
    rx: &mut mpsc::Receiver<Event>,
    root_cancel: &CancellationToken,
    session_cancel: &mut CancellationToken,
    refresh_notify: &Arc<Notify>,
) {
    let label = target.label();
    let (config, client) = match build_account(target, app.config.dry_run, prefs) {
        Ok(built) => built,
        Err(e) => {
            tracing::error!(error = %e, env = label, "account switch failed");
            app.push_transient_status(format!("Cannot switch to {label}: {e}"));
            return;
        }
    };

    tracing::info!(env = label, "switching account");
    session_cancel.cancel();

    // Drop data events the old session already queued so they cannot land in the
    // new account's state; keep input and housekeeping events.
    let mut keep = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if matches!(
            ev,
            Event::Input(_) | Event::Mouse(_) | Event::Resize(..) | Event::Tick | Event::Quit
        ) {
            keep.push(ev);
        }
    }

    let (command_tx, command_rx) = mpsc::channel::<alpaca_trader_rs::commands::Command>(8);
    let (symbol_tx, symbol_rx) = watch::channel::<Vec<String>>(vec![]);
    app.reset_for_account_switch(config.clone(), command_tx, symbol_tx);
    app.push_status(app::StatusMessage::persistent(app::LOADING_STATUS));

    *session_cancel = spawn_session(
        &config,
        prefs,
        client,
        tx,
        root_cancel,
        refresh_notify,
        command_rx,
        symbol_rx,
        app.watchlist_selection.clone(),
    );

    for ev in keep {
        update(app, ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_definition_is_valid() {
        Args::command().debug_assert();
    }

    #[test]
    fn completions_subcommand_parses_every_shell() {
        for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
            let args = Args::try_parse_from(["alpaca-trader", "completions", shell]).unwrap();
            assert!(matches!(args.command, Some(Commands::Completions { .. })));
        }
    }

    #[test]
    fn completions_rejects_an_unknown_shell_and_a_missing_shell() {
        assert!(Args::try_parse_from(["alpaca-trader", "completions", "tcsh"]).is_err());
        assert!(Args::try_parse_from(["alpaca-trader", "completions"]).is_err());
    }

    #[test]
    fn running_without_a_subcommand_still_works_with_the_existing_flags() {
        let args = Args::try_parse_from(["alpaca-trader", "--paper", "--dry-run"]).unwrap();
        assert!(args.command.is_none());
        assert!(args.paper && args.dry_run);
    }

    #[test]
    fn generated_scripts_cover_the_real_cli() {
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
            let mut out = Vec::new();
            write_completions(shell, &mut Args::command(), &mut out);
            let text = String::from_utf8(out).unwrap();
            for expected in ["paper", "dry-run", "log-file", "log-level", "completions"] {
                assert!(text.contains(expected), "{shell} script lacks {expected}");
            }
        }
    }
}
