//! The error type returned by [`AlpacaClient`](crate::client::AlpacaClient).
use std::time::Duration;

/// Result alias using this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why an Alpaca request failed.
///
/// Match on the variant to react to the failure kind: back off on
/// [`Error::RateLimited`], re-authenticate on [`Error::Auth`], show the
/// message of [`Error::Api`]. The enum is `#[non_exhaustive]`, so new kinds
/// can be added without breaking callers that include a wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The API key or secret was rejected (HTTP 401).
    #[error("authentication failed (HTTP {status}): {message}")]
    Auth {
        /// The HTTP status, always 401 from this client.
        status: u16,
        /// The message Alpaca returned, or the start of the response body.
        message: String,
    },
    /// Too many requests (HTTP 429) and the retry budget is spent.
    #[error("rate limited{}", .retry_after.map(|d| format!(", retry after {}s", d.as_secs())).unwrap_or_default())]
    RateLimited {
        /// How long the server asked to wait, from the `Retry-After` header.
        retry_after: Option<Duration>,
    },
    /// Any other non-success status: a rejected request (4xx such as 403, 404
    /// or 422) or a server failure (5xx) that outlasted the retry budget.
    ///
    /// A 403 means the request was refused although the key was accepted, for
    /// example for insufficient buying power or shares.
    #[error("Alpaca API error (HTTP {status}): {message}")]
    Api {
        /// The HTTP status code.
        status: u16,
        /// The message Alpaca returned, or the start of the response body.
        message: String,
    },
    /// The request never completed: DNS, connection, TLS or a body that could
    /// not be read.
    #[error("network error: {0}")]
    Network(#[source] reqwest::Error),
    /// The server did not answer within the client's
    /// [`Timeouts`](crate::client::Timeouts).
    ///
    /// The server may still have acted on the request. After a timed-out order
    /// submission, look the order up with
    /// [`AlpacaClient::get_order_by_client_order_id`](crate::client::AlpacaClient::get_order_by_client_order_id)
    /// before submitting again.
    #[error("request timed out: {0}")]
    Timeout(#[source] reqwest::Error),
    /// The response was a success but not the JSON the client expected.
    #[error("could not decode the response from {endpoint}: {source}")]
    Decode {
        /// The request that produced it, e.g. `GET /account`.
        endpoint: String,
        /// What was wrong with the body.
        #[source]
        source: serde_json::Error,
    },
    /// A list could not be read to its end, so none of it is returned: a full
    /// page gave nothing to continue from.
    #[error("incomplete list: could not read past {fetched} orders")]
    Incomplete {
        /// How many orders had been read.
        fetched: usize,
    },
    /// The client could not be set up: a credential with characters that are
    /// not valid in an HTTP header, or an invalid proxy URL.
    #[error("invalid configuration: {0}")]
    Config(String),
}

impl From<reqwest::Error> for Error {
    fn from(source: reqwest::Error) -> Self {
        if source.is_timeout() {
            Self::Timeout(source)
        } else {
            Self::Network(source)
        }
    }
}

impl Error {
    /// The HTTP status behind this error, when there was a response.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Auth { status, .. } | Self::Api { status, .. } => Some(*status),
            Self::RateLimited { .. } => Some(429),
            _ => None,
        }
    }

    /// `true` for failures that may succeed if tried again later: rate
    /// limiting, a server error, a network failure or a timeout.
    /// Authentication and rejected requests will not.
    ///
    /// This does not mean that repeating the request is safe: an order whose
    /// submission failed this way may already have been accepted.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::RateLimited { .. } | Self::Network(_) | Self::Timeout(_) => true,
            Self::Api { status, .. } => *status >= 500,
            _ => false,
        }
    }
}

/// A short message from an error response body: the `message` field of
/// Alpaca's JSON error, else the start of the text, else the status phrase.
pub(crate) fn error_message(body: &[u8], status: reqwest::StatusCode) -> String {
    const MAX: usize = 200;
    let from_json = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned));
    let text = from_json.unwrap_or_else(|| String::from_utf8_lossy(body).trim().to_owned());
    if text.is_empty() {
        return status.canonical_reason().unwrap_or("no details").to_owned();
    }
    if text.chars().count() > MAX {
        format!("{}…", text.chars().take(MAX).collect::<String>())
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    #[test]
    fn status_is_reported_for_every_variant_that_has_one() {
        let auth = Error::Auth {
            status: 401,
            message: "no".into(),
        };
        assert_eq!(auth.status(), Some(401));
        let api = Error::Api {
            status: 422,
            message: "bad".into(),
        };
        assert_eq!(api.status(), Some(422));
        assert_eq!(Error::RateLimited { retry_after: None }.status(), Some(429));
        assert_eq!(Error::Config("x".into()).status(), None);
    }

    #[test]
    fn only_rate_limits_and_server_errors_are_transient() {
        assert!(Error::RateLimited { retry_after: None }.is_transient());
        assert!(Error::Api {
            status: 503,
            message: String::new()
        }
        .is_transient());
        assert!(!Error::Api {
            status: 422,
            message: String::new()
        }
        .is_transient());
        assert!(!Error::Auth {
            status: 401,
            message: String::new()
        }
        .is_transient());
        assert!(!Error::Config("x".into()).is_transient());
    }

    #[test]
    fn display_names_the_status_and_message() {
        let e = Error::Api {
            status: 422,
            message: "qty must be > 0".into(),
        };
        assert_eq!(
            e.to_string(),
            "Alpaca API error (HTTP 422): qty must be > 0"
        );
        let e = Error::Auth {
            status: 401,
            message: "unauthorized".into(),
        };
        assert!(e.to_string().contains("HTTP 401"));
    }

    #[test]
    fn rate_limit_display_includes_the_wait_only_when_known() {
        assert_eq!(
            Error::RateLimited { retry_after: None }.to_string(),
            "rate limited"
        );
        assert_eq!(
            Error::RateLimited {
                retry_after: Some(Duration::from_secs(7))
            }
            .to_string(),
            "rate limited, retry after 7s"
        );
    }

    #[test]
    fn decode_errors_name_the_endpoint_and_keep_the_cause() {
        let source = serde_json::from_str::<u32>("x").unwrap_err();
        let e = Error::Decode {
            endpoint: "GET /account".into(),
            source,
        };
        assert!(e.to_string().contains("GET /account"));
        assert!(std::error::Error::source(&e).is_some());
    }

    #[test]
    fn error_message_prefers_the_json_message_field() {
        let m = error_message(
            br#"{"code":40010001,"message":"qty must be > 0"}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        assert_eq!(m, "qty must be > 0");
    }

    #[test]
    fn error_message_falls_back_to_the_body_then_the_status_phrase() {
        assert_eq!(
            error_message(b"  upstream down \n", StatusCode::BAD_GATEWAY),
            "upstream down"
        );
        assert_eq!(error_message(b"", StatusCode::BAD_GATEWAY), "Bad Gateway");
        assert_eq!(
            error_message(br#"{"other":1}"#, StatusCode::BAD_REQUEST),
            r#"{"other":1}"#
        );
    }

    #[test]
    fn error_message_truncates_a_long_body() {
        let body = "x".repeat(500);
        let m = error_message(body.as_bytes(), StatusCode::BAD_REQUEST);
        assert_eq!(m.chars().count(), 201);
        assert!(m.ends_with('…'));
    }
}
