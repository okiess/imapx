//! smtpx - send an email (minimal, agent friendly).
//!
//! Reads the same config file as `imapx` and sends a text/plain message via
//! SMTP. No attachments, no HTML body, no receiving.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use imapx::config::{self, SmtpConfig, SmtpSecurity};
use imapx::credentials;
use imapx::error::{AppError, classify};

use lettre::message::{Mailbox, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};

#[derive(Debug, Parser)]
#[command(
    name = "smtpx",
    version,
    about = "Minimal SMTP CLI for sending email from scripts and agents",
    long_about = None,
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Config file (default: ~/.config/imapx/config.toml, shared with imapx)
    #[arg(long, global = true, env = "SMTPX_CONFIG", value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Account name from the config file
    #[arg(
        long,
        short = 'a',
        global = true,
        env = "SMTPX_ACCOUNT",
        value_name = "NAME"
    )]
    pub account: Option<String>,

    /// Print what would be sent, change nothing (offline)
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Print extra diagnostics on stderr
    #[arg(long, global = true)]
    pub debug: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Send an email (body from --body or stdin)
    Send(SendArgs),
}

#[derive(Debug, Args)]
pub struct SendArgs {
    /// Recipient address(es), repeatable or comma-separated
    #[arg(long, required = true, value_name = "ADDR", value_delimiter = ',')]
    pub to: Vec<String>,

    /// Cc recipient address(es)
    #[arg(long, value_name = "ADDR", value_delimiter = ',')]
    pub cc: Vec<String>,

    /// Bcc recipient address(es)
    #[arg(long, value_name = "ADDR", value_delimiter = ',')]
    pub bcc: Vec<String>,

    /// Subject line
    #[arg(long, value_name = "TEXT")]
    pub subject: Option<String>,

    /// Message body (if omitted, read from stdin)
    #[arg(long, value_name = "TEXT")]
    pub body: Option<String>,

    /// Sender address (default: the account/smtp username)
    #[arg(long, value_name = "ADDR")]
    pub from: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(err) => {
            let informational = matches!(
                err.kind(),
                clap::error::ErrorKind::DisplayHelp
                    | clap::error::ErrorKind::DisplayVersion
                    | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            );
            let _ = err.print();
            return ExitCode::from(if informational { 0 } else { 1 });
        }
    };
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let (code, message) = classify(&err);
            eprintln!("smtpx: {message}");
            ExitCode::from(code)
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let Command::Send(args) = &cli.command;
    let config_path = config::resolve_path(cli.config.as_deref());
    let config = config::load(&config_path)?;
    let (account_name, account) = config.account(cli.account.as_deref())?;

    let smtp = account.smtp.as_ref().ok_or_else(|| {
        AppError::usage(format!(
            "config: account \"{account_name}\" has no [accounts.{account_name}.smtp] section"
        ))
    })?;

    let smtp_username = smtp
        .username
        .clone()
        .unwrap_or_else(|| account.username.clone());
    let from = resolve_from(args.from.as_deref(), &smtp_username)?;
    let to = parse_mailboxes(&args.to)?;
    let cc = parse_mailboxes(&args.cc)?;
    let bcc = parse_mailboxes(&args.bcc)?;
    let body = read_body(args.body.as_deref())?;

    let message = build_message(&from, &to, &cc, &bcc, args.subject.as_deref(), &body)?;

    if cli.dry_run {
        print_dry_run(&from, &to, &cc, &bcc, args.subject.as_deref(), &body);
        return Ok(());
    }

    if cli.debug {
        eprintln!(
            "smtpx: connecting to {}:{} as {} ({:?})",
            smtp.host, smtp.port, smtp_username, smtp.security
        );
    }

    let auth = smtp
        .auth
        .as_ref()
        .filter(|a| !a.is_empty())
        .unwrap_or(&account.auth);
    let password = credentials::resolve(account_name, auth)?;
    let credentials = Credentials::new(smtp_username.clone(), password);
    let mailer = build_mailer(smtp, credentials)?;

    mailer.send(&message).map_err(|e| from_smtp("SMTP", &e))?;

    eprintln!(
        "smtpx: sent to {} ({})",
        format_mailboxes(&to),
        plural(to.len(), "recipient")
    );
    Ok(())
}

fn resolve_from(explicit: Option<&str>, default: &str) -> Result<Mailbox, AppError> {
    let text = explicit.unwrap_or(default);
    text.parse::<Mailbox>()
        .map_err(|e| AppError::usage(format!("invalid from address \"{text}\": {e}")))
}

fn parse_mailboxes(addresses: &[String]) -> Result<Vec<Mailbox>, AppError> {
    addresses
        .iter()
        .map(|address| {
            address
                .parse::<Mailbox>()
                .map_err(|e| AppError::usage(format!("invalid address \"{address}\": {e}")))
        })
        .collect()
}

fn read_body(explicit: Option<&str>) -> Result<String, AppError> {
    if let Some(body) = explicit {
        return Ok(body.to_string());
    }
    let mut buffer = String::new();
    std::io::stdin()
        .read_to_string(&mut buffer)
        .map_err(|e| AppError::usage(format!("cannot read body from stdin: {e}")))?;
    Ok(buffer)
}

fn build_message(
    from: &Mailbox,
    to: &[Mailbox],
    cc: &[Mailbox],
    bcc: &[Mailbox],
    subject: Option<&str>,
    body: &str,
) -> Result<Message, AppError> {
    let mut builder = Message::builder().from(from.clone());
    for mailbox in to {
        builder = builder.to(mailbox.clone());
    }
    builder = match subject {
        Some(value) if !value.is_empty() => builder.subject(value),
        _ => builder,
    };
    for mailbox in cc {
        builder = builder.cc(mailbox.clone());
    }
    for mailbox in bcc {
        builder = builder.bcc(mailbox.clone());
    }
    builder
        .singlepart(SinglePart::plain(body.to_string()))
        .map_err(|e| AppError::usage(format!("invalid message: {e}")))
}

fn build_mailer(smtp: &SmtpConfig, credentials: Credentials) -> Result<SmtpTransport, AppError> {
    let builder = match smtp.security {
        SmtpSecurity::Tls => SmtpTransport::relay(&smtp.host),
        SmtpSecurity::Starttls => SmtpTransport::starttls_relay(&smtp.host),
        SmtpSecurity::Plain => Ok(SmtpTransport::builder_dangerous(&smtp.host)),
    }
    .map_err(|e| from_smtp("SMTP", &e))?;

    Ok(builder.port(smtp.port).credentials(credentials).build())
}

fn print_dry_run(
    from: &Mailbox,
    to: &[Mailbox],
    cc: &[Mailbox],
    bcc: &[Mailbox],
    subject: Option<&str>,
    body: &str,
) {
    println!("dry-run: from:    {from}");
    println!("dry-run: to:      {}", format_mailboxes(to));
    if !cc.is_empty() {
        println!("dry-run: cc:      {}", format_mailboxes(cc));
    }
    if !bcc.is_empty() {
        println!("dry-run: bcc:     {}", format_mailboxes(bcc));
    }
    println!("dry-run: subject: {}", subject.unwrap_or(""));
    println!("dry-run: body:");
    println!("{body}");
}

fn format_mailboxes(mailboxes: &[Mailbox]) -> String {
    mailboxes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// Map a lettre SMTP error to an [`AppError`] with a stable exit code.
fn from_smtp(context: &str, err: &lettre::transport::smtp::Error) -> AppError {
    let text = err.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("auth")
        || lower.contains("credential")
        || lower.contains("login")
        || lower.contains("password")
    {
        AppError::auth(format!("{context}: authentication failed ({text})"))
    } else if err.is_tls()
        || err.is_timeout()
        || err.is_transport_shutdown()
        || lower.contains("connection")
        || lower.contains("network")
        || lower.contains("refused")
    {
        AppError::network(format!("{context}: {text}"))
    } else {
        AppError::server(format!("{context}: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn formatted(subject: &str, body: &str) -> String {
        let from: Mailbox = "me@example.com".parse().expect("from");
        let to: Vec<Mailbox> = vec!["a@example.com".parse().expect("to")];
        let message = build_message(&from, &to, &[], &[], Some(subject), body).expect("message");
        String::from_utf8(message.formatted()).expect("utf-8 message")
    }

    fn transfer_encoding(message: &str) -> String {
        message
            .lines()
            .find_map(|line| line.strip_prefix("Content-Transfer-Encoding: "))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    }

    #[test]
    fn ascii_body_sets_plain_utf8_content_type_and_7bit() {
        let message = formatted("Hi", "hello");
        assert!(message.contains("Content-Type: text/plain; charset=utf-8"));
        assert_eq!(transfer_encoding(&message), "7bit");
    }

    #[test]
    fn umlaut_body_is_safely_encoded() {
        let message = formatted("Grüße", "Grüße aus Köln");
        assert!(message.contains("Content-Type: text/plain; charset=utf-8"));
        assert!(
            matches!(
                transfer_encoding(&message).as_str(),
                "quoted-printable" | "base64"
            ),
            "unexpected encoding: {}",
            transfer_encoding(&message)
        );
        let body = message.split_once("\r\n\r\n").expect("header/body split").1;
        assert!(!body.contains('ü') && !body.contains('ö'), "raw 8-bit body");
    }

    #[test]
    fn umlaut_body_round_trips() {
        let message = formatted("Grüße", "Grüße aus Köln");
        let parsed = mail_parser::MessageParser::new()
            .parse(message.as_bytes())
            .expect("parsed message");
        assert_eq!(
            parsed.body_text(0).as_deref().map(str::trim),
            Some("Grüße aus Köln")
        );
    }
}
