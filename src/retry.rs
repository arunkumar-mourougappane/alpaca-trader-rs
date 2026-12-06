//! Retry and backoff policy shared by the REST client and the stream reconnects.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

/// How many times, and how patiently, a request is retried.
///
/// A request is retried for HTTP 429 and 5xx responses, and a `GET` also when
/// it times out. A 429 waits for the server's `Retry-After`; a 5xx or a timeout
/// waits an exponentially growing, jittered delay. Authentication failures and
/// rejected requests are never retried.
///
/// `POST` requests are retried on 429 only. A 429 means the request was not
/// processed, but after a 5xx or a timeout it may have been, and retrying an
/// order submission could place it twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts including the first; `1` disables retrying.
    pub max_attempts: u32,
    /// Delay before the first retry of a 5xx or a timeout; doubled for each one
    /// after.
    pub base_delay: Duration,
    /// The longest any single wait may be, including a `Retry-After` from the
    /// server, so a bad header cannot stall a caller for minutes.
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(10),
        }
    }
}

impl RetryPolicy {
    /// A policy that never retries.
    pub fn none() -> Self {
        Self {
            max_attempts: 1,
            ..Self::default()
        }
    }

    /// The wait before retry number `retry` (0 for the first retry).
    ///
    /// `retry_after` is the server's request, honoured as given but capped at
    /// `max_delay`. Without it the delay is `base_delay * 2^retry`, capped, and
    /// jittered by `random`.
    pub fn delay(&self, retry: u32, retry_after: Option<Duration>, random: u64) -> Duration {
        match retry_after {
            Some(wait) => wait.min(self.max_delay),
            None => jittered(backoff(self.base_delay, retry, self.max_delay), random),
        }
    }
}

/// `base * 2^attempt`, never more than `max`.
pub fn backoff(base: Duration, attempt: u32, max: Duration) -> Duration {
    base.saturating_mul(2u32.saturating_pow(attempt)).min(max)
}

/// `delay` scaled to between half and all of itself, by `random`.
///
/// Spreading retries out stops many clients that failed together from all
/// coming back at the same instant.
pub fn jittered(delay: Duration, random: u64) -> Duration {
    let half = delay / 2;
    // Fraction in [0, 1] from the top 32 bits.
    let fraction = f64::from((random >> 32) as u32) / f64::from(u32::MAX);
    half + delay.saturating_sub(half).mul_f64(fraction)
}

/// A random `u64` without a dependency on a random-number crate: the standard
/// library seeds every `RandomState` from the operating system.
pub fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Parse a `Retry-After` header given as a number of seconds. The HTTP-date
/// form is not supported and is treated as absent.
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn the_default_policy_is_three_attempts() {
        let p = RetryPolicy::default();
        assert_eq!(p.max_attempts, 3);
        assert!(p.base_delay < p.max_delay);
    }

    #[test]
    fn none_makes_a_single_attempt() {
        assert_eq!(RetryPolicy::none().max_attempts, 1);
    }

    #[test]
    fn backoff_doubles_each_attempt_and_is_capped() {
        let base = Duration::from_millis(100);
        assert_eq!(backoff(base, 0, S(10)), Duration::from_millis(100));
        assert_eq!(backoff(base, 1, S(10)), Duration::from_millis(200));
        assert_eq!(backoff(base, 3, S(10)), Duration::from_millis(800));
        assert_eq!(backoff(base, 10, S(10)), S(10));
    }

    #[test]
    fn backoff_does_not_overflow_for_absurd_attempts() {
        assert_eq!(backoff(S(1), u32::MAX, S(30)), S(30));
        assert_eq!(backoff(Duration::MAX, 5, S(30)), S(30));
    }

    #[test]
    fn jitter_stays_between_half_and_all_of_the_delay() {
        let d = S(10);
        assert_eq!(jittered(d, 0), S(5));
        assert_eq!(jittered(d, u64::MAX), d);
        let mid = jittered(d, 1u64 << 63);
        assert!(mid > S(5) && mid < d, "{mid:?}");
    }

    #[test]
    fn jitter_of_zero_is_zero() {
        assert_eq!(jittered(Duration::ZERO, u64::MAX), Duration::ZERO);
    }

    #[test]
    fn random_values_differ() {
        let a = random_u64();
        let b = random_u64();
        assert_ne!(a, b, "two RandomStates should not collide");
    }

    #[test]
    fn retry_after_is_honoured_exactly_when_within_the_cap() {
        let p = RetryPolicy::default();
        assert_eq!(p.delay(0, Some(S(3)), 0), S(3));
        assert_eq!(p.delay(2, Some(Duration::ZERO), 0), Duration::ZERO);
    }

    #[test]
    fn retry_after_is_capped_at_max_delay() {
        let p = RetryPolicy {
            max_delay: S(5),
            ..RetryPolicy::default()
        };
        assert_eq!(p.delay(0, Some(S(3600)), 0), S(5));
    }

    #[test]
    fn without_retry_after_the_delay_grows_with_jitter() {
        let p = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_millis(100),
            max_delay: S(10),
        };
        // Top of the jitter range is the plain exponential value.
        assert_eq!(p.delay(0, None, u64::MAX), Duration::from_millis(100));
        assert_eq!(p.delay(2, None, u64::MAX), Duration::from_millis(400));
        // Bottom is half of it.
        assert_eq!(p.delay(2, None, 0), Duration::from_millis(200));
    }

    #[test]
    fn retry_after_parses_seconds_only() {
        assert_eq!(parse_retry_after("7"), Some(S(7)));
        assert_eq!(parse_retry_after(" 0 "), Some(Duration::ZERO));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(parse_retry_after("-1"), None);
        assert_eq!(parse_retry_after(""), None);
    }
}
