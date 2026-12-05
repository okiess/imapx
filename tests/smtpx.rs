//! CLI-level tests for smtpx: argument handling and config errors.
//!
//! Everything here works without a network or a real SMTP server.

use std::fs;
use std::process::Command;

use assert_cmd::prelude::*;
use predicates::str::contains;
use tempfile::TempDir;

fn binary() -> Command {
    let mut command = Command::cargo_bin("smtpx").expect("binary");
    command.env_remove("SMTPX_CONFIG");
    command.env_remove("SMTPX_ACCOUNT");
    command
}

fn write_config(dir: &TempDir, body: &str) -> std::path::PathBuf {
    let path = dir.path().join("config.toml");
    fs::write(&path, body).expect("write config");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod");
    }
    path
}

/// SMTP host points at an unreachable port so tests stay offline.
const SMTP_CONFIG: &str = r#"
default_account = "main"

[accounts.main]
host = "127.0.0.1"
port = 1
username = "me@example.com"
security = "plain"
timeout_secs = 2

[accounts.main.auth]
password = "secret"

[accounts.main.smtp]
host = "127.0.0.1"
port = 1
security = "plain"
"#;

#[test]
fn help_lists_send() {
    binary()
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("send"));
}

#[test]
fn send_requires_to() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, SMTP_CONFIG);
    binary()
        .args(["--config", path.to_str().unwrap(), "send"])
        .assert()
        .code(1)
        .stderr(contains("--to"));
}

#[test]
fn missing_smtp_section_is_reported() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(
        &dir,
        r#"
[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
password = "pw"
"#,
    );
    binary()
        .args([
            "--config",
            path.to_str().unwrap(),
            "send",
            "--to",
            "a@example.com",
        ])
        .assert()
        .code(1)
        .stderr(contains("no [accounts.main.smtp] section"));
}

#[test]
fn invalid_recipient_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, SMTP_CONFIG);
    binary()
        .args([
            "--config",
            path.to_str().unwrap(),
            "send",
            "--to",
            "not-an-email",
        ])
        .assert()
        .code(1)
        .stderr(contains("invalid address"));
}

#[test]
fn dry_run_is_offline_and_prints_envelope() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, SMTP_CONFIG);
    binary()
        .args([
            "--config",
            path.to_str().unwrap(),
            "send",
            "--to",
            "a@example.com",
            "--subject",
            "Hi",
            "--body",
            "hello",
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(contains("dry-run: from:"))
        .stdout(contains("a@example.com"))
        .stdout(contains("hello"));
}

#[test]
fn sending_without_server_is_a_network_error() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, SMTP_CONFIG);
    binary()
        .args([
            "--config",
            path.to_str().unwrap(),
            "send",
            "--to",
            "a@example.com",
            "--body",
            "hello",
        ])
        .assert()
        .code(4)
        .stderr(contains("smtpx:"));
}
