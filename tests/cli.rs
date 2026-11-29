//! CLI-level tests: argument handling, exit codes, config errors.
//!
//! Everything here works without a network or a real IMAP server.

use std::fs;
use std::process::Command;

use assert_cmd::prelude::*;
use predicates::str::contains;
use tempfile::TempDir;

fn binary() -> Command {
    let mut command = Command::cargo_bin("imapx").expect("binary");
    // Keep the tests independent of the developer's environment.
    command.env_remove("IMAPX_CONFIG");
    command.env_remove("IMAPX_ACCOUNT");
    command.env_remove("IMAPX_PASSWORD");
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

const UNREACHABLE_CONFIG: &str = r#"
default_account = "test"

[accounts.test]
host = "127.0.0.1"
port = 1
username = "me@example.com"
security = "plain"
timeout_secs = 2

[accounts.test.auth]
password = "secret"
"#;

#[test]
fn help_is_short_and_lists_commands() {
    binary()
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("Usage: imapx"))
        .stdout(contains("folders"))
        .stdout(contains("list"))
        .stdout(contains("show"))
        .stdout(contains("--dry-run"));
}

#[test]
fn version_works() {
    binary()
        .arg("--version")
        .assert()
        .success()
        .stdout(contains("imapx"));
}

#[test]
fn unknown_subcommand_is_a_usage_error() {
    binary().arg("nonsense").assert().code(1);
}

#[test]
fn mark_without_flag_action_is_rejected() {
    binary()
        .args(["mark", "1"])
        .assert()
        .code(1)
        .stderr(contains("--read"));
}

#[test]
fn config_path_needs_no_file() {
    let dir = TempDir::new().expect("tempdir");
    binary()
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["config", "path"])
        .assert()
        .success()
        .stdout(contains("imapx/config.toml"));
}

#[test]
fn config_example_is_valid_toml() {
    let output = binary()
        .args(["config", "example"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(output).expect("utf8");
    assert!(text.contains("[accounts.main]"));
    assert!(text.contains("[accounts.main.auth]"));
}

#[test]
fn missing_config_is_reported() {
    let dir = TempDir::new().expect("tempdir");
    binary()
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["list"])
        .assert()
        .code(1)
        .stderr(contains("cannot read config"));
}

#[test]
fn invalid_default_account_names_the_problem() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(
        &dir,
        r#"
default_account = "nope"

[accounts.main]
host = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "PW"
"#,
    );
    binary()
        .args(["--config", path.to_str().unwrap(), "list"])
        .assert()
        .code(1)
        .stderr(contains("does not exist"));
}

#[test]
fn unknown_config_key_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(
        &dir,
        r#"
[accounts.main]
hostt = "imap.example.com"
username = "me@example.com"

[accounts.main.auth]
env = "PW"
"#,
    );
    binary()
        .args(["--config", path.to_str().unwrap(), "folders"])
        .assert()
        .code(1)
        .stderr(contains("unknown field"));
}

#[test]
fn unknown_account_lists_known_ones() {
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
            "--account",
            "nope",
            "folders",
        ])
        .assert()
        .code(1)
        .stderr(contains("known: main"));
}

#[test]
fn unreachable_server_exits_with_network_code() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, UNREACHABLE_CONFIG);
    binary()
        .args(["--config", path.to_str().unwrap(), "folders"])
        .assert()
        .code(4)
        .stderr(contains("connect"));
}

#[test]
fn dry_run_needs_a_server_too() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, UNREACHABLE_CONFIG);
    // Trash resolution needs LIST, so --dry-run still connects.
    binary()
        .args(["--config", path.to_str().unwrap(), "rm", "1", "--dry-run"])
        .assert()
        .code(4);
}

#[test]
fn invalid_uid_is_rejected_before_connecting() {
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(&dir, UNREACHABLE_CONFIG);
    // Would be exit code 4 if the transport came first.
    binary()
        .args(["--config", path.to_str().unwrap(), "show", "abc"])
        .assert()
        .code(1)
        .stderr(contains("invalid uid"));

    binary()
        .args(["--config", path.to_str().unwrap(), "mark", "0", "--read"])
        .assert()
        .code(1)
        .stderr(contains("uid 0"));
}
