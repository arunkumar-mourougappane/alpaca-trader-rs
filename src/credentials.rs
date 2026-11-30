//! Tiered credential resolution for Alpaca API keys.
//!
//! Resolution order (highest → lowest priority):
//!
//! 1. **`ALPACA_API_KEY` + `ALPACA_API_SECRET`** — unified pair; ideal for CI,
//!    Docker, and systemd where a single key pair is configured.
//! 2. **`{ENV}_ALPACA_KEY` + `{ENV}_ALPACA_SECRET`** — per-environment vars
//!    (`LIVE_*` or `PAPER_*`); developer `.env` files and multi-environment setups.
//! 3. **OS-native keychain** (macOS Keychain Access, Windows Credential Store,
//!    Linux kernel keyutils) — no C-library dependency on any platform.
//! 4. **Interactive TTY prompt** via `rpassword` — runs once on first launch
//!    and offers to persist credentials in the OS keychain.
//!
//! Call [`resolve`] **before** `enable_raw_mode()` — it may print to stderr
//! and read from stdin.

use std::io::{self, IsTerminal as _};

use anyhow::{bail, Result};

use crate::config::{AlpacaEnv, ResolvedCredentials};

const SERVICE: &str = "alpaca-trader-rs";

/// Open the keychain entry for `user` under the app's service name.
///
/// Every keychain access goes through here. Under `cfg(test)` it first swaps
/// in keyring's in-memory mock store, so unit tests can never read, overwrite
/// or delete the real credentials the app stores under [`SERVICE`] (and never
/// trigger an OS keychain prompt, which hangs a non-interactive test run).
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn entry(user: &str) -> keyring::Result<keyring::Entry> {
    #[cfg(test)]
    {
        static MOCK: std::sync::Once = std::sync::Once::new();
        MOCK.call_once(|| {
            keyring::set_default_credential_builder(keyring::mock::default_credential_builder())
        });
    }
    keyring::Entry::new(SERVICE, user)
}

const DEFAULT_LIVE_ENDPOINT: &str = "https://api.alpaca.markets";
const DEFAULT_PAPER_ENDPOINT: &str = "https://paper-api.alpaca.markets/v2";

/// Outcome of the non-interactive credential lookup (env vars, then keychain).
enum Stored {
    /// Credentials were found.
    Found(ResolvedCredentials),
    /// Nothing stored. `keychain_usable` is `true` when the keychain backend is
    /// healthy (so a prompted key pair can be offered for saving); `warning` is
    /// set when the keychain backend was unavailable.
    NotFound {
        keychain_usable: bool,
        warning: Option<String>,
    },
}

/// Look up credentials from env vars and the OS keychain without prompting
/// or writing to the terminal.
fn lookup_stored(env: AlpacaEnv) -> Result<Stored> {
    let (prefix, kr_prefix, default_ep) = match env {
        AlpacaEnv::Live => ("LIVE_ALPACA", "live", DEFAULT_LIVE_ENDPOINT),
        AlpacaEnv::Paper => ("PAPER_ALPACA", "paper", DEFAULT_PAPER_ENDPOINT),
    };
    let env_label = match env {
        AlpacaEnv::Live => "live",
        AlpacaEnv::Paper => "paper",
    };

    let endpoint =
        std::env::var(format!("{prefix}_ENDPOINT")).unwrap_or_else(|_| default_ep.to_string());

    // ── Step 1a: unified env vars (ALPACA_API_KEY / ALPACA_API_SECRET) ─────────
    // These take priority and work regardless of live/paper mode — ideal for CI,
    // Docker, and systemd where a single key pair is configured.
    let unified_key = std::env::var("ALPACA_API_KEY")
        .ok()
        .filter(|s| !s.is_empty());
    let unified_secret = std::env::var("ALPACA_API_SECRET")
        .ok()
        .filter(|s| !s.is_empty());

    if let (Some(key), Some(secret)) = (unified_key, unified_secret) {
        tracing::debug!(
            env = env_label,
            "credentials loaded from ALPACA_API_KEY / ALPACA_API_SECRET"
        );
        return Ok(Stored::Found(ResolvedCredentials {
            endpoint,
            key,
            secret,
            env,
        }));
    }

    // ── Step 1b: per-environment env vars ({ENV}_ALPACA_KEY / _SECRET) ─────────
    let env_key = std::env::var(format!("{prefix}_KEY"))
        .ok()
        .filter(|s| !s.is_empty());
    let env_secret = std::env::var(format!("{prefix}_SECRET"))
        .ok()
        .filter(|s| !s.is_empty());

    if let (Some(key), Some(secret)) = (env_key, env_secret) {
        tracing::debug!(
            env = env_label,
            "credentials loaded from environment variables"
        );
        return Ok(Stored::Found(ResolvedCredentials {
            endpoint,
            key,
            secret,
            env,
        }));
    }

    // ── Step 2: OS keychain ────────────────────────────────────────────────────
    // keychain_usable is true when the keychain backend is present and healthy.
    // On unsupported platforms the entire block is compiled away.
    let mut keychain_usable = false;
    let mut warning = None;

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    match try_keychain_load(kr_prefix) {
        Ok(Some((key, secret))) => {
            tracing::debug!(env = env_label, "credentials loaded from OS keychain");
            return Ok(Stored::Found(ResolvedCredentials {
                endpoint,
                key,
                secret,
                env,
            }));
        }
        Ok(None) => {
            // Not stored yet.
            keychain_usable = true;
        }
        Err(KeychainStatus::Unavailable(msg)) => {
            warning = Some(msg);
            // keychain_usable remains false
        }
        Err(KeychainStatus::Hard(e)) => return Err(e),
    }

    // Suppress unused-variable warnings on platforms without keychain support.
    let _ = (kr_prefix, endpoint);

    Ok(Stored::NotFound {
        keychain_usable,
        warning,
    })
}

/// Resolve credentials for `env` from env vars or the OS keychain only.
///
/// Never prompts and never writes to the terminal, so it is safe to call while
/// the TUI is in raw mode (used by the runtime paper ↔ live account switch).
///
/// # Errors
///
/// Returns an error when no credentials are stored for `env`, or when the
/// keychain reports a hard failure.
pub fn resolve_noninteractive(env: AlpacaEnv) -> Result<ResolvedCredentials> {
    match lookup_stored(env.clone())? {
        Stored::Found(creds) => Ok(creds),
        Stored::NotFound { .. } => {
            let (label, prefix) = match env {
                AlpacaEnv::Live => ("live", "LIVE_ALPACA"),
                AlpacaEnv::Paper => ("paper", "PAPER_ALPACA"),
            };
            bail!(
                "No {label} credentials found. Set {prefix}_KEY and {prefix}_SECRET, \
                 or save them in the keychain (run once with the {label} account)."
            )
        }
    }
}

/// Resolve credentials for `env` using the tiered lookup strategy.
///
/// Must be called **before** `enable_raw_mode()`.
pub fn resolve(env: AlpacaEnv) -> Result<ResolvedCredentials> {
    let (prefix, kr_prefix) = match env {
        AlpacaEnv::Live => ("LIVE_ALPACA", "live"),
        AlpacaEnv::Paper => ("PAPER_ALPACA", "paper"),
    };
    let env_label = match env {
        AlpacaEnv::Live => "live",
        AlpacaEnv::Paper => "paper",
    };
    let endpoint = std::env::var(format!("{prefix}_ENDPOINT")).unwrap_or_else(|_| {
        match env {
            AlpacaEnv::Live => DEFAULT_LIVE_ENDPOINT,
            AlpacaEnv::Paper => DEFAULT_PAPER_ENDPOINT,
        }
        .to_string()
    });

    let keychain_usable = match lookup_stored(env.clone())? {
        Stored::Found(creds) => return Ok(creds),
        Stored::NotFound {
            keychain_usable,
            warning,
        } => {
            if let Some(msg) = warning {
                eprintln!(
                    "Warning: OS keychain unavailable ({msg}) — \
                     credentials will not be persisted."
                );
            }
            keychain_usable
        }
    };

    // ── Step 3: interactive TTY prompt ─────────────────────────────────────────
    if !io::stdin().is_terminal() {
        bail!(
            "No {env_label} Alpaca credentials found and no interactive terminal is available.\n\
             Set {prefix}_KEY and {prefix}_SECRET in your environment or .env file."
        );
    }

    eprintln!();
    eprintln!("No {env_label} Alpaca credentials found.");
    if matches!(env, AlpacaEnv::Live) {
        eprintln!("⚠️  Live trading uses real money. Proceed with care.");
    }
    eprintln!("Visit https://app.alpaca.markets to generate API credentials.");
    eprintln!();

    let key_prompt = format!("{} API Key   (APCA-API-KEY-ID): ", env_label.to_uppercase());
    let secret_prompt = format!("{} API Secret:                  ", env_label.to_uppercase());

    let key = rpassword::prompt_password(key_prompt)?;
    let secret = rpassword::prompt_password(secret_prompt)?;

    if key.trim().is_empty() || secret.trim().is_empty() {
        bail!("API key and secret must not be empty.");
    }

    // ── Step 4: offer to save to keychain ─────────────────────────────────────
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if keychain_usable {
        offer_keychain_save(kr_prefix, &key, &secret);
    }

    eprintln!();
    Ok(ResolvedCredentials {
        endpoint,
        key,
        secret,
        env,
    })
}

/// Delete stored keychain credentials for `env` and exit.
///
/// Prints a status message to stderr. On platforms without keychain support,
/// prints an informational message and returns without error.
pub fn reset(env: AlpacaEnv) {
    let (kr_prefix, env_label, env_prefix) = match env {
        AlpacaEnv::Live => ("live", "live", "LIVE_ALPACA"),
        AlpacaEnv::Paper => ("paper", "paper", "PAPER_ALPACA"),
    };

    // ── Report env var sources ────────────────────────────────────────────────
    // In debug builds, dotenvy::dotenv() is called before reset() in main, so
    // vars from .env files are already in the environment at this point.
    let has_unified = std::env::var("ALPACA_API_KEY")
        .ok()
        .filter(|s| !s.is_empty())
        .is_some()
        && std::env::var("ALPACA_API_SECRET")
            .ok()
            .filter(|s| !s.is_empty())
            .is_some();
    let has_prefixed = std::env::var(format!("{env_prefix}_KEY"))
        .ok()
        .filter(|s| !s.is_empty())
        .is_some()
        && std::env::var(format!("{env_prefix}_SECRET"))
            .ok()
            .filter(|s| !s.is_empty())
            .is_some();

    if has_unified {
        eprintln!(
            "Note: ALPACA_API_KEY / ALPACA_API_SECRET are set in your environment or a .env file."
        );
        eprintln!("      To stop using them, remove or unset those variables.");
    }
    if has_prefixed {
        eprintln!(
            "Note: {env_prefix}_KEY / {env_prefix}_SECRET are set in your environment or a .env file."
        );
        eprintln!(
            "      To stop using them, remove or unset those variables (check ~/.env or .env)."
        );
    }

    // ── Remove keychain entries ───────────────────────────────────────────────
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let key_user = format!("{kr_prefix}-api-key");
        let secret_user = format!("{kr_prefix}-api-secret");
        let mut removed = 0u8;
        let mut any_error = false;

        for user in [&key_user, &secret_user] {
            match entry(user) {
                Ok(entry) => match entry.delete_credential() {
                    Ok(()) => removed += 1,
                    Err(keyring::Error::NoEntry) => {}
                    Err(e) => {
                        eprintln!("Warning: could not remove {user} from keychain: {e}");
                        any_error = true;
                    }
                },
                Err(e) => {
                    eprintln!("Warning: keychain init error for {user}: {e}");
                    any_error = true;
                }
            }
        }

        if any_error {
            eprintln!("Some entries could not be removed. You may need to remove them manually.");
        } else if removed == 0 {
            if !has_unified && !has_prefixed {
                eprintln!("No {env_label} credentials found in keychain or environment (nothing to remove).");
            } else {
                eprintln!("No {env_label} credentials found in keychain (see env var note above).");
            }
        } else {
            eprintln!("✓ {env_label} credentials removed from keychain.");
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = kr_prefix;
        if !has_unified && !has_prefixed {
            eprintln!("Keychain storage is not supported on this platform — nothing to reset.");
            eprintln!(
                "To clear credentials, unset the {env_prefix}_KEY / {env_prefix}_SECRET \
                 environment variables."
            );
        }
    }
}

// ── Keychain helpers (compiled only on supported platforms) ───────────────────

/// Distinguishes between "entry not found" and a hard backend error.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
enum KeychainStatus {
    /// The keychain is locked or the backend is unavailable.
    Unavailable(String),
    /// An unexpected hard error occurred.
    Hard(anyhow::Error),
}

/// Try to read a key+secret pair from the OS keychain.
///
/// Returns:
/// - `Ok(Some(_))` — credentials found
/// - `Ok(None)` — entry absent (`NoEntry`); first-run, safe to prompt
/// - `Err(KeychainStatus::Unavailable)` — keychain locked/inaccessible; warn and prompt without saving
/// - `Err(KeychainStatus::Hard)` — unexpected error; propagate to caller
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn try_keychain_load(prefix: &str) -> Result<Option<(String, String)>, KeychainStatus> {
    let key = load_one_entry(&format!("{prefix}-api-key"))?;
    let secret = load_one_entry(&format!("{prefix}-api-secret"))?;
    match (key, secret) {
        (Some(k), Some(s)) => Ok(Some((k, s))),
        _ => Ok(None), // one or both absent — first run
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn load_one_entry(user: &str) -> Result<Option<String>, KeychainStatus> {
    let entry = entry(user)
        .map_err(|e| KeychainStatus::Hard(anyhow::anyhow!("keyring init error: {e}")))?;

    match entry.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(keyring::Error::NoStorageAccess(e) | keyring::Error::PlatformFailure(e)) => {
            Err(KeychainStatus::Unavailable(e.to_string()))
        }
        Err(e) => Err(KeychainStatus::Hard(anyhow::anyhow!(
            "keychain read error: {e}"
        ))),
    }
}

/// Prompt the user to save credentials to the OS keychain.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn offer_keychain_save(prefix: &str, key: &str, secret: &str) {
    eprint!("Store credentials in OS keychain for future logins? [Y/n]: ");
    let answer = match rpassword::read_password() {
        Ok(ans) => ans,
        Err(_) => return,
    };
    if !(answer.trim().is_empty() || answer.trim().eq_ignore_ascii_case("y")) {
        return;
    }
    match save_keychain_pair(prefix, key, secret) {
        Ok(()) => eprintln!("✓ Credentials saved to keychain."),
        Err(e) => eprintln!("Warning: could not save to keychain: {e}"),
    }
}

/// Try to read saved credentials for `env` from the OS keychain.
///
/// Returns `Some((key, secret))` if both entries exist, `None` otherwise.
/// Silently swallows errors so callers (e.g. the UI layer) need not handle them.
pub fn load_from_keychain(env: AlpacaEnv) -> Option<(String, String)> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let prefix = match env {
            AlpacaEnv::Live => "live",
            AlpacaEnv::Paper => "paper",
        };
        try_keychain_load(prefix).ok().flatten()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = env;
        None
    }
}

/// Save an API key + secret pair for `env` into the OS keychain.
///
/// Used by the in-app Preferences modal to persist credentials without
/// requiring a restart.  Returns an error on platforms that do not support
/// keychain storage or when the keychain backend is unavailable.
pub fn save_to_keychain(env: AlpacaEnv, key: &str, secret: &str) -> Result<()> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let prefix = match env {
            AlpacaEnv::Live => "live",
            AlpacaEnv::Paper => "paper",
        };
        save_keychain_pair(prefix, key, secret)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (env, key, secret);
        anyhow::bail!("keychain storage is not supported on this platform");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn save_keychain_pair(prefix: &str, key: &str, secret: &str) -> Result<()> {
    entry(&format!("{prefix}-api-key"))
        .and_then(|e| e.set_password(key))
        .map_err(|e| anyhow::anyhow!("keychain write error (key): {e}"))?;
    entry(&format!("{prefix}-api-secret"))
        .and_then(|e| e.set_password(secret))
        .map_err(|e| anyhow::anyhow!("keychain write error (secret): {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper: clear all credential env vars around a test closure.
    fn with_no_env_creds<F: FnOnce()>(f: F) {
        temp_env::with_vars(
            [
                ("ALPACA_API_KEY", None::<&str>),
                ("ALPACA_API_SECRET", None::<&str>),
                ("LIVE_ALPACA_KEY", None::<&str>),
                ("LIVE_ALPACA_SECRET", None::<&str>),
                ("PAPER_ALPACA_KEY", None::<&str>),
                ("PAPER_ALPACA_SECRET", None::<&str>),
                ("LIVE_ALPACA_ENDPOINT", None::<&str>),
                ("PAPER_ALPACA_ENDPOINT", None::<&str>),
            ],
            f,
        );
    }

    // ── Unified env var tests ─────────────────────────────────────────────────

    #[test]
    fn unified_vars_resolve_for_live() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("unified-key")),
                    ("ALPACA_API_SECRET", Some("unified-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.key, "unified-key");
                    assert_eq!(creds.secret, "unified-secret");
                    assert!(matches!(creds.env, AlpacaEnv::Live));
                },
            );
        });
    }

    #[test]
    fn unified_vars_resolve_for_paper() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("unified-key")),
                    ("ALPACA_API_SECRET", Some("unified-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Paper).unwrap();
                    assert_eq!(creds.key, "unified-key");
                    assert_eq!(creds.secret, "unified-secret");
                    assert!(matches!(creds.env, AlpacaEnv::Paper));
                },
            );
        });
    }

    #[test]
    fn unified_vars_use_default_live_endpoint() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("k")),
                    ("ALPACA_API_SECRET", Some("s")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.endpoint, DEFAULT_LIVE_ENDPOINT);
                },
            );
        });
    }

    #[test]
    fn unified_vars_use_default_paper_endpoint() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("k")),
                    ("ALPACA_API_SECRET", Some("s")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Paper).unwrap();
                    assert_eq!(creds.endpoint, DEFAULT_PAPER_ENDPOINT);
                },
            );
        });
    }

    // ── Per-environment env var tests ─────────────────────────────────────────

    #[test]
    fn live_prefixed_vars_resolve() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("LIVE_ALPACA_KEY", Some("live-key")),
                    ("LIVE_ALPACA_SECRET", Some("live-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.key, "live-key");
                    assert_eq!(creds.secret, "live-secret");
                    assert!(matches!(creds.env, AlpacaEnv::Live));
                },
            );
        });
    }

    #[test]
    fn paper_prefixed_vars_resolve() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("PAPER_ALPACA_KEY", Some("paper-key")),
                    ("PAPER_ALPACA_SECRET", Some("paper-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Paper).unwrap();
                    assert_eq!(creds.key, "paper-key");
                    assert_eq!(creds.secret, "paper-secret");
                    assert!(matches!(creds.env, AlpacaEnv::Paper));
                },
            );
        });
    }

    #[test]
    fn unified_vars_take_priority_over_prefixed() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("unified-key")),
                    ("ALPACA_API_SECRET", Some("unified-secret")),
                    ("LIVE_ALPACA_KEY", Some("live-key")),
                    ("LIVE_ALPACA_SECRET", Some("live-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.key, "unified-key");
                    assert_eq!(creds.secret, "unified-secret");
                },
            );
        });
    }

    #[test]
    fn custom_endpoint_from_env_is_used() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("k")),
                    ("ALPACA_API_SECRET", Some("s")),
                    ("LIVE_ALPACA_ENDPOINT", Some("https://custom.example.com")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.endpoint, "https://custom.example.com");
                },
            );
        });
    }

    // ── Empty value filtering ─────────────────────────────────────────────────

    #[test]
    fn empty_unified_key_falls_through_to_prefixed() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("")),
                    ("ALPACA_API_SECRET", Some("secret")),
                    ("LIVE_ALPACA_KEY", Some("live-key")),
                    ("LIVE_ALPACA_SECRET", Some("live-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.key, "live-key");
                },
            );
        });
    }

    #[test]
    fn empty_unified_secret_falls_through_to_prefixed() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("ALPACA_API_KEY", Some("some-key")),
                    ("ALPACA_API_SECRET", Some("")),
                    ("LIVE_ALPACA_KEY", Some("live-key")),
                    ("LIVE_ALPACA_SECRET", Some("live-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Live).unwrap();
                    assert_eq!(creds.key, "live-key");
                },
            );
        });
    }

    #[test]
    fn live_prefixed_vars_not_used_for_paper() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("LIVE_ALPACA_KEY", Some("live-key")),
                    ("LIVE_ALPACA_SECRET", Some("live-secret")),
                    ("PAPER_ALPACA_KEY", Some("paper-key")),
                    ("PAPER_ALPACA_SECRET", Some("paper-secret")),
                ],
                || {
                    let creds = resolve(AlpacaEnv::Paper).unwrap();
                    assert_eq!(creds.key, "paper-key");
                    assert_eq!(creds.secret, "paper-secret");
                },
            );
        });
    }

    // ── load_from_keychain / save_to_keychain ─────────────────────────────────

    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn keychain_is_mocked_under_test() {
        // Guard: unit tests must never reach the OS keychain, where the app
        // keeps the user's real credentials.
        let e = entry("live-api-key").unwrap();
        assert!(
            e.get_credential()
                .downcast_ref::<keyring::mock::MockCredential>()
                .is_some(),
            "unit tests are talking to the real OS keychain"
        );
    }

    #[test]
    fn load_from_keychain_returns_none_when_nothing_is_stored() {
        // The mock store starts empty, so this no longer depends on the host.
        assert!(load_from_keychain(AlpacaEnv::Live).is_none());
        assert!(load_from_keychain(AlpacaEnv::Paper).is_none());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn save_to_keychain_succeeds_for_both_environments() {
        save_to_keychain(AlpacaEnv::Live, "test-cov-key", "test-cov-secret").unwrap();
        save_to_keychain(AlpacaEnv::Paper, "test-cov-key", "test-cov-secret").unwrap();
    }

    #[test]
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    fn save_to_keychain_is_unsupported_on_this_platform() {
        assert!(save_to_keychain(AlpacaEnv::Live, "k", "s").is_err());
    }

    // ── resolve_noninteractive ────────────────────────────────────────────────

    #[test]
    fn noninteractive_uses_per_env_vars() {
        with_no_env_creds(|| {
            temp_env::with_vars(
                [
                    ("PAPER_ALPACA_KEY", Some("paper-key")),
                    ("PAPER_ALPACA_SECRET", Some("paper-secret")),
                ],
                || {
                    let creds = resolve_noninteractive(AlpacaEnv::Paper).unwrap();
                    assert_eq!(creds.key, "paper-key");
                    assert_eq!(creds.secret, "paper-secret");
                    assert!(matches!(creds.env, AlpacaEnv::Paper));
                },
            );
        });
    }

    #[test]
    fn noninteractive_errors_instead_of_prompting_when_nothing_stored() {
        with_no_env_creds(|| {
            let err = resolve_noninteractive(AlpacaEnv::Live).unwrap_err();
            assert!(
                err.to_string().contains("LIVE_ALPACA_KEY"),
                "error should name the env var to set, got: {err}"
            );
        });
    }
}
