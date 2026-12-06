//! Application logging setup using `tracing` and `tracing-appender`.
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::Mutex;

use anyhow::{bail, Context as _};
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

use crate::prefs::AppSection;

/// File name used inside the default log directory and as the default prefix.
const DEFAULT_LOG_NAME: &str = "alpaca-trader.log";

/// How many daily files are kept for a user-chosen `--log-file`.
const MAX_LOG_FILES: usize = 5;

/// Filter used when neither a level nor `RUST_LOG` is given.
const DEFAULT_FILTER: &str = "info,alpaca_trader_rs=debug,tokio=warn,crossterm=warn,ratatui=warn";

// ── Settings ──────────────────────────────────────────────────────────────────

/// Log verbosity selectable with `--log-level` or `log_level` in the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "tui", derive(clap::ValueEnum))]
pub enum LogLevel {
    /// Errors only.
    Error,
    /// Warnings and errors.
    Warn,
    /// Normal operation (default for the app's own crates when set explicitly).
    Info,
    /// Verbose, for the app's own crates only.
    Debug,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        }
    }

    /// Parse a config-file value, case-insensitively.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Some(LogLevel::Error),
            "warn" => Some(LogLevel::Warn),
            "info" => Some(LogLevel::Info),
            "debug" => Some(LogLevel::Debug),
            _ => None,
        }
    }

    /// `EnvFilter` directive for this level.
    ///
    /// `warn` and `error` apply to everything. `info` and `debug` apply to the
    /// app's own crates while third-party crates stay at `info` and the noisy
    /// runtime/terminal crates at `warn`, so `debug` shows the app's detail
    /// without drowning it in `hyper`/`h2` chatter.
    fn directive(self) -> String {
        match self {
            LogLevel::Error | LogLevel::Warn => self.as_str().to_string(),
            LogLevel::Info | LogLevel::Debug => format!(
                "info,alpaca_trader_rs={l},alpaca_trader={l},tokio=warn,crossterm=warn,ratatui=warn",
                l = self.as_str()
            ),
        }
    }
}

/// Line format of the log file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "tui", derive(clap::ValueEnum))]
pub enum LogFormat {
    /// Human-readable text with timestamps (default).
    #[default]
    Text,
    /// One JSON object per line, for machine consumption.
    Json,
}

impl LogFormat {
    /// Parse a config-file value, case-insensitively.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "text" => Some(LogFormat::Text),
            "json" => Some(LogFormat::Json),
            _ => None,
        }
    }
}

/// Resolved logging configuration (command line merged over the config file).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogSettings {
    /// Explicit log file; `None` uses the platform default directory.
    pub file: Option<PathBuf>,
    /// Explicit verbosity; `None` defers to `RUST_LOG`, then the built-in default.
    pub level: Option<LogLevel>,
    /// File line format.
    pub format: LogFormat,
}

impl LogSettings {
    /// Merge command-line values over the `[app]` config section.
    ///
    /// A command-line value always wins. Unrecognised config values are ignored
    /// and reported in the returned warnings, which the caller should log once
    /// logging is up.
    pub fn resolve(
        cli_file: Option<PathBuf>,
        cli_level: Option<LogLevel>,
        cli_format: Option<LogFormat>,
        app: &AppSection,
    ) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();

        let level = cli_level.or_else(|| {
            let raw = app.log_level.as_deref()?;
            let parsed = LogLevel::parse(raw);
            if parsed.is_none() {
                warnings.push(format!(
                    "ignoring log_level {raw:?} in config (expected error, warn, info or debug)"
                ));
            }
            parsed
        });
        let format = cli_format
            .or_else(|| {
                let raw = app.log_format.as_deref()?;
                let parsed = LogFormat::parse(raw);
                if parsed.is_none() {
                    warnings.push(format!(
                        "ignoring log_format {raw:?} in config (expected text or json)"
                    ));
                }
                parsed
            })
            .unwrap_or_default();
        let file = cli_file
            .or_else(|| app.log_file.clone())
            .map(|p| expand_tilde(&p, dirs::home_dir().as_deref()));

        (
            Self {
                file,
                level,
                format,
            },
            warnings,
        )
    }

    fn filter(&self) -> EnvFilter {
        match self.level {
            Some(level) => EnvFilter::new(level.directive()),
            // RUST_LOG still works when no level was asked for explicitly.
            None => {
                EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER))
            }
        }
    }
}

/// Expand a leading `~` to `home` (shells do this for flags, not for config values).
pub(crate) fn expand_tilde(path: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

/// Where and how the rolling file appender should write.
#[derive(Debug, PartialEq, Eq)]
struct FileTarget {
    dir: PathBuf,
    prefix: String,
    /// Retention limit; `None` keeps every file (the long-standing default).
    max_files: Option<usize>,
}

fn file_target(file: Option<&Path>, default_dir: &Path) -> anyhow::Result<FileTarget> {
    let Some(file) = file else {
        return Ok(FileTarget {
            dir: default_dir.to_path_buf(),
            prefix: DEFAULT_LOG_NAME.to_string(),
            max_files: None,
        });
    };
    if file.is_dir() {
        bail!("log file {} is a directory", file.display());
    }
    let Some(name) = file.file_name() else {
        bail!("log file path {} has no file name", file.display());
    };
    let dir = match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok(FileTarget {
        dir,
        prefix: name.to_string_lossy().into_owned(),
        max_files: Some(MAX_LOG_FILES),
    })
}

fn rolling_appender(target: &FileTarget) -> anyhow::Result<RollingFileAppender> {
    std::fs::create_dir_all(&target.dir)
        .with_context(|| format!("creating log directory {}", target.dir.display()))?;
    let mut builder = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(&target.prefix);
    if let Some(n) = target.max_files {
        builder = builder.max_log_files(n);
    }
    builder
        .build(&target.dir)
        .with_context(|| format!("opening log file in {}", target.dir.display()))
}

/// The file layer, in text or JSON form, writing through `writer`.
fn file_layer<S>(writer: NonBlocking, format: LogFormat) -> Box<dyn Layer<S> + Send + Sync>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    match format {
        LogFormat::Text => tracing_subscriber::fmt::layer()
            .with_writer(writer)
            .with_ansi(false)
            .with_target(true)
            .boxed(),
        LogFormat::Json => tracing_subscriber::fmt::layer()
            .json()
            .with_writer(writer)
            .with_target(true)
            .boxed(),
    }
}

// ── Syslog layer ──────────────────────────────────────────────────────────────

#[cfg(unix)]
struct MessageVisitor {
    message: String,
}

#[cfg(unix)]
impl tracing::field::Visit for MessageVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}").trim_matches('"').to_string();
        }
    }
}

#[cfg(unix)]
struct SyslogLayer {
    logger: Mutex<syslog::Logger<syslog::LoggerBackend, syslog::Formatter3164>>,
}

#[cfg(unix)]
impl<S: tracing::Subscriber> Layer<S> for SyslogLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut visitor = MessageVisitor {
            message: String::new(),
        };
        event.record(&mut visitor);
        if visitor.message.is_empty() {
            return;
        }
        if let Ok(mut logger) = self.logger.lock() {
            let msg = &visitor.message;
            let _ = match *event.metadata().level() {
                tracing::Level::ERROR => logger.err(msg),
                tracing::Level::WARN => logger.warning(msg),
                tracing::Level::INFO => logger.info(msg),
                _ => logger.debug(msg),
            };
        }
    }
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Initialise file + syslog logging. Returns a `WorkerGuard` that **must** be
/// kept alive for the entire process — dropping it flushes and closes the log.
///
/// Call this before `enable_raw_mode()` so stdout is still safe to use for any
/// early error messages from this function itself.
pub fn init(settings: &LogSettings) -> anyhow::Result<WorkerGuard> {
    init_with(settings, &log_dir())
}

/// [`init_with`] with default settings, writing into `log_dir`.
#[cfg(test)]
pub(crate) fn init_with_dir(log_dir: &Path) -> anyhow::Result<WorkerGuard> {
    init_with(&LogSettings::default(), log_dir)
}

/// Set up file + syslog logging per `settings`; `default_dir` is used when no
/// explicit log file is configured.
///
/// Separated from [`init`] so that tests can exercise the full setup path
/// with a temporary directory without touching the process-wide subscriber.
/// Uses `try_init` so that calling this when a global subscriber is already
/// installed (e.g. in a test process) silently succeeds rather than panicking.
pub(crate) fn init_with(settings: &LogSettings, default_dir: &Path) -> anyhow::Result<WorkerGuard> {
    let target = file_target(settings.file.as_deref(), default_dir)?;
    let file_appender = rolling_appender(&target)?;
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let registry = tracing_subscriber::registry()
        .with(settings.filter())
        .with(file_layer(non_blocking, settings.format));

    #[cfg(unix)]
    {
        // Optional syslog layer — silently skipped if the socket is unavailable
        let syslog_layer = syslog::unix(syslog::Formatter3164 {
            facility: syslog::Facility::LOG_USER,
            hostname: None,
            process: "alpaca-trader".into(),
            pid: std::process::id(),
        })
        .ok()
        .map(|logger| SyslogLayer {
            logger: Mutex::new(logger),
        });

        if let Some(syslog) = syslog_layer {
            registry.with(syslog).try_init().ok();
        } else {
            registry.try_init().ok();
        }
    }

    #[cfg(not(unix))]
    registry.try_init().ok();

    tracing::info!(
        dir = %target.dir.display(),
        prefix = %target.prefix,
        format = ?settings.format,
        "logging initialised"
    );

    Ok(guard)
}

fn log_dir() -> std::path::PathBuf {
    log_dir_from(dirs::home_dir())
}

/// Determine the log directory given an optional home path.
///
/// Resolution order (first hit wins):
/// 1. Platform-appropriate subdirectory under `home` (preferred)
/// 2. `./alpaca-trader-logs` relative to the current working directory
/// 3. `<temp_dir>/alpaca-trader-logs`
///
/// A `tracing::warn!` is emitted whenever a fallback is used so the operator
/// can see where logs are being written.
pub(crate) fn log_dir_from(home: Option<std::path::PathBuf>) -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    let platform_dir = home.map(|h| h.join("Library/Logs/alpaca-trader"));

    #[cfg(target_os = "windows")]
    let platform_dir = {
        let _ = home; // unused on Windows; log dir comes from %LOCALAPPDATA%
        dirs::data_local_dir().map(|d| d.join("alpaca-trader").join("logs"))
    };

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let platform_dir = home.map(|h| h.join(".local/share/alpaca-trader/logs"));

    if let Some(dir) = platform_dir {
        return dir;
    }

    // Fallback 1: current working directory
    if let Ok(cwd) = std::env::current_dir() {
        tracing::warn!(
            path = %cwd.display(),
            "$HOME is not set; writing logs relative to current directory"
        );
        return cwd.join("alpaca-trader-logs");
    }

    // Fallback 2: system temp directory
    let tmp = std::env::temp_dir();
    tracing::warn!(
        path = %tmp.display(),
        "could not determine current directory; writing logs to temp directory"
    );
    tmp.join("alpaca-trader-logs")
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::sync::{Arc, Mutex};
    #[cfg(unix)]
    use tracing_subscriber::layer::SubscriberExt;

    // ── Helper: run a closure under a per-thread subscriber that captures
    //    whatever MessageVisitor extracts from each tracing event. ─────────────

    #[cfg(unix)]
    struct MessageCapture(Arc<Mutex<String>>);

    #[cfg(unix)]
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for MessageCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut visitor = MessageVisitor {
                message: String::new(),
            };
            event.record(&mut visitor);
            *self.0.lock().unwrap() = visitor.message.clone();
        }
    }

    /// Run `f` under a thread-local subscriber that records the last captured
    /// message into the returned string. Does not touch the global subscriber.
    #[cfg(unix)]
    fn capture<F: FnOnce()>(f: F) -> String {
        let captured = Arc::new(Mutex::new(String::new()));
        let sub = tracing_subscriber::registry().with(MessageCapture(Arc::clone(&captured)));
        tracing::subscriber::with_default(sub, f);
        let result = captured.lock().unwrap().clone();
        result
    }

    // ── MessageVisitor ────────────────────────────────────────────────────────

    #[test]
    #[cfg(unix)]
    fn message_visitor_record_debug_captures_message() {
        // tracing!("text") records the message via record_debug
        let msg = capture(|| tracing::info!("hello from test"));
        assert_eq!(msg, "hello from test");
    }

    #[test]
    #[cfg(unix)]
    fn message_visitor_record_debug_non_message_field_is_ignored() {
        // count = 42 exercises the record_debug non-"message" branch;
        // the text part still gets captured.
        let msg = capture(|| tracing::info!(count = 42, "with extra field"));
        assert_eq!(msg, "with extra field");
    }

    #[test]
    #[cfg(unix)]
    fn message_visitor_record_str_captures_explicit_message_field() {
        // message = "string" uses record_str for the message field
        let msg = capture(|| tracing::info!(message = "explicit string"));
        assert_eq!(msg, "explicit string");
    }

    #[test]
    #[cfg(unix)]
    fn message_visitor_record_str_non_message_field_is_ignored() {
        // name = "alice" is a &str that is NOT the "message" field;
        // exercises the record_str non-"message" branch.
        let msg = capture(|| tracing::info!(name = "alice", "with str field"));
        assert_eq!(msg, "with str field");
    }

    // ── SyslogLayer ───────────────────────────────────────────────────────────

    #[cfg(unix)]
    fn make_syslog_layer() -> Option<SyslogLayer> {
        syslog::unix(syslog::Formatter3164 {
            facility: syslog::Facility::LOG_USER,
            hostname: None,
            process: "alpaca-trader-test".into(),
            pid: 0,
        })
        .ok()
        .map(|l| SyslogLayer {
            logger: Mutex::new(l),
        })
    }

    #[test]
    #[cfg(unix)]
    fn syslog_layer_empty_message_returns_early_without_panic() {
        let Some(layer) = make_syslog_layer() else {
            return; // syslog socket unavailable — skip
        };
        // An event whose message field is an empty string should not panic.
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || tracing::info!(""));
    }

    #[test]
    #[cfg(unix)]
    fn syslog_layer_dispatches_error_level() {
        let Some(layer) = make_syslog_layer() else {
            return;
        };
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || tracing::error!("error level msg"));
    }

    #[test]
    #[cfg(unix)]
    fn syslog_layer_dispatches_warn_level() {
        let Some(layer) = make_syslog_layer() else {
            return;
        };
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || tracing::warn!("warn level msg"));
    }

    #[test]
    #[cfg(unix)]
    fn syslog_layer_dispatches_info_level() {
        let Some(layer) = make_syslog_layer() else {
            return;
        };
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || tracing::info!("info level msg"));
    }

    #[test]
    #[cfg(unix)]
    fn syslog_layer_dispatches_debug_level() {
        let Some(layer) = make_syslog_layer() else {
            return;
        };
        let sub = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(sub, || tracing::debug!("debug level msg"));
    }

    // ── init_with_dir ─────────────────────────────────────────────────────────

    #[test]
    fn init_with_dir_creates_log_dir_and_returns_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let log_subdir = tmp.path().join("logs");
        // Directory does not exist yet — init_with_dir must create it.
        let _guard =
            init_with_dir(&log_subdir).expect("init_with_dir should succeed with a temp dir");
        assert!(
            log_subdir.exists(),
            "log dir should have been created by init_with_dir"
        );
    }

    #[test]
    fn init_with_dir_is_idempotent_when_subscriber_already_set() {
        let tmp = tempfile::tempdir().unwrap();
        // Call twice — second call must not panic (try_init silently ignores conflicts).
        let _g1 = init_with_dir(tmp.path()).expect("first call should succeed");
        let _g2 = init_with_dir(tmp.path()).expect("second call should not panic");
    }

    // ── log_dir ───────────────────────────────────────────────────────────────

    #[test]
    fn log_dir_returns_non_empty_path() {
        let dir = log_dir();
        assert!(
            dir.components().count() > 0,
            "log_dir() returned an empty path"
        );
    }

    // ── log_dir_from ─────────────────────────────────────────────────────────

    #[test]
    #[cfg(target_os = "macos")]
    fn home_present_returns_macos_log_path() {
        let dir = log_dir_from(Some(PathBuf::from("/Users/tester")));
        assert_eq!(
            dir,
            PathBuf::from("/Users/tester/Library/Logs/alpaca-trader")
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn home_present_last_component_is_alpaca_trader() {
        let dir = log_dir_from(Some(PathBuf::from("/Users/alice")));
        assert_eq!(dir.file_name().unwrap(), "alpaca-trader");
    }

    #[test]
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    fn home_present_returns_xdg_log_path() {
        let dir = log_dir_from(Some(PathBuf::from("/home/tester")));
        assert_eq!(
            dir,
            PathBuf::from("/home/tester/.local/share/alpaca-trader/logs")
        );
    }

    #[test]
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    fn home_present_last_component_is_logs() {
        let dir = log_dir_from(Some(PathBuf::from("/home/alice")));
        assert_eq!(dir.file_name().unwrap(), "logs");
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn home_present_returns_windows_log_path() {
        // On Windows the home parameter is ignored; log dir comes from %LOCALAPPDATA%
        let dir = log_dir_from(Some(PathBuf::from("C:\\Users\\tester")));
        let dir_str = dir.to_str().unwrap_or("");
        assert!(
            dir_str.contains("alpaca-trader"),
            "expected alpaca-trader in Windows log path, got: {dir_str}"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn home_present_last_component_is_logs_on_windows() {
        let dir = log_dir_from(Some(PathBuf::from("C:\\Users\\alice")));
        assert_eq!(dir.file_name().unwrap(), "logs");
    }

    // On Windows, log_dir_from(None) returns the %LOCALAPPDATA% path rather than
    // the CWD/temp fallback because the Windows branch ignores the `home` argument.
    #[test]
    #[cfg(not(target_os = "windows"))]
    fn no_home_falls_back_to_non_panicking_dir() {
        let dir = log_dir_from(None);
        assert!(
            dir.ends_with("alpaca-trader-logs"),
            "fallback path should end with alpaca-trader-logs, got: {}",
            dir.display()
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn no_home_returns_localappdata_dir_on_windows() {
        // On Windows the home arg is unused; log dir comes from %LOCALAPPDATA%.
        let dir = log_dir_from(None);
        let dir_str = dir.to_str().unwrap_or("");
        assert!(
            dir_str.contains("alpaca-trader"),
            "expected alpaca-trader in Windows log path, got: {dir_str}"
        );
        assert_eq!(
            dir.file_name().unwrap(),
            "logs",
            "last component should be 'logs', got: {dir_str}"
        );
    }

    #[test]
    fn no_home_result_is_absolute() {
        // Every platform must return an absolute path regardless of whether
        // the home arg is None.
        let dir = log_dir_from(None);
        assert!(
            dir.is_absolute(),
            "log dir should be absolute, got: {}",
            dir.display()
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn log_dir_from_preserves_home_prefix() {
        let home = PathBuf::from("/tmp/fakehome");
        let dir = log_dir_from(Some(home.clone()));
        assert!(dir.starts_with(&home));
    }

    // ── LogSettings::resolve ─────────────────────────────────────────────────

    fn app_section(file: Option<&str>, level: Option<&str>, format: Option<&str>) -> AppSection {
        AppSection {
            log_file: file.map(PathBuf::from),
            log_level: level.map(String::from),
            log_format: format.map(String::from),
            ..AppSection::default()
        }
    }

    #[test]
    fn resolve_defaults_when_nothing_is_set() {
        let (s, warnings) = LogSettings::resolve(None, None, None, &AppSection::default());
        assert_eq!(s, LogSettings::default());
        assert_eq!(s.format, LogFormat::Text);
        assert!(warnings.is_empty());
    }

    #[test]
    fn resolve_uses_the_config_file_values() {
        let app = app_section(Some("/var/log/at.log"), Some("DEBUG"), Some("Json"));
        let (s, warnings) = LogSettings::resolve(None, None, None, &app);
        assert_eq!(s.file, Some(PathBuf::from("/var/log/at.log")));
        assert_eq!(s.level, Some(LogLevel::Debug));
        assert_eq!(s.format, LogFormat::Json);
        assert!(warnings.is_empty());
    }

    #[test]
    fn resolve_command_line_beats_the_config_file() {
        let app = app_section(Some("/cfg.log"), Some("debug"), Some("json"));
        let (s, _) = LogSettings::resolve(
            Some(PathBuf::from("/cli.log")),
            Some(LogLevel::Error),
            Some(LogFormat::Text),
            &app,
        );
        assert_eq!(s.file, Some(PathBuf::from("/cli.log")));
        assert_eq!(s.level, Some(LogLevel::Error));
        assert_eq!(s.format, LogFormat::Text);
    }

    #[test]
    fn resolve_ignores_bad_config_values_and_reports_them() {
        let app = app_section(None, Some("verbose"), Some("xml"));
        let (s, warnings) = LogSettings::resolve(None, None, None, &app);
        assert_eq!(s.level, None);
        assert_eq!(s.format, LogFormat::Text);
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("verbose"), "got: {warnings:?}");
        assert!(warnings[1].contains("xml"), "got: {warnings:?}");
    }

    #[test]
    fn resolve_does_not_warn_about_config_values_the_command_line_overrode() {
        let app = app_section(None, Some("verbose"), Some("xml"));
        let (_, warnings) =
            LogSettings::resolve(None, Some(LogLevel::Info), Some(LogFormat::Json), &app);
        assert!(warnings.is_empty());
    }

    #[test]
    fn level_and_format_parse_case_insensitively() {
        assert_eq!(LogLevel::parse(" Warn "), Some(LogLevel::Warn));
        assert_eq!(LogLevel::parse("ERROR"), Some(LogLevel::Error));
        assert_eq!(LogLevel::parse("info"), Some(LogLevel::Info));
        assert_eq!(LogLevel::parse("trace"), None);
        assert_eq!(LogFormat::parse("TEXT"), Some(LogFormat::Text));
        assert_eq!(LogFormat::parse("json"), Some(LogFormat::Json));
        assert_eq!(LogFormat::parse(""), None);
    }

    #[test]
    fn expand_tilde_replaces_a_leading_tilde_only() {
        let home = Path::new("/home/me");
        assert_eq!(
            expand_tilde(Path::new("~/logs/a.log"), Some(home)),
            PathBuf::from("/home/me/logs/a.log")
        );
        assert_eq!(
            expand_tilde(Path::new("/abs/~/a.log"), Some(home)),
            PathBuf::from("/abs/~/a.log")
        );
        assert_eq!(
            expand_tilde(Path::new("~/a.log"), None),
            PathBuf::from("~/a.log"),
            "no home directory: leave the path alone"
        );
    }

    // ── filter directives ────────────────────────────────────────────────────

    #[test]
    fn warn_and_error_apply_to_every_crate() {
        assert_eq!(LogLevel::Warn.directive(), "warn");
        assert_eq!(LogLevel::Error.directive(), "error");
    }

    #[test]
    fn info_and_debug_target_the_app_crates_and_quieten_noisy_ones() {
        let debug = LogLevel::Debug.directive();
        assert!(debug.contains("alpaca_trader_rs=debug"), "got: {debug}");
        assert!(debug.contains("alpaca_trader=debug"), "got: {debug}");
        assert!(debug.contains("tokio=warn"), "got: {debug}");
        assert!(debug.starts_with("info,"), "third parties stay at info");
        assert!(LogLevel::Info.directive().contains("alpaca_trader_rs=info"));
    }

    #[test]
    fn explicit_level_builds_a_filter_and_the_default_filter_parses() {
        let explicit = LogSettings {
            level: Some(LogLevel::Debug),
            ..LogSettings::default()
        };
        assert!(explicit
            .filter()
            .to_string()
            .contains("alpaca_trader_rs=debug"));
        // No level and no RUST_LOG: the built-in default directive is parseable.
        assert!(EnvFilter::try_new(DEFAULT_FILTER).is_ok());
        let _ = LogSettings::default().filter();
    }

    // ── file_target ──────────────────────────────────────────────────────────

    #[test]
    fn file_target_defaults_to_the_log_dir_with_no_retention_limit() {
        let t = file_target(None, Path::new("/d")).unwrap();
        assert_eq!(
            t,
            FileTarget {
                dir: PathBuf::from("/d"),
                prefix: "alpaca-trader.log".into(),
                max_files: None,
            }
        );
    }

    #[test]
    fn file_target_splits_a_custom_path_and_keeps_five_files() {
        let t = file_target(Some(Path::new("/var/log/at/app.log")), Path::new("/d")).unwrap();
        assert_eq!(t.dir, PathBuf::from("/var/log/at"));
        assert_eq!(t.prefix, "app.log");
        assert_eq!(t.max_files, Some(5));
    }

    #[test]
    fn file_target_bare_file_name_uses_the_current_directory() {
        let t = file_target(Some(Path::new("app.log")), Path::new("/d")).unwrap();
        assert_eq!(t.dir, PathBuf::from("."));
        assert_eq!(t.prefix, "app.log");
    }

    #[test]
    fn file_target_rejects_directories_and_nameless_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir_err = file_target(Some(tmp.path()), Path::new("/d")).unwrap_err();
        assert!(dir_err.to_string().contains("is a directory"), "{dir_err}");
        // Ends in `..`, so it has no file name. Two levels deep so that the `..`
        // still resolves to a missing directory where it is collapsed textually
        // (Windows); one level would collapse to the root, which is a directory.
        let root_err = file_target(
            Some(Path::new("/no-such-dir-xyz/no-such-sub/..")),
            Path::new("/d"),
        )
        .unwrap_err();
        assert!(root_err.to_string().contains("no file name"), "{root_err}");
    }

    // ── init_with / rotation / format ────────────────────────────────────────

    fn files_starting_with(dir: &Path, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(prefix))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn init_with_custom_file_creates_its_directory_and_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("nested/dir/app.log");
        let settings = LogSettings {
            file: Some(file.clone()),
            ..LogSettings::default()
        };
        let _guard = init_with(&settings, &tmp.path().join("unused")).unwrap();

        let created = files_starting_with(file.parent().unwrap(), "app.log");
        assert_eq!(created.len(), 1, "got: {created:?}");
        assert!(
            !tmp.path().join("unused").exists(),
            "the default dir is not touched when a file is given"
        );
    }

    #[test]
    fn init_with_custom_file_prunes_to_the_retention_limit() {
        let tmp = tempfile::tempdir().unwrap();
        // Pruning orders files by creation time, not by the date in the name.
        // Pause between writes so no two share a timestamp, as files written
        // back to back can on Linux.
        for day in 1..=8 {
            std::fs::write(tmp.path().join(format!("app.log.2020-01-0{day}")), "old").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let settings = LogSettings {
            file: Some(tmp.path().join("app.log")),
            ..LogSettings::default()
        };
        let _guard = init_with(&settings, tmp.path()).unwrap();

        let kept = files_starting_with(tmp.path(), "app.log");
        assert!(kept.len() <= MAX_LOG_FILES, "kept too many: {kept:?}");
        assert!(
            !kept.contains(&"app.log.2020-01-01".to_string()),
            "the oldest file should have been pruned: {kept:?}"
        );
    }

    #[test]
    fn init_with_default_location_never_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        for day in 1..=8 {
            std::fs::write(
                tmp.path().join(format!("alpaca-trader.log.2020-01-0{day}")),
                "old",
            )
            .unwrap();
        }
        let _guard = init_with(&LogSettings::default(), tmp.path()).unwrap();
        assert!(files_starting_with(tmp.path(), "alpaca-trader.log").len() >= 8);
    }

    #[test]
    fn init_with_rejects_a_directory_as_the_log_file() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = LogSettings {
            file: Some(tmp.path().to_path_buf()),
            ..LogSettings::default()
        };
        assert!(init_with(&settings, tmp.path()).is_err());
    }

    /// Log one event through a thread-local subscriber using `file_layer` and
    /// return what reached the file.
    fn log_one_event(format: LogFormat) -> String {
        let tmp = tempfile::tempdir().unwrap();
        let target = file_target(Some(&tmp.path().join("t.log")), tmp.path()).unwrap();
        let appender = rolling_appender(&target).unwrap();
        let (writer, guard) = tracing_appender::non_blocking(appender);
        let subscriber = tracing_subscriber::registry().with(file_layer(writer, format));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(symbol = "AAPL", "order rejected");
        });
        drop(guard); // flush
        let name = files_starting_with(tmp.path(), "t.log").remove(0);
        std::fs::read_to_string(tmp.path().join(name)).unwrap()
    }

    #[test]
    fn json_format_writes_one_json_object_per_event() {
        let out = log_one_event(LogFormat::Json);
        let line = out.lines().next().expect("one log line");
        let v: serde_json::Value = serde_json::from_str(line).expect("valid JSON");
        assert_eq!(v["level"], "WARN");
        assert_eq!(v["fields"]["message"], "order rejected");
        assert_eq!(v["fields"]["symbol"], "AAPL");
        assert!(v["timestamp"].is_string());
    }

    #[test]
    fn text_format_writes_a_plain_line_without_ansi_or_json() {
        let out = log_one_event(LogFormat::Text);
        assert!(out.contains("WARN"), "got: {out}");
        assert!(out.contains("order rejected"), "got: {out}");
        assert!(out.contains("symbol=\"AAPL\""), "got: {out}");
        assert!(!out.contains('\u{1b}'), "no ANSI escapes in a log file");
        assert!(!out.trim_start().starts_with('{'), "not JSON");
    }
}
