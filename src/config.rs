//! Configuration loading and validation (`~/.config/imapx/config.toml`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::AppError;

const DEFAULT_TIMEOUT_SECS: u64 = 20;

/// Root of the config file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Account used when `--account` is not given.
    pub default_account: Option<String>,
    pub accounts: BTreeMap<String, Account>,
}

/// One IMAP account.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub security: Security,
    /// Mailbox used for "move to trash". Auto-detected when omitted.
    pub trash: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub auth: Auth,
    /// Optional SMTP settings used by `smtpx`. `smtpx` refuses to send without it.
    #[serde(default)]
    pub smtp: Option<SmtpConfig>,
}

/// Transport security of the IMAP connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Implicit TLS (usually port 993).
    #[default]
    Tls,
    /// Plain connection upgraded via `STARTTLS` (usually port 143).
    Starttls,
    /// No encryption. Needs an explicit opt-in on the command line.
    Plain,
}

/// SMTP settings for one account (`smtpx send`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmtpConfig {
    pub host: String,
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    /// Optional; defaults to the account username.
    pub username: Option<String>,
    #[serde(default)]
    pub security: SmtpSecurity,
    /// Optional; defaults to the account credentials when omitted.
    #[serde(default)]
    pub auth: Option<Auth>,
}

/// Transport security of the SMTP connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    /// Plain connection upgraded via `STARTTLS` (usually port 587).
    #[default]
    Starttls,
    /// Implicit TLS (usually port 465).
    Tls,
    /// No encryption. Needs an explicit opt-in on the command line.
    Plain,
}

/// Where the password comes from. Exactly one source is used.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    /// Name of an environment variable holding the password.
    pub env: Option<String>,
    /// Shell command that prints the password on stdout.
    pub command: Option<String>,
    /// File containing the password.
    pub file: Option<String>,
    /// macOS keychain item (service name). Not implemented yet.
    pub keyring: Option<String>,
    /// Plaintext password. Allowed, but discouraged.
    pub password: Option<String>,
}

impl Auth {
    /// True if no credential source is configured at all.
    pub fn is_empty(&self) -> bool {
        self.env.is_none()
            && self.command.is_none()
            && self.file.is_none()
            && self.keyring.is_none()
            && self.password.is_none()
    }
}

fn default_port() -> u16 {
    993
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_smtp_port() -> u16 {
    587
}

/// Resolve the config file path: `--config`, `$IMAPX_CONFIG`, else XDG-ish default.
pub fn resolve_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    if let Ok(value) = std::env::var("IMAPX_CONFIG")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    let base = match std::env::var("XDG_CONFIG_HOME") {
        Ok(value) if !value.is_empty() => PathBuf::from(value),
        _ => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config"),
    };
    base.join("imapx").join("config.toml")
}

/// Read and validate the config file.
pub fn load(path: &Path) -> Result<Config, AppError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        AppError::usage(format!(
            "cannot read config {}: {e} (create it, see README)",
            path.display()
        ))
    })?;
    let config: Config = toml::from_str(&text)
        .map_err(|e| AppError::usage(format!("invalid config {}: {e}", path.display())))?;
    config.validate()?;
    warn_if_world_readable(path);
    Ok(config)
}

impl Config {
    /// Structural validation; every message names the offending key.
    pub fn validate(&self) -> Result<(), AppError> {
        if self.accounts.is_empty() {
            return Err(AppError::usage(
                "config: no [accounts.<name>] section found",
            ));
        }
        for (name, account) in &self.accounts {
            if account.host.trim().is_empty() {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.host is empty"
                )));
            }
            if account.host.contains(char::is_whitespace) || account.host.contains('/') {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.host must be a bare hostname"
                )));
            }
            if account.username.trim().is_empty() {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.username is empty"
                )));
            }
            if account.port == 0 {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.port is 0"
                )));
            }
            if account.timeout_secs == 0 {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.timeout_secs must be greater than 0"
                )));
            }
            if account.auth.is_empty() {
                return Err(AppError::usage(format!(
                    "config: accounts.{name}.auth needs one of env, command, file, keyring or password"
                )));
            }
            if let Some(smtp) = &account.smtp {
                if smtp.host.trim().is_empty() {
                    return Err(AppError::usage(format!(
                        "config: accounts.{name}.smtp.host is empty"
                    )));
                }
                if smtp.host.contains(char::is_whitespace) || smtp.host.contains('/') {
                    return Err(AppError::usage(format!(
                        "config: accounts.{name}.smtp.host must be a bare hostname"
                    )));
                }
                if smtp.port == 0 {
                    return Err(AppError::usage(format!(
                        "config: accounts.{name}.smtp.port is 0"
                    )));
                }
            }
        }
        if let Some(default) = &self.default_account
            && !self.accounts.contains_key(default)
        {
            return Err(AppError::usage(format!(
                "config: default_account \"{default}\" does not exist"
            )));
        }
        Ok(())
    }

    /// Pick an account by name, or the configured/first one.
    pub fn account(&self, requested: Option<&str>) -> Result<(&String, &Account), AppError> {
        let name = match requested {
            Some(name) => name,
            None => match &self.default_account {
                Some(name) => name.as_str(),
                None => self
                    .accounts
                    .keys()
                    .next()
                    .map(String::as_str)
                    .ok_or_else(|| AppError::usage("config: no account configured"))?,
            },
        };
        match self.accounts.get_key_value(name) {
            Some((key, account)) => Ok((key, account)),
            None => Err(AppError::usage(format!(
                "config: unknown account \"{name}\" (known: {})",
                self.accounts.keys().cloned().collect::<Vec<_>>().join(", ")
            ))),
        }
    }
}

/// Warn (on stderr) when the config file is readable by others.
#[cfg(unix)]
fn warn_if_world_readable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            eprintln!(
                "imapx: warning: {} is mode {:o}, consider chmod 600",
                path.display(),
                mode & 0o777
            );
        }
    }
}

#[cfg(not(unix))]
fn warn_if_world_readable(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, String> {
        let config: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        config.validate().map_err(|e| e.to_string())?;
        Ok(config)
    }

    const MINIMAL: &str = r#"
default_account = "main"

[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "MAIN_PASS"
"#;

    #[test]
    fn parses_minimal_config() {
        let config = parse(MINIMAL).unwrap();
        let (name, account) = config.account(None).unwrap();
        assert_eq!(name, "main");
        assert_eq!(account.port, 993);
        assert_eq!(account.security, Security::Tls);
        assert_eq!(account.timeout_secs, 20);
    }

    #[test]
    fn rejects_unknown_keys() {
        let text = MINIMAL.replace("host =", "hostt =");
        let err = parse(&text).unwrap_err();
        assert!(err.contains("unknown field"), "unexpected message: {err}");
    }

    #[test]
    fn rejects_missing_auth() {
        let text = MINIMAL.replace("[accounts.main.auth]\nenv = \"MAIN_PASS\"\n", "");
        let err = parse(&text).unwrap_err();
        assert!(
            err.contains("auth needs one of"),
            "unexpected message: {err}"
        );
    }

    #[test]
    fn rejects_unknown_default_account() {
        let text = MINIMAL.replace("default_account = \"main\"", "default_account = \"nope\"");
        let err = parse(&text).unwrap_err();
        assert!(err.contains("does not exist"), "unexpected message: {err}");
    }

    #[test]
    fn rejects_empty_host() {
        let text = MINIMAL.replace("host = \"imap.example.com\"", "host = \" \"");
        let err = parse(&text).unwrap_err();
        assert!(err.contains("host is empty"), "unexpected message: {err}");
    }

    #[test]
    fn unknown_account_is_usage_error() {
        let config = parse(MINIMAL).unwrap();
        let err = config.account(Some("other")).unwrap_err();
        assert_eq!(err.kind(), crate::error::Kind::Usage);
        assert!(err.to_string().contains("unknown account"));
    }

    #[test]
    fn falls_back_to_first_account() {
        let text = MINIMAL.replace("default_account = \"main\"\n", "");
        let config = parse(&text).unwrap();
        assert_eq!(config.account(None).unwrap().0, "main");
    }

    #[test]
    fn missing_smtp_section_is_allowed() {
        let config = parse(MINIMAL).unwrap();
        assert!(config.accounts["main"].smtp.is_none());
    }

    #[test]
    fn parses_smtp_section_with_defaults() {
        let text = r#"
[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "PW"

[accounts.main.smtp]
host = "smtp.example.com"
"#;
        let config = parse(text).unwrap();
        let smtp = config.accounts["main"].smtp.as_ref().unwrap();
        assert_eq!(smtp.host, "smtp.example.com");
        assert_eq!(smtp.port, 587);
        assert_eq!(smtp.security, SmtpSecurity::Starttls);
        assert!(smtp.username.is_none());
        assert!(smtp.auth.is_none());
    }

    #[test]
    fn parses_smtp_username_and_auth_override() {
        let text = r#"
[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "PW"

[accounts.main.smtp]
host = "smtp.example.com"
port = 465
security = "tls"
username = "sender@example.com"

[accounts.main.smtp.auth]
env = "SMTP_PW"
"#;
        let config = parse(text).unwrap();
        let smtp = config.accounts["main"].smtp.as_ref().unwrap();
        assert_eq!(smtp.port, 465);
        assert_eq!(smtp.security, SmtpSecurity::Tls);
        assert_eq!(smtp.username.as_deref(), Some("sender@example.com"));
        assert_eq!(smtp.auth.as_ref().unwrap().env.as_deref(), Some("SMTP_PW"));
    }

    #[test]
    fn rejects_empty_smtp_host() {
        let text = r#"
[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "PW"

[accounts.main.smtp]
host = " "
"#;
        let err = parse(text).unwrap_err();
        assert!(err.contains("smtp.host is empty"), "unexpected: {err}");
    }
}
