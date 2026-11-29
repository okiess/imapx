//! Command line surface (clap derive).

use std::path::PathBuf;

use chrono::{Duration, NaiveDate, Utc};
use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "imapx",
    version,
    about = "Minimal IMAP CLI for reading and tidying a mailbox",
    long_about = None,
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Config file (default: ~/.config/imapx/config.toml)
    #[arg(long, global = true, env = "IMAPX_CONFIG", value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Account name from the config file
    #[arg(
        long,
        short = 'a',
        global = true,
        env = "IMAPX_ACCOUNT",
        value_name = "NAME"
    )]
    pub account: Option<String>,

    /// Show what would be sent to the server, change nothing
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Confirm destructive operations
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,

    /// Print extra diagnostics on stderr
    #[arg(long, global = true)]
    pub debug: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List mailboxes
    Folders(FoldersArgs),
    /// List messages of a mailbox (newest first)
    List(ListArgs),
    /// Show one message in detail
    Show(ShowArgs),
    /// Change the \Seen or \Flagged flag
    Mark(MarkArgs),
    /// Move messages to trash (or delete them permanently)
    Rm(RmArgs),
    /// Move messages to another mailbox
    Move(MoveArgs),
    /// Config helpers
    Config(ConfigArgs),
}

#[derive(Debug, Args)]
pub struct OutputArgs {
    /// JSON object/array output
    #[arg(long, conflicts_with = "jsonl")]
    pub json: bool,
    /// NDJSON output (one JSON object per line)
    #[arg(long)]
    pub jsonl: bool,
    /// Only print UIDs, one per line
    #[arg(long)]
    pub quiet: bool,
    /// Comma separated field list, e.g. uid,from,subject
    #[arg(long, value_name = "FIELDS", value_delimiter = ',')]
    pub fields: Option<Vec<String>>,
}

#[derive(Debug, Args)]
pub struct FoldersArgs {
    /// Query mailboxes with MESSAGES and UNSEEN counts (one extra round trip each)
    #[arg(long)]
    pub counts: bool,
    /// Only mailboxes matching this IMAP LIST pattern
    #[arg(long, default_value = "*", value_name = "PATTERN")]
    pub pattern: String,
    #[command(flatten)]
    pub output: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Mailbox to list (default: INBOX)
    #[arg(value_name = "MAILBOX")]
    pub mailbox: Option<String>,
    /// Maximum number of messages, 0 means all
    #[arg(long, short = 'n', default_value_t = 20, value_name = "N")]
    pub limit: usize,
    /// Only unseen messages
    #[arg(long)]
    pub unread: bool,
    /// Only messages since this date (7d, 24h, today, 2026-11-01)
    #[arg(long, value_name = "WHEN", value_parser = parse_since)]
    pub since: Option<String>,
    /// Only messages from this sender (substring match)
    #[arg(long, value_name = "PATTERN")]
    pub from: Option<String>,
    /// Only messages with this subject text (substring match)
    #[arg(long, value_name = "PATTERN")]
    pub subject: Option<String>,
    #[command(flatten)]
    pub output: OutputArgs,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// UID of the message, optionally as MAILBOX/UID
    #[arg(value_name = "UID", value_parser = parse_uid_ref)]
    pub uid: String,
    /// Mailbox containing the message (default: INBOX)
    #[arg(long, short = 'f', value_name = "MAILBOX")]
    pub folder: Option<String>,
    /// Print the HTML part instead of converted text
    #[arg(long)]
    pub html: bool,
    /// Print the raw RFC 5322 message
    #[arg(long)]
    pub raw: bool,
    /// Print only the header block
    #[arg(long)]
    pub headers_only: bool,
    /// Limit the text body to N bytes, 0 means unlimited
    #[arg(long, default_value_t = 32768, value_name = "BYTES")]
    pub max_body_bytes: usize,
    #[command(flatten)]
    pub output: OutputArgs,
}

#[derive(Debug, Args)]
#[command(group(
    clap::ArgGroup::new("flag_action")
        .required(true)
        .multiple(false)
        .args(["read", "unread", "flag", "unflag"])
))]
pub struct MarkArgs {
    /// UIDs, or "all" for every message in the mailbox
    #[arg(value_name = "UID", required = true, value_parser = parse_uid_or_all)]
    pub uids: Vec<String>,
    /// Mailbox containing the messages (default: INBOX)
    #[arg(long, short = 'f', value_name = "MAILBOX")]
    pub folder: Option<String>,
    /// Set \Seen
    #[arg(long, group = "flag_action")]
    pub read: bool,
    /// Clear \Seen
    #[arg(long, group = "flag_action")]
    pub unread: bool,
    /// Set \Flagged
    #[arg(long, group = "flag_action")]
    pub flag: bool,
    /// Clear \Flagged
    #[arg(long, group = "flag_action")]
    pub unflag: bool,
}

#[derive(Debug, Args)]
pub struct RmArgs {
    /// UIDs, or "all" for every message in the mailbox
    #[arg(value_name = "UID", required = true, value_parser = parse_uid_or_all)]
    pub uids: Vec<String>,
    /// Mailbox containing the messages (default: INBOX)
    #[arg(long, short = 'f', value_name = "MAILBOX")]
    pub folder: Option<String>,
    /// Delete permanently instead of moving to trash (needs --yes)
    #[arg(long)]
    pub permanent: bool,
}

#[derive(Debug, Args)]
pub struct MoveArgs {
    /// UIDs, or "all" for every message in the mailbox
    #[arg(value_name = "UID", required = true, value_parser = parse_uid_or_all)]
    pub uids: Vec<String>,
    /// Destination mailbox
    #[arg(value_name = "MAILBOX")]
    pub target: String,
    /// Source mailbox (default: INBOX)
    #[arg(long, short = 'f', value_name = "MAILBOX")]
    pub folder: Option<String>,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Connect and verify config, credentials and mailboxes
    Check,
    /// Print the config file path in use
    Path,
    /// Print an example config file
    Example,
}

/// Default mailbox for all commands.
pub const DEFAULT_MAILBOX: &str = "INBOX";

impl ShowArgs {
    pub fn folder(&self) -> String {
        self.folder
            .clone()
            .unwrap_or_else(|| DEFAULT_MAILBOX.to_string())
    }
}

impl ListArgs {
    pub fn mailbox(&self) -> String {
        self.mailbox
            .clone()
            .unwrap_or_else(|| DEFAULT_MAILBOX.to_string())
    }
}

impl OutputArgs {
    pub fn mode(&self) -> OutputMode {
        if self.json {
            OutputMode::Json
        } else if self.jsonl {
            OutputMode::JsonLines
        } else if self.quiet {
            OutputMode::Quiet
        } else {
            OutputMode::Plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    Plain,
    Json,
    JsonLines,
    Quiet,
}

/// Accept `<uid>`, `<mailbox>/<uid>` and reject anything unparsable early.
fn parse_uid_ref(input: &str) -> Result<String, String> {
    let uid = match input.rsplit_once('/') {
        Some((folder, uid)) => {
            if folder.is_empty() {
                return Err(format!(
                    "missing mailbox in \"{input}\", expected MAILBOX/UID"
                ));
            }
            uid
        }
        None => input,
    };
    check_uid(uid)?;
    Ok(input.to_string())
}

/// Accept a positive UID or the literal `all`.
fn parse_uid_or_all(input: &str) -> Result<String, String> {
    if input.eq_ignore_ascii_case("all") {
        return Ok("all".to_string());
    }
    check_uid(input)?;
    Ok(input.to_string())
}

fn check_uid(value: &str) -> Result<(), String> {
    match value.parse::<u32>() {
        Ok(0) => Err("uid 0 is not valid (UIDs start at 1)".to_string()),
        Ok(_) => Ok(()),
        Err(_) => Err(format!(
            "invalid uid \"{value}\" (expected a number or \"all\")"
        )),
    }
}

/// Parse `--since`: relative (`7d`, `24h`), `today`, or an ISO date.
fn parse_since(input: &str) -> Result<String, String> {
    let value = input.trim();
    if value.is_empty() {
        return Err("empty date".to_string());
    }

    let now = Utc::now();
    let date: NaiveDate = if let Some(days) = value.strip_suffix('d') {
        let days: i64 = days
            .parse()
            .map_err(|_| format!("invalid day count: {input}"))?;
        (now - Duration::days(days.max(0))).date_naive()
    } else if let Some(hours) = value.strip_suffix('h') {
        let hours: i64 = hours
            .parse()
            .map_err(|_| format!("invalid hour count: {input}"))?;
        (now - Duration::hours(hours.max(0))).date_naive()
    } else if value.eq_ignore_ascii_case("today") {
        now.date_naive()
    } else if value.eq_ignore_ascii_case("yesterday") {
        (now - Duration::days(1)).date_naive()
    } else {
        NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .map_err(|_| format!("invalid date: {input} (expected 2026-11-01, 7d or today)"))?
    };

    Ok(date.format("%d-%b-%Y").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_iso_date() {
        assert_eq!(parse_since("2026-11-01").unwrap(), "01-Nov-2026");
    }

    #[test]
    fn parses_relative_days() {
        let expected = (Utc::now() - Duration::days(7))
            .date_naive()
            .format("%d-%b-%Y")
            .to_string();
        assert_eq!(parse_since("7d").unwrap(), expected);
    }

    #[test]
    fn uid_value_parsers() {
        assert_eq!(parse_uid_or_all("12").unwrap(), "12");
        assert_eq!(parse_uid_or_all("ALL").unwrap(), "all");
        assert!(parse_uid_or_all("0").is_err());
        assert!(parse_uid_or_all("abc").is_err());
        assert_eq!(parse_uid_ref("Archive/2026/42").unwrap(), "Archive/2026/42");
        assert!(parse_uid_ref("/42").is_err());
        assert!(parse_uid_ref("Archive/x").is_err());
    }

    #[test]
    fn rejects_bad_date() {
        assert!(parse_since("last week").is_err());
    }

    #[test]
    fn defaults_to_inbox() {
        let cli = Cli::try_parse_from(["imapx", "list"]).unwrap();
        match cli.command {
            Command::List(args) => assert_eq!(args.mailbox(), "INBOX"),
            _ => panic!("expected list"),
        }
    }
}
