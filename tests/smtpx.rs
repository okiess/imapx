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

/// Minimal local SMTP server that accepts one message and captures its DATA.
fn spawn_capturing_smtp() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let mut writer = stream.try_clone().expect("clone");
        let mut reader = BufReader::new(stream);
        let _ = writer.write_all(b"220 fake ESMTP\r\n");
        let mut in_data = false;
        let mut data = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).expect("read") == 0 {
                break;
            }
            if in_data {
                if line == ".\r\n" {
                    in_data = false;
                    sink.lock().expect("lock").push(data.clone());
                    let _ = writer.write_all(b"250 ok\r\n");
                } else {
                    data.push_str(&line);
                }
                continue;
            }
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("EHLO") {
                let _ = writer.write_all(b"250-fake\r\n250 AUTH PLAIN\r\n");
            } else if upper.starts_with("AUTH") {
                let _ = writer.write_all(b"235 ok\r\n");
            } else if upper.starts_with("DATA") {
                in_data = true;
                let _ = writer.write_all(b"354 go\r\n");
            } else if upper.starts_with("QUIT") {
                let _ = writer.write_all(b"221 bye\r\n");
                break;
            } else {
                let _ = writer.write_all(b"250 ok\r\n");
            }
        }
    });
    (port, captured)
}

#[test]
fn sent_message_sets_content_type_and_safe_encoding() {
    let (port, captured) = spawn_capturing_smtp();
    let dir = TempDir::new().expect("tempdir");
    let path = write_config(
        &dir,
        &format!(
            r#"
default_account = "main"

[accounts.main]
host = "127.0.0.1"
port = {port}
username = "me@example.com"
security = "plain"

[accounts.main.auth]
password = "secret"

[accounts.main.smtp]
host = "127.0.0.1"
port = {port}
security = "plain"
"#
        ),
    );
    binary()
        .args([
            "--config",
            path.to_str().unwrap(),
            "send",
            "--to",
            "a@example.com",
            "--subject",
            "Grüße",
            "--body",
            "Grüße aus Köln",
        ])
        .assert()
        .success()
        .stdout("");

    let raw = {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(raw) = captured.lock().expect("lock").pop() {
                break raw;
            }
            assert!(std::time::Instant::now() < deadline, "no message captured");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let raw = raw.replace("\r\n..", "\r\n.");
    assert!(
        raw.contains("Content-Type: text/plain; charset=utf-8"),
        "missing content type in:\n{raw}"
    );
    let encoding = raw
        .lines()
        .find_map(|line| line.strip_prefix("Content-Transfer-Encoding: "))
        .expect("content transfer encoding")
        .trim()
        .to_ascii_lowercase();
    assert!(
        matches!(encoding.as_str(), "quoted-printable" | "base64"),
        "unsafe encoding: {encoding}"
    );
    let parsed = mail_parser::MessageParser::new()
        .parse(raw.as_bytes())
        .expect("parsed message");
    assert_eq!(
        parsed.body_text(0).as_deref().map(str::trim),
        Some("Grüße aus Köln")
    );
}
