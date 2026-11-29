//! Error types with stable exit codes.
//!
//! Every user-visible failure is an [`AppError`], which carries a [`Kind`] that
//! maps 1:1 to the documented process exit code.

use std::fmt;

/// Failure classes, each with a stable exit code (see README).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Bad arguments or bad configuration.
    Usage,
    /// UID or mailbox does not exist.
    NotFound,
    /// Login rejected by the server.
    Auth,
    /// Network, TLS or timeout problem.
    Network,
    /// Server answered `NO`/`BAD` or sent garbage.
    Server,
    /// Destructive action without `--yes`.
    Refused,
}

impl Kind {
    pub fn code(self) -> u8 {
        match self {
            Kind::Usage => 1,
            Kind::NotFound => 2,
            Kind::Auth => 3,
            Kind::Network => 4,
            Kind::Server => 5,
            Kind::Refused => 6,
        }
    }
}

/// An error with an exit code and a message that is safe to print.
#[derive(Debug)]
pub struct AppError {
    kind: Kind,
    message: String,
}

impl AppError {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Kind::Usage, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(Kind::NotFound, message)
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(Kind::Auth, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(Kind::Network, message)
    }

    pub fn server(message: impl Into<String>) -> Self {
        Self::new(Kind::Server, message)
    }

    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(Kind::Refused, message)
    }

    /// Only needed by tests today; kept because it documents the mapping.
    #[allow(dead_code)]
    pub fn kind(&self) -> Kind {
        self.kind
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

/// Map any error to (exit code, message). Unknown errors are treated as usage errors.
pub fn classify(err: &anyhow::Error) -> (u8, String) {
    match err.downcast_ref::<AppError>() {
        Some(app) => (app.kind.code(), app.message.clone()),
        None => (Kind::Usage.code(), format!("{err:#}")),
    }
}

/// Translate an IMAP protocol error into an [`AppError`].
pub fn from_imap(context: &str, err: imap::Error) -> AppError {
    use imap::Error;
    match err {
        Error::No(msg) if is_auth_failure(&msg) => {
            AppError::auth(format!("{context}: authentication failed ({msg})"))
        }
        Error::No(msg) => AppError::server(format!("{context}: no ({msg})")),
        Error::Bad(msg) => AppError::server(format!("{context}: bad ({msg})")),
        Error::Io(e) => AppError::network(format!("{context}: {}", e)),
        Error::ConnectionLost => AppError::network(format!("{context}: connection lost")),
        Error::Tls(e) => AppError::network(format!("{context}: tls: {e}")),
        Error::TlsHandshake(e) => AppError::network(format!("{context}: tls handshake: {e}")),
        Error::Validate(e) => AppError::usage(format!("{context}: invalid input: {e}")),
        Error::Parse(e) => AppError::server(format!("{context}: unparsable response: {e}")),
        other => AppError::server(format!("{context}: {other}")),
    }
}

fn is_auth_failure(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("auth")
        || lower.contains("login")
        || lower.contains("credentials")
        || lower.contains("password")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(Kind::Usage.code(), 1);
        assert_eq!(Kind::NotFound.code(), 2);
        assert_eq!(Kind::Auth.code(), 3);
        assert_eq!(Kind::Network.code(), 4);
        assert_eq!(Kind::Server.code(), 5);
        assert_eq!(Kind::Refused.code(), 6);
    }

    #[test]
    fn classifies_app_error_and_plain_anyhow() {
        let app: anyhow::Error = AppError::refused("need --yes").into();
        assert_eq!(classify(&app), (6, "need --yes".to_string()));

        let other = anyhow::anyhow!("boom");
        assert_eq!(classify(&other).0, 1);
    }

    #[test]
    fn detects_auth_failures() {
        assert!(is_auth_failure(
            "[AUTHENTICATIONFAILED] Invalid credentials"
        ));
        assert!(!is_auth_failure("Mailbox does not exist"));
    }
}
