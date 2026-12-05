//! Implementation of the subcommands, independent of clap and of the process.

use crate::cli::{FoldersArgs, ListArgs, MarkArgs, MoveArgs, RmArgs, ShowArgs};
use crate::connection::{Capabilities, FlagOp, MailClient};
use crate::message;
use crate::output::{self, ListRow, ShowFormat};
use imapx::config::Account;
use imapx::error::AppError;

/// Mailbox used when the caller does not name one.
const DEFAULT_MAILBOX: &str = "INBOX";

/// Casing-insensitive fallbacks used when the server exposes no `\Trash` attribute.
const TRASH_CANDIDATES: [&str; 6] = [
    "Trash",
    "Papierkorb",
    "Deleted",
    "Deleted Items",
    "Deleted Messages",
    "INBOX.Trash",
];

/// Flags that control mutating commands.
#[derive(Debug, Clone, Copy)]
pub struct MutateOptions {
    pub dry_run: bool,
    pub yes: bool,
}

/// `imapx folders`
pub fn folders(client: &mut dyn MailClient, args: &FoldersArgs) -> Result<(), AppError> {
    let entries = client.list_mailboxes(&args.pattern)?;
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let status = if args.counts && entry.selectable {
            client.status(&entry.name).ok()
        } else {
            None
        };
        rows.push((entry, status));
    }
    output::folders(&rows, args.output.mode(), &args.output.fields)
}

/// `imapx list`
pub fn list(client: &mut dyn MailClient, args: &ListArgs) -> Result<(), AppError> {
    let mailbox = args.mailbox();
    client.examine(&mailbox)?;

    let criteria = build_criteria(args);
    let mut uids = client.search(&criteria)?;
    uids.truncate_from_end(args.limit);

    let rows = if uids.is_empty() {
        Vec::new()
    } else {
        let mut fetched = client.fetch_headers(&uids)?;
        fetched.sort_by_key(|message| std::cmp::Reverse(message.uid));
        fetched.iter().map(ListRow::from_raw).collect()
    };

    output::list(&rows, args.output.mode(), &args.output.fields)
}

/// `imapx show`
pub fn show(client: &mut dyn MailClient, args: &ShowArgs) -> Result<(), AppError> {
    let (folder_from_ref, uid) = parse_message_ref(&args.uid);
    let folder = folder_from_ref.unwrap_or_else(|| args.folder());
    let uid = uid.ok_or_else(|| {
        AppError::usage(format!(
            "invalid uid \"{}\" (expected <uid> or <mailbox>/<uid>)",
            args.uid
        ))
    })?;

    client.examine(&folder)?;
    let raw = client
        .fetch_message(uid)?
        .ok_or_else(|| AppError::not_found(format!("uid {uid} not found in {folder}")))?;

    let parsed = match &raw.body {
        Some(body) => message::parse_message(body),
        None => Default::default(),
    };
    let format = ShowFormat {
        html: args.html,
        raw: args.raw,
        headers_only: args.headers_only,
        max_body_bytes: args.max_body_bytes,
    };
    output::show(
        &raw,
        &parsed,
        &folder,
        &format,
        args.output.mode(),
        &args.output.fields,
    )
}

/// `imapx mark`
pub fn mark(
    client: &mut dyn MailClient,
    args: &MarkArgs,
    options: MutateOptions,
) -> Result<(), AppError> {
    let op = flag_op(args)?;
    let folder = args
        .folder
        .clone()
        .unwrap_or_else(|| DEFAULT_MAILBOX.to_string());
    let uids = resolve_uids(client, &folder, &args.uids)?;

    if uids.is_empty() {
        eprintln!("imapx: no matching messages in {folder}");
        return Ok(());
    }

    if options.dry_run {
        println!(
            "dry-run: UID STORE {} {}",
            crate::connection::uid_set(&uids),
            op.store_arg()
        );
        return Ok(());
    }

    client.select(&folder)?;
    client.store_flags(&uids, op)?;
    report(&uids, &format!("{} in {folder}", action_label(op)));
    Ok(())
}

/// `imapx rm`
pub fn rm(
    client: &mut dyn MailClient,
    capabilities: Capabilities,
    account: &Account,
    args: &RmArgs,
    options: MutateOptions,
) -> Result<(), AppError> {
    let folder = args
        .folder
        .clone()
        .unwrap_or_else(|| DEFAULT_MAILBOX.to_string());
    let uids = resolve_uids(client, &folder, &args.uids)?;
    if uids.is_empty() {
        eprintln!("imapx: no matching messages in {folder}");
        return Ok(());
    }
    let set = crate::connection::uid_set(&uids);

    if args.permanent {
        // A dry run changes nothing, so it needs no confirmation.
        if options.dry_run {
            println!("dry-run: UID STORE {set} +FLAGS.SILENT (\\Deleted)");
            println!("dry-run: {}", expunge_command(&set, capabilities.uidplus));
            return Ok(());
        }
        require_yes(options)?;
        client.select(&folder)?;
        client.mark_deleted(&uids)?;
        client.expunge(&uids, capabilities.uidplus)?;
        report(&uids, &format!("deleted permanently from {folder}"));
        return Ok(());
    }

    let trash = resolve_trash(client, account.trash.as_deref(), &folder)?;
    if trash.eq_ignore_ascii_case(&folder) {
        return Err(AppError::usage(format!(
            "trash and source are both {folder}; use --permanent --yes to delete"
        )));
    }
    client.select(&folder)?;

    if options.dry_run {
        if capabilities.imap_move {
            println!("dry-run: UID MOVE {set} {trash}");
        } else {
            println!("dry-run: UID COPY {set} {trash}");
            println!("dry-run: UID STORE {set} +FLAGS.SILENT (\\Deleted)");
            println!("dry-run: {}", expunge_command(&set, capabilities.uidplus));
        }
        return Ok(());
    }

    if capabilities.imap_move {
        client.move_to(&uids, &trash)?;
    } else {
        client.copy(&uids, &trash)?;
        client.mark_deleted(&uids)?;
        client.expunge(&uids, capabilities.uidplus)?;
    }
    report(&uids, &format!("moved to {trash} from {folder}"));
    Ok(())
}

/// `imapx move`
pub fn move_messages(
    client: &mut dyn MailClient,
    capabilities: Capabilities,
    args: &MoveArgs,
    options: MutateOptions,
) -> Result<(), AppError> {
    let folder = args
        .folder
        .clone()
        .unwrap_or_else(|| DEFAULT_MAILBOX.to_string());
    if args.target.eq_ignore_ascii_case(&folder) {
        return Err(AppError::usage(format!(
            "source and destination are both {folder}"
        )));
    }
    let uids = resolve_uids(client, &folder, &args.uids)?;
    if uids.is_empty() {
        eprintln!("imapx: no matching messages in {folder}");
        return Ok(());
    }
    let set = crate::connection::uid_set(&uids);
    let target = &args.target;

    if options.dry_run {
        if capabilities.imap_move {
            println!("dry-run: UID MOVE {set} {target}");
        } else {
            println!("dry-run: UID COPY {set} {target}");
            println!("dry-run: UID STORE {set} +FLAGS.SILENT (\\Deleted)");
            println!("dry-run: {}", expunge_command(&set, capabilities.uidplus));
        }
        return Ok(());
    }

    client.select(&folder)?;
    if capabilities.imap_move {
        client.move_to(&uids, target)?;
    } else {
        client.copy(&uids, target)?;
        client.mark_deleted(&uids)?;
        client.expunge(&uids, capabilities.uidplus)?;
    }
    report(&uids, &format!("moved to {target} from {folder}"));
    Ok(())
}

/// `imapx config check`
pub fn config_check(
    client: &mut dyn MailClient,
    capabilities: Capabilities,
    account_name: &str,
    account: &Account,
) -> Result<(), AppError> {
    let mailboxes = client.list_mailboxes("*")?;
    let trash = resolve_trash(client, account.trash.as_deref(), DEFAULT_MAILBOX).ok();

    println!("account:    {account_name}");
    println!("host:       {}:{}", account.host, account.port);
    println!("security:   {:?}", account.security);
    println!("username:   {}", account.username);
    println!("mailboxes:  {}", mailboxes.len());
    println!(
        "trash:      {}",
        trash
            .as_deref()
            .unwrap_or("not detected (set `trash` in the config)")
    );
    println!(
        "capability: MOVE={} UIDPLUS={}",
        capabilities.imap_move, capabilities.uidplus
    );
    Ok(())
}

fn report(uids: &[u32], message: &str) {
    for uid in uids {
        println!("{uid}");
    }
    eprintln!("imapx: {message} ({} message(s))", uids.len());
}

fn require_yes(options: MutateOptions) -> Result<(), AppError> {
    if options.yes {
        return Ok(());
    }
    Err(AppError::refused(
        "permanent delete needs --yes (use imapx rm <uid> without --permanent to move to trash)",
    ))
}

fn expunge_command(set: &str, uidplus: bool) -> String {
    if uidplus {
        format!("UID EXPUNGE {set}")
    } else {
        "EXPUNGE".to_string()
    }
}

fn action_label(op: FlagOp) -> &'static str {
    match op {
        FlagOp::Read => "marked as read",
        FlagOp::Unread => "marked as unread",
        FlagOp::Flag => "flagged",
        FlagOp::Unflag => "unflagged",
    }
}

fn flag_op(args: &MarkArgs) -> Result<FlagOp, AppError> {
    if args.read {
        Ok(FlagOp::Read)
    } else if args.unread {
        Ok(FlagOp::Unread)
    } else if args.flag {
        Ok(FlagOp::Flag)
    } else if args.unflag {
        Ok(FlagOp::Unflag)
    } else {
        Err(AppError::usage(
            "mark needs one of --read, --unread, --flag, --unflag",
        ))
    }
}

/// Turn `--uids` arguments into a concrete UID list. `all` selects everything.
fn resolve_uids(
    client: &mut dyn MailClient,
    folder: &str,
    tokens: &[String],
) -> Result<Vec<u32>, AppError> {
    let wants_all = tokens.iter().any(|token| token.eq_ignore_ascii_case("all"));
    if wants_all {
        client.select(folder)?;
        let mut all = client.search("ALL")?;
        all.sort_unstable();
        return Ok(all);
    }

    let mut uids = Vec::with_capacity(tokens.len());
    for token in tokens {
        let uid: u32 = token.parse().map_err(|_| {
            AppError::usage(format!(
                "invalid uid \"{token}\" (expected a number or \"all\")"
            ))
        })?;
        if uid == 0 {
            return Err(AppError::usage("uid 0 is not valid (UIDs start at 1)"));
        }
        uids.push(uid);
    }
    uids.sort_unstable();
    uids.dedup();
    Ok(uids)
}

/// Build the IMAP `SEARCH` criteria for `imapx list`.
fn build_criteria(args: &ListArgs) -> String {
    let mut parts: Vec<String> = Vec::new();
    if args.unread {
        parts.push("UNSEEN".to_string());
    }
    if let Some(since) = &args.since {
        parts.push(format!("SINCE {since}"));
    }
    if let Some(from) = args.from.as_deref().filter(|value| !value.is_empty()) {
        parts.push(format!("FROM {}", quote(from)));
    }
    if let Some(subject) = args.subject.as_deref().filter(|value| !value.is_empty()) {
        parts.push(format!("SUBJECT {}", quote(subject)));
    }
    if parts.is_empty() {
        "ALL".to_string()
    } else {
        parts.join(" ")
    }
}

fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Resolve the trash mailbox: config, `\Trash` attribute, then name heuristics.
fn resolve_trash(
    client: &mut dyn MailClient,
    configured: Option<&str>,
    current_mailbox: &str,
) -> Result<String, AppError> {
    if let Some(trash) = configured.filter(|value| !value.is_empty()) {
        return Ok(trash.to_string());
    }

    let mailboxes = client.list_mailboxes("*")?;
    if let Some(found) = mailboxes
        .iter()
        .find(|mailbox| mailbox.attributes.iter().any(|a| is_trash_attribute(a)))
    {
        return Ok(found.name.clone());
    }
    for candidate in TRASH_CANDIDATES {
        if let Some(found) = mailboxes
            .iter()
            .find(|mailbox| mailbox.name.eq_ignore_ascii_case(candidate))
            && found.selectable
        {
            return Ok(found.name.clone());
        }
    }

    Err(AppError::usage(format!(
        "no trash mailbox found for {current_mailbox}; set `trash = \"Mailbox/Name\"` in the account config"
    )))
}

fn is_trash_attribute(attribute: &str) -> bool {
    let trimmed = attribute.trim_start_matches('\\');
    trimmed.eq_ignore_ascii_case("trash")
}

/// Splits `FOLDER/UID` references; a bare UID keeps the default folder.
fn parse_message_ref(input: &str) -> (Option<String>, Option<u32>) {
    match input.rsplit_once('/') {
        Some((folder, uid)) => (Some(folder.to_string()), uid.parse().ok()),
        None => (None, input.parse().ok()),
    }
}

/// Small extension so `list` can cap the result set without extra collect+reverse.
trait TruncateFromEnd {
    fn truncate_from_end(&mut self, limit: usize);
}

impl TruncateFromEnd for Vec<u32> {
    fn truncate_from_end(&mut self, limit: usize) {
        if limit > 0 && self.len() > limit {
            let start = self.len() - limit;
            self.drain(..start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{ListArgs, OutputArgs};
    use crate::connection::{MailboxEntry, MailboxStatus, RawMessage};

    fn list_args() -> ListArgs {
        ListArgs {
            mailbox: None,
            limit: 20,
            unread: false,
            since: None,
            from: None,
            subject: None,
            output: OutputArgs {
                json: false,
                jsonl: false,
                quiet: false,
                fields: None,
            },
        }
    }

    struct MockClient {
        mailboxes: Vec<MailboxEntry>,
        all_uids: Vec<u32>,
        stored: Vec<(Vec<u32>, FlagOp)>,
        copied: Vec<(Vec<u32>, String)>,
        moved: Vec<(Vec<u32>, String)>,
        deleted: Vec<Vec<u32>>,
        expunged: Vec<Vec<u32>>,
        selected: Option<String>,
    }

    impl Default for MockClient {
        fn default() -> Self {
            Self {
                mailboxes: vec![mailbox("INBOX", &[]), mailbox("Trash", &["\\Trash"])],
                all_uids: vec![1, 2, 3],
                stored: Vec::new(),
                copied: Vec::new(),
                moved: Vec::new(),
                deleted: Vec::new(),
                expunged: Vec::new(),
                selected: None,
            }
        }
    }

    fn mailbox(name: &str, attributes: &[&str]) -> MailboxEntry {
        MailboxEntry {
            name: name.to_string(),
            attributes: attributes.iter().map(|a| a.to_string()).collect(),
            delimiter: Some("/".to_string()),
            selectable: true,
        }
    }

    impl MailClient for MockClient {
        fn capabilities(&mut self) -> Result<Capabilities, AppError> {
            Ok(Capabilities::default())
        }
        fn list_mailboxes(&mut self, _pattern: &str) -> Result<Vec<MailboxEntry>, AppError> {
            Ok(self.mailboxes.clone())
        }
        fn status(&mut self, _mailbox: &str) -> Result<MailboxStatus, AppError> {
            Ok(MailboxStatus {
                messages: 3,
                unseen: 1,
            })
        }
        fn examine(&mut self, _mailbox: &str) -> Result<(), AppError> {
            Ok(())
        }
        fn select(&mut self, mailbox: &str) -> Result<(), AppError> {
            self.selected = Some(mailbox.to_string());
            Ok(())
        }
        fn search(&mut self, _criteria: &str) -> Result<Vec<u32>, AppError> {
            Ok(self.all_uids.clone())
        }
        fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<RawMessage>, AppError> {
            Ok(uids
                .iter()
                .map(|uid| RawMessage {
                    uid: *uid,
                    ..Default::default()
                })
                .collect())
        }
        fn fetch_message(&mut self, uid: u32) -> Result<Option<RawMessage>, AppError> {
            Ok(Some(RawMessage {
                uid,
                ..Default::default()
            }))
        }
        fn store_flags(&mut self, uids: &[u32], op: FlagOp) -> Result<(), AppError> {
            self.stored.push((uids.to_vec(), op));
            Ok(())
        }
        fn copy(&mut self, uids: &[u32], target: &str) -> Result<(), AppError> {
            self.copied.push((uids.to_vec(), target.to_string()));
            Ok(())
        }
        fn move_to(&mut self, uids: &[u32], target: &str) -> Result<(), AppError> {
            self.moved.push((uids.to_vec(), target.to_string()));
            Ok(())
        }
        fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), AppError> {
            self.deleted.push(uids.to_vec());
            Ok(())
        }
        fn expunge(&mut self, uids: &[u32], _uidplus: bool) -> Result<(), AppError> {
            self.expunged.push(uids.to_vec());
            Ok(())
        }
        fn logout(&mut self) -> Result<(), AppError> {
            Ok(())
        }
    }

    fn account() -> Account {
        Account {
            host: "imap.example.com".into(),
            port: 993,
            username: "me@example.com".into(),
            security: Default::default(),
            trash: None,
            timeout_secs: 20,
            auth: Default::default(),
            smtp: None,
        }
    }

    #[test]
    fn criteria_defaults_to_all() {
        assert_eq!(build_criteria(&list_args()), "ALL");
    }

    #[test]
    fn criteria_combine_filters() {
        let mut args = list_args();
        args.unread = true;
        args.since = Some("01-Nov-2026".into());
        args.from = Some("mario".into());
        args.subject = Some("update".into());
        assert_eq!(
            build_criteria(&args),
            "UNSEEN SINCE 01-Nov-2026 FROM \"mario\" SUBJECT \"update\""
        );
    }

    #[test]
    fn criteria_escape_quotes() {
        let mut args = list_args();
        args.subject = Some("say \"hi\"".into());
        assert_eq!(build_criteria(&args), "SUBJECT \"say \\\"hi\\\"\"");
    }

    #[test]
    fn limit_keeps_newest_uids() {
        let mut uids = vec![1, 2, 3, 4, 5];
        uids.truncate_from_end(2);
        assert_eq!(uids, vec![4, 5]);
    }

    #[test]
    fn limit_zero_keeps_everything() {
        let mut uids = vec![1, 2, 3];
        uids.truncate_from_end(0);
        assert_eq!(uids, vec![1, 2, 3]);
    }

    #[test]
    fn parses_folder_uid_refs() {
        assert_eq!(parse_message_ref("42"), (None, Some(42)));
        assert_eq!(
            parse_message_ref("Archive/2026/42"),
            (Some("Archive/2026".to_string()), Some(42))
        );
    }

    #[test]
    fn mark_all_uses_search() {
        let mut client = MockClient::default();
        let args = MarkArgs {
            uids: vec!["all".into()],
            folder: None,
            read: true,
            unread: false,
            flag: false,
            unflag: false,
        };
        mark(
            &mut client,
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap();
        assert_eq!(client.stored, vec![(vec![1, 2, 3], FlagOp::Read)]);
    }

    #[test]
    fn mark_rejects_unknown_uid_token() {
        let mut client = MockClient::default();
        let args = MarkArgs {
            uids: vec!["abc".into()],
            folder: None,
            read: true,
            unread: false,
            flag: false,
            unflag: false,
        };
        let err = mark(
            &mut client,
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), imapx::error::Kind::Usage);
    }

    #[test]
    fn rm_requires_yes_for_permanent_delete() {
        let mut client = MockClient::default();
        let account = account();
        let args = RmArgs {
            uids: vec!["1".into()],
            folder: None,
            permanent: true,
        };
        let err = rm(
            &mut client,
            Capabilities::default(),
            &account,
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), imapx::error::Kind::Refused);
        assert!(client.deleted.is_empty());
    }

    #[test]
    fn permanent_dry_run_needs_no_yes() {
        let mut client = MockClient::default();
        let account = account();
        let args = RmArgs {
            uids: vec!["1".into()],
            folder: None,
            permanent: true,
        };
        rm(
            &mut client,
            Capabilities::default(),
            &account,
            &args,
            MutateOptions {
                dry_run: true,
                yes: false,
            },
        )
        .expect("dry run must not require --yes");
        assert!(client.deleted.is_empty());
        assert!(client.expunged.is_empty());
    }

    #[test]
    fn rm_uses_move_capability_when_available() {
        let mut client = MockClient::default();
        let account = account();
        let args = RmArgs {
            uids: vec!["1".into(), "2".into()],
            folder: None,
            permanent: false,
        };
        rm(
            &mut client,
            Capabilities {
                imap_move: true,
                uidplus: true,
            },
            &account,
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap();
        assert_eq!(client.moved, vec![(vec![1, 2], "Trash".to_string())]);
        assert!(client.deleted.is_empty());
    }

    #[test]
    fn rm_falls_back_to_copy_and_expunge() {
        let mut client = MockClient::default();
        let account = account();
        let args = RmArgs {
            uids: vec!["7".into()],
            folder: None,
            permanent: false,
        };
        rm(
            &mut client,
            Capabilities::default(),
            &account,
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap();
        assert_eq!(client.copied, vec![(vec![7], "Trash".to_string())]);
        assert_eq!(client.deleted, vec![vec![7]]);
        assert_eq!(client.expunged, vec![vec![7]]);
    }

    #[test]
    fn dry_run_changes_nothing() {
        let mut client = MockClient::default();
        let account = account();
        let args = RmArgs {
            uids: vec!["3".into()],
            folder: None,
            permanent: false,
        };
        rm(
            &mut client,
            Capabilities {
                imap_move: true,
                uidplus: true,
            },
            &account,
            &args,
            MutateOptions {
                dry_run: true,
                yes: false,
            },
        )
        .unwrap();
        assert!(client.moved.is_empty());
    }

    #[test]
    fn configured_trash_wins() {
        let mut client = MockClient::default();
        let trash = resolve_trash(&mut client, Some("INBOX/Bin"), "INBOX").unwrap();
        assert_eq!(trash, "INBOX/Bin");
    }

    #[test]
    fn trash_attribute_is_used() {
        let mut client = MockClient {
            mailboxes: vec![mailbox("INBOX", &[]), mailbox("Waste", &["\\Trash"])],
            ..Default::default()
        };
        let _ = &mut client;
        assert_eq!(resolve_trash(&mut client, None, "INBOX").unwrap(), "Waste");
    }

    #[test]
    fn trash_name_heuristic_is_used() {
        let mut client = MockClient {
            mailboxes: vec![mailbox("INBOX", &[]), mailbox("Papierkorb", &[])],
            ..Default::default()
        };
        let _ = &mut client;
        assert_eq!(
            resolve_trash(&mut client, None, "INBOX").unwrap(),
            "Papierkorb"
        );
    }

    #[test]
    fn missing_trash_is_an_error() {
        let mut client = MockClient {
            mailboxes: vec![mailbox("INBOX", &[])],
            ..Default::default()
        };
        let err = resolve_trash(&mut client, None, "INBOX").unwrap_err();
        assert_eq!(err.kind(), imapx::error::Kind::Usage);
        assert!(err.to_string().contains("trash"));
    }

    #[test]
    fn move_rejects_same_folder() {
        let mut client = MockClient::default();
        let args = MoveArgs {
            uids: vec!["1".into()],
            target: "inbox".into(),
            folder: None,
        };
        let err = move_messages(
            &mut client,
            Capabilities::default(),
            &args,
            MutateOptions {
                dry_run: false,
                yes: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), imapx::error::Kind::Usage);
    }

    #[test]
    fn folders_with_counts_calls_status() {
        let mut client = MockClient::default();
        let args = FoldersArgs {
            counts: true,
            pattern: "*".into(),
            output: OutputArgs {
                json: false,
                jsonl: false,
                quiet: true,
                fields: None,
            },
        };
        folders(&mut client, &args).unwrap();
    }

    #[test]
    fn unknown_field_lists_allowed_values() {
        let mut client = MockClient::default();
        let mut args = list_args();
        args.output.fields = Some(vec!["bogus".into()]);
        let err = list(&mut client, &args).unwrap_err();
        assert!(
            err.to_string()
                .contains("uid, date, from, subject, size, flags")
        );
    }
}
