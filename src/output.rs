//! Output rendering: plain/TSV (default), JSON, NDJSON and quiet UID lists.

use serde_json::{Map, Value, json};

use crate::cli::OutputMode;
use crate::connection::{MailboxEntry, MailboxStatus, RawMessage};
use crate::error::AppError;
use crate::message::{self, ParsedMessage, Summary};

/// A message row as shown by `imapx list`.
#[derive(Debug, Clone)]
pub struct ListRow {
    pub uid: u32,
    pub date: Option<String>,
    pub from: Option<String>,
    pub subject: Option<String>,
    pub size: Option<u32>,
    pub flags: Vec<String>,
}

/// Fields understood by `--fields`.
pub const LIST_FIELDS: [&str; 7] = ["uid", "date", "from", "subject", "size", "flags", "unread"];

/// Columns printed by default (tab separated, one message per line).
pub const LIST_PLAIN_FIELDS: [&str; 6] = ["uid", "date", "from", "subject", "size", "flags"];

impl ListRow {
    /// Build a row from a fetched header block.
    pub fn from_raw(raw: &RawMessage) -> ListRow {
        let summary: Summary = match &raw.header {
            Some(header) => message::parse_summary(header),
            None => Summary::default(),
        };
        ListRow {
            uid: raw.uid,
            date: summary.date.clone().or_else(|| raw.internal_date.clone()),
            from: summary.from,
            subject: summary.subject,
            size: raw.size,
            flags: raw.flags.iter().map(|flag| trim_flag(flag)).collect(),
        }
    }

    fn is_unread(&self) -> bool {
        !self.flags.iter().any(|flag| flag == "seen")
    }

    fn field(&self, name: &str) -> Option<Value> {
        match name {
            "uid" => Some(json!(self.uid)),
            "unread" => Some(json!(self.is_unread())),
            "date" => Some(opt_string(&self.date)),
            "from" => Some(opt_string(&self.from)),
            "subject" => Some(opt_string(&self.subject)),
            "size" => Some(self.size.map_or(Value::Null, |s| json!(s))),
            "flags" => Some(json!(self.flags)),
            _ => None,
        }
    }

    fn plain_field(&self, name: &str) -> String {
        match name {
            "uid" => self.uid.to_string(),
            "unread" => self.is_unread().to_string(),
            "date" => self.date.clone().unwrap_or_default(),
            "from" => self.from.clone().unwrap_or_default(),
            "subject" => self.subject.clone().unwrap_or_default(),
            "size" => self.size.map(|s| s.to_string()).unwrap_or_default(),
            "flags" => self.flags.join(","),
            _ => String::new(),
        }
    }

    /// Semantic flag view used by `list`: `unread` when `\Seen` is missing.
    fn flag_summary(flags: &[String]) -> String {
        let mut parts = Vec::new();
        if !flags.iter().any(|f| f == "seen") {
            parts.push("unread");
        }
        if flags.iter().any(|f| f == "flagged") {
            parts.push("flagged");
        }
        if flags.iter().any(|f| f == "answered") {
            parts.push("answered");
        }
        if flags.iter().any(|f| f == "draft") {
            parts.push("draft");
        }
        parts.join(",")
    }
}

fn trim_flag(flag: &str) -> String {
    flag.trim_start_matches('\\').to_ascii_lowercase()
}

fn opt_string(value: &Option<String>) -> Value {
    match value {
        Some(text) => json!(text),
        None => Value::Null,
    }
}

fn validate_fields(fields: &[String], allowed: &[&str]) -> Result<(), AppError> {
    for field in fields {
        if !allowed.contains(&field.as_str()) {
            return Err(AppError::usage(format!(
                "unknown field \"{field}\" (allowed: {})",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn selected_fields(requested: &Option<Vec<String>>, default: &[&str]) -> Vec<String> {
    match requested {
        Some(fields) if !fields.is_empty() => fields.clone(),
        _ => default.iter().map(|f| f.to_string()).collect(),
    }
}

fn print_json(value: &Value, mode: OutputMode) {
    match mode {
        OutputMode::JsonLines => {
            // Callers pass an array for jsonl; print each item on its own line.
            if let Value::Array(items) = value {
                for item in items {
                    println!("{item}");
                }
            } else {
                println!("{value}");
            }
        }
        _ => match serde_json::to_string_pretty(value) {
            Ok(text) => println!("{text}"),
            Err(err) => eprintln!("imapx: json: {err}"),
        },
    }
}

/// Render the message list.
pub fn list(
    rows: &[ListRow],
    mode: OutputMode,
    fields: &Option<Vec<String>>,
) -> Result<(), AppError> {
    if let Some(fields) = fields {
        validate_fields(fields, &LIST_FIELDS)?;
    }

    match mode {
        OutputMode::Quiet => {
            for row in rows {
                println!("{}", row.uid);
            }
            return Ok(());
        }
        OutputMode::Json | OutputMode::JsonLines => {
            let selected = selected_fields(fields, &LIST_FIELDS);
            let items: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let mut object = Map::new();
                    for field in &selected {
                        if let Some(value) = row.field(field) {
                            object.insert(field.clone(), value);
                        }
                    }
                    Value::Object(object)
                })
                .collect();
            print_json(&Value::Array(items), mode);
            return Ok(());
        }
        OutputMode::Plain => {}
    }

    let selected = selected_fields(fields, &LIST_PLAIN_FIELDS);
    for row in rows {
        let columns: Vec<String> = selected
            .iter()
            .map(|field| {
                if field == "flags" {
                    ListRow::flag_summary(&row.flags)
                } else {
                    row.plain_field(field)
                }
            })
            .collect();
        println!("{}", columns.join("\t"));
    }
    Ok(())
}

/// Fields understood by `folders --fields`.
pub const FOLDER_FIELDS: [&str; 4] = ["name", "messages", "unseen", "attributes"];

/// Render `imapx folders`.
pub fn folders(
    entries: &[(MailboxEntry, Option<MailboxStatus>)],
    mode: OutputMode,
    fields: &Option<Vec<String>>,
) -> Result<(), AppError> {
    if let Some(fields) = fields {
        validate_fields(fields, &FOLDER_FIELDS)?;
    }
    // Without counts only the name is interesting, so no empty columns appear.
    let default_fields: &[&str] = if entries.iter().any(|(_, status)| status.is_some()) {
        &FOLDER_FIELDS[..3]
    } else {
        &FOLDER_FIELDS[..1]
    };
    let selected = selected_fields(fields, default_fields);

    match mode {
        OutputMode::Quiet => {
            for (entry, _) in entries {
                println!("{}", entry.name);
            }
            return Ok(());
        }
        OutputMode::Json | OutputMode::JsonLines => {
            let items: Vec<Value> = entries
                .iter()
                .map(|(entry, status)| {
                    let mut object = Map::new();
                    for field in &selected {
                        let value = match field.as_str() {
                            "name" => json!(entry.name),
                            "messages" => status.map_or(Value::Null, |s| json!(s.messages)),
                            "unseen" => status.map_or(Value::Null, |s| json!(s.unseen)),
                            "attributes" => json!(entry.attributes),
                            _ => Value::Null,
                        };
                        object.insert(field.clone(), value);
                    }
                    Value::Object(object)
                })
                .collect();
            print_json(&Value::Array(items), mode);
            return Ok(());
        }
        OutputMode::Plain => {}
    }

    for (entry, status) in entries {
        let mut columns: Vec<String> = selected
            .iter()
            .map(|field| match field.as_str() {
                "name" => entry.name.clone(),
                "messages" => status.map(|s| s.messages.to_string()).unwrap_or_default(),
                "unseen" => status.map(|s| s.unseen.to_string()).unwrap_or_default(),
                "attributes" => entry.attributes.join(","),
                _ => String::new(),
            })
            .collect();
        if let Some(status) = status
            && !selected.iter().any(|f| f == "messages")
        {
            columns.push(status.messages.to_string());
        }
        println!("{}", columns.join("\t"));
    }
    Ok(())
}

/// Output format for `imapx show`.
pub struct ShowFormat {
    pub html: bool,
    pub raw: bool,
    pub headers_only: bool,
    pub max_body_bytes: usize,
}

/// Render the detail view.
pub fn show(
    raw: &RawMessage,
    parsed: &ParsedMessage,
    folder: &str,
    format: &ShowFormat,
    mode: OutputMode,
    fields: &Option<Vec<String>>,
) -> Result<(), AppError> {
    const SHOW_FIELDS: [&str; 11] = [
        "uid",
        "date",
        "from",
        "to",
        "cc",
        "subject",
        "message_id",
        "size",
        "flags",
        "text",
        "attachments",
    ];
    if let Some(fields) = fields {
        validate_fields(fields, &SHOW_FIELDS)?;
    }

    let (text, truncated) = match (&parsed.text, &parsed.html) {
        (Some(text), _) => message::truncate(text, format.max_body_bytes),
        (None, Some(html)) if format.html => message::truncate(html, format.max_body_bytes),
        (None, Some(html)) => {
            message::truncate(&message::html_to_text(html), format.max_body_bytes)
        }
        (None, None) => (String::new(), false),
    };

    if mode == OutputMode::Json || mode == OutputMode::JsonLines {
        let attachments: Vec<Value> = parsed
            .attachments
            .iter()
            .map(|attachment| {
                json!({
                    "name": attachment.name.clone(),
                    "mime": attachment.mime.clone(),
                    "size": attachment.size,
                })
            })
            .collect();
        let object = json!({
            "uid": raw.uid,
            "folder": folder,
            "date": parsed.date.clone().or_else(|| raw.internal_date.clone()),
            "from": parsed.from.clone(),
            "to": parsed.to.clone(),
            "cc": parsed.cc.clone(),
            "subject": parsed.subject.clone(),
            "message_id": parsed.message_id.clone(),
            "size": raw.size,
            "flags": parsed_flags(raw),
            "text": text,
            "truncated": truncated,
            "attachments": attachments,
        });
        print_json(&object, mode);
        return Ok(());
    }

    if format.raw {
        if let Some(body) = &raw.body {
            use std::io::Write;
            let mut stdout = std::io::stdout();
            stdout
                .write_all(body)
                .map_err(|e| AppError::usage(format!("cannot write stdout: {e}")))?;
            if !body.ends_with(b"\n") {
                println!();
            }
        }
        return Ok(());
    }

    let mut out = String::new();
    out.push_str(&format!("uid:        {}\n", raw.uid));
    out.push_str(&format!("folder:     {folder}\n"));
    if let Some(subject) = &parsed.subject {
        out.push_str(&format!("subject:    {subject}\n"));
    }
    if let Some(from) = &parsed.from {
        out.push_str(&format!("from:       {from}\n"));
    }
    if !parsed.to.is_empty() {
        out.push_str(&format!("to:         {}\n", parsed.to.join(", ")));
    }
    if !parsed.cc.is_empty() {
        out.push_str(&format!("cc:         {}\n", parsed.cc.join(", ")));
    }
    if let Some(date) = parsed.date.clone().or_else(|| raw.internal_date.clone()) {
        out.push_str(&format!("date:       {date}\n"));
    }
    if let Some(size) = raw.size {
        out.push_str(&format!("size:       {size}\n"));
    }
    if let Some(message_id) = &parsed.message_id {
        out.push_str(&format!("message-id: {message_id}\n"));
    }
    out.push_str(&format!("flags:      {}\n", parsed_flags(raw).join(",")));
    if !parsed.attachments.is_empty() {
        let names: Vec<String> = parsed
            .attachments
            .iter()
            .map(|attachment| match attachment.size {
                Some(size) => format!("{} ({size} bytes)", attachment.name),
                None => attachment.name.clone(),
            })
            .collect();
        out.push_str(&format!("attachments: {}\n", names.join(", ")));
    }

    if !format.headers_only {
        out.push('\n');
        out.push_str(&text);
        out.push('\n');
        if truncated {
            out.push_str(&format!(
                "\n[truncated: {} bytes total, use --max-body-bytes 0]\n",
                match (&parsed.text, &parsed.html) {
                    (Some(text), _) => text.len(),
                    (None, Some(html)) => html.len(),
                    _ => 0,
                }
            ));
        }
    }

    print!("{out}");
    Ok(())
}

fn parsed_flags(raw: &RawMessage) -> Vec<String> {
    raw.flags
        .iter()
        .map(|flag| trim_flag(flag))
        .filter(|flag| !flag.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(uid: u32, flags: &[&str]) -> ListRow {
        ListRow {
            uid,
            date: Some("2026-11-29T09:12:03+01:00".into()),
            from: Some("Mario <mario@example.com>".into()),
            subject: Some("Hello".into()),
            size: Some(1234),
            flags: flags.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn plain_row_has_five_tab_separated_columns() {
        let rows = [row(42, &["seen"])];
        // Build the same string the renderer would print.
        let columns: Vec<String> = LIST_PLAIN_FIELDS
            .iter()
            .map(|field| {
                if *field == "flags" {
                    ListRow::flag_summary(&rows[0].flags)
                } else {
                    rows[0].plain_field(field)
                }
            })
            .collect();
        assert_eq!(
            columns.join("\t"),
            "42\t2026-11-29T09:12:03+01:00\tMario <mario@example.com>\tHello\t1234\t"
        );
    }

    #[test]
    fn unread_flag_summary() {
        assert_eq!(ListRow::flag_summary(&[]), "unread");
        assert_eq!(ListRow::flag_summary(&["seen".into()]), "");
        assert_eq!(
            ListRow::flag_summary(&["flagged".into(), "answered".into()]),
            "unread,flagged,answered"
        );
    }

    #[test]
    fn flag_names_are_normalised() {
        assert_eq!(trim_flag("\\Seen"), "seen");
        assert_eq!(trim_flag("$Forwarded"), "$forwarded");
    }

    #[test]
    fn folders_default_columns_depend_on_counts() {
        let with_counts = selected_fields(&None, &FOLDER_FIELDS[..3]);
        assert_eq!(with_counts, vec!["name", "messages", "unseen"]);
        let without_counts = selected_fields(&None, &FOLDER_FIELDS[..1]);
        assert_eq!(without_counts, vec!["name"]);
    }

    #[test]
    fn unknown_field_is_rejected() {
        let err = validate_fields(&["bogus".to_string()], &LIST_FIELDS).unwrap_err();
        assert_eq!(err.kind(), crate::error::Kind::Usage);
    }

    #[test]
    fn field_selection_defaults_to_all() {
        assert_eq!(selected_fields(&None, &["a", "b"]), vec!["a", "b"]);
        assert_eq!(
            selected_fields(&Some(vec!["b".into()]), &["a", "b"]),
            vec!["b"]
        );
    }
}
