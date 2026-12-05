//! Password resolution. Values are never logged or echoed.

use std::path::PathBuf;

use crate::config::Auth;
use crate::error::AppError;

/// Resolve the password for an account (or an SMTP override) from an [`Auth`].
///
/// Order: `auth.env` (if configured) -> `IMAPX_PASSWORD_<ACCOUNT>` -> `IMAPX_PASSWORD`
/// -> `auth.command` -> `auth.file` -> `auth.password`.
pub fn resolve(account_name: &str, auth: &Auth) -> Result<String, AppError> {
    if let Some(var) = &auth.env
        && let Ok(value) = std::env::var(var)
        && !value.is_empty()
    {
        return Ok(value);
    }

    for var in generic_env_names(account_name) {
        if let Ok(value) = std::env::var(&var)
            && !value.is_empty()
        {
            return Ok(value);
        }
    }

    if let Some(command) = &auth.command {
        return run_command(account_name, command);
    }

    if let Some(file) = &auth.file {
        return read_file(account_name, file);
    }

    if let Some(keyring) = &auth.keyring {
        return Err(AppError::usage(format!(
            "config: accounts.{account_name}.auth.keyring (\"{keyring}\") is not supported yet; \
             use command = \"security find-generic-password ... -w\" instead"
        )));
    }

    if let Some(password) = &auth.password
        && !password.is_empty()
    {
        return Ok(password.clone());
    }

    Err(AppError::usage(no_source_message(account_name, auth)))
}

fn no_source_message(account_name: &str, auth: &Auth) -> String {
    let mut tried = Vec::new();
    if let Some(var) = &auth.env {
        tried.push(format!("${var} is not set"));
    }
    for var in generic_env_names(account_name) {
        tried.push(format!("${var} is not set"));
    }
    if auth.command.is_none() && auth.file.is_none() && auth.password.is_none() {
        tried.push("no command/file/password configured".to_string());
    }
    format!(
        "config: no password for account \"{account_name}\" ({})",
        tried.join("; ")
    )
}

fn generic_env_names(account_name: &str) -> Vec<String> {
    let mut sanitized: String = account_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    sanitized.shrink_to_fit();
    vec![
        format!("IMAPX_PASSWORD_{sanitized}"),
        "IMAPX_PASSWORD".to_string(),
    ]
}

fn run_command(account_name: &str, command: &str) -> Result<String, AppError> {
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .output()
        .map_err(|e| AppError::usage(format!("accounts.{account_name}.auth.command: {e}")))?;
    if !output.status.success() {
        return Err(AppError::usage(format!(
            "accounts.{account_name}.auth.command failed with status {}",
            output.status
        )));
    }
    let password = String::from_utf8(output.stdout)
        .map_err(|_| {
            AppError::usage(format!(
                "accounts.{account_name}.auth.command: output is not utf-8"
            ))
        })?
        .trim()
        .to_string();
    if password.is_empty() {
        return Err(AppError::usage(format!(
            "accounts.{account_name}.auth.command produced an empty password"
        )));
    }
    Ok(password)
}

fn read_file(account_name: &str, file: &str) -> Result<String, AppError> {
    let path = expand_tilde(file);
    let password = std::fs::read_to_string(&path).map_err(|e| {
        AppError::usage(format!(
            "accounts.{account_name}.auth.file {}: {e}",
            path.display()
        ))
    })?;
    let password = password.trim().to_string();
    if password.is_empty() {
        return Err(AppError::usage(format!(
            "accounts.{account_name}.auth.file {} is empty",
            path.display()
        )));
    }
    Ok(password)
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Account, Auth};

    fn account(auth: Auth) -> Account {
        Account {
            host: "imap.example.com".into(),
            port: 993,
            username: "me@example.com".into(),
            security: Default::default(),
            trash: None,
            timeout_secs: 20,
            auth,
            smtp: None,
        }
    }

    #[test]
    fn configured_env_wins() {
        // SAFETY: single-threaded test setup before any thread spawns.
        unsafe { std::env::set_var("IMAPX_TEST_ENV_PASS", "from-env") };
        let acc = account(Auth {
            env: Some("IMAPX_TEST_ENV_PASS".into()),
            password: Some("plaintext".into()),
            ..Default::default()
        });
        assert_eq!(resolve("test", &acc.auth).unwrap(), "from-env");
        unsafe { std::env::remove_var("IMAPX_TEST_ENV_PASS") };
    }

    #[test]
    fn generic_env_falls_back() {
        unsafe { std::env::set_var("IMAPX_PASSWORD_MAIN", "generic") };
        let acc = account(Auth::default());
        assert_eq!(resolve("main", &acc.auth).unwrap(), "generic");
        unsafe { std::env::remove_var("IMAPX_PASSWORD_MAIN") };
    }

    #[test]
    fn plaintext_password_is_last_resort() {
        let acc = account(Auth {
            password: Some("secret".into()),
            ..Default::default()
        });
        assert_eq!(resolve("plain", &acc.auth).unwrap(), "secret");
    }

    #[test]
    fn command_output_is_trimmed() {
        let acc = account(Auth {
            command: Some("printf 'cmd-pass\\n'".into()),
            ..Default::default()
        });
        assert_eq!(resolve("cmd", &acc.auth).unwrap(), "cmd-pass");
    }

    #[test]
    fn failing_command_is_usage_error() {
        let acc = account(Auth {
            command: Some("exit 7".into()),
            ..Default::default()
        });
        let err = resolve("cmd", &acc.auth).unwrap_err();
        assert_eq!(err.kind(), crate::error::Kind::Usage);
    }

    #[test]
    fn keyring_is_reported_as_unsupported() {
        let acc = account(Auth {
            keyring: Some("imap".into()),
            ..Default::default()
        });
        let err = resolve("kr", &acc.auth).unwrap_err();
        assert!(err.to_string().contains("not supported yet"));
    }

    #[test]
    fn file_credentials_are_read_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw");
        std::fs::write(&path, "file-pass\n").unwrap();
        let acc = account(Auth {
            file: Some(path.to_string_lossy().into_owned()),
            ..Default::default()
        });
        assert_eq!(resolve("file", &acc.auth).unwrap(), "file-pass");
    }

    #[test]
    fn missing_everything_names_the_account() {
        let acc = account(Auth::default());
        let err = resolve("lonely", &acc.auth).unwrap_err();
        assert!(err.to_string().contains("\"lonely\""));
    }
}
