//! Message parsing and normalisation (mail-parser façade).
//!
//! Kept deliberately thin: if the MIME crate is ever swapped, this is the only
//! file that has to change.

use mail_parser::{Address, MessageParser};

/// Header-only summary used by `imapx list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub from: Option<String>,
    pub subject: Option<String>,
    pub date: Option<String>,
}

/// Attachment metadata (no content in v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub mime: Option<String>,
    pub size: Option<usize>,
}

/// Fully parsed message used by `imapx show`.
#[derive(Debug, Clone, Default)]
pub struct ParsedMessage {
    pub subject: Option<String>,
    pub from: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub date: Option<String>,
    pub message_id: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<Attachment>,
}

/// Parse a header block (`imapx list`).
pub fn parse_summary(header: &[u8]) -> Summary {
    let Some(message) = MessageParser::new().parse_headers(header) else {
        return Summary::default();
    };
    Summary {
        from: message.from().map(|list| format_addresses(&list)),
        subject: message.subject().map(str::to_string),
        date: message.date().map(|d| d.to_rfc3339()),
    }
}

/// Parse a complete RFC 5322 message (`imapx show`).
pub fn parse_message(raw: &[u8]) -> ParsedMessage {
    let Some(message) = MessageParser::new().parse(raw) else {
        return ParsedMessage::default();
    };

    let attachments = message
        .attachments()
        .map(|part| Attachment {
            name: part
                .attachment_name()
                .map(str::to_string)
                .unwrap_or_else(|| "attachment".to_string()),
            mime: part.content_type().map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.ctype(), sub),
                None => ct.ctype().to_string(),
            }),
            size: Some(part.decoded_len()),
        })
        .collect();

    ParsedMessage {
        subject: message.subject().map(str::to_string),
        from: message.from().map(|list| format_addresses(&list)),
        to: message
            .to()
            .map(|list| addresses(&list))
            .unwrap_or_default(),
        cc: message
            .cc()
            .map(|list| addresses(&list))
            .unwrap_or_default(),
        date: message.date().map(|d| d.to_rfc3339()),
        message_id: message.message_id().map(str::to_string),
        text: message.text_bodies().next().map(|body| body.into_owned()),
        html: message.html_bodies().next().map(|body| body.into_owned()),
        attachments,
    }
}

fn addresses(list: &mail_parser::AddressList<'_>) -> Vec<String> {
    list.iter()
        .filter_map(|address| match address {
            Address::Mailbox(mailbox) => Some(format_mailbox(mailbox.name(), mailbox.address())),
            _ => None,
        })
        .collect()
}

fn format_addresses(list: &mail_parser::AddressList<'_>) -> String {
    addresses(list).join(", ")
}

fn format_mailbox(name: Option<&str>, address: Option<&str>) -> String {
    match (name, address) {
        (Some(name), Some(address)) if !name.is_empty() => format!("{name} <{address}>"),
        (_, Some(address)) => address.to_string(),
        (Some(name), None) => name.to_string(),
        (None, None) => String::new(),
    }
}

/// Very small HTML to text conversion for messages without a `text/plain` part.
///
/// Not a renderer: it drops tags, decodes the common entities and keeps
/// paragraph structure. Good enough for reading mail in a terminal.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut chars = html.chars().peekable();
    let mut skip_until: Option<&'static str> = None;

    while let Some(c) = chars.next() {
        if let Some(tag) = skip_until {
            if c == '<' {
                let mut probe = String::from("<");
                while let Some(next) = chars.peek() {
                    probe.push(*next);
                    if *next == '>' {
                        chars.next();
                        break;
                    }
                    chars.next();
                }
                if probe.to_ascii_lowercase().starts_with(tag) {
                    skip_until = None;
                }
            }
            continue;
        }

        match c {
            '<' => {
                let mut tag = String::from("<");
                for next in chars.by_ref() {
                    tag.push(next);
                    if next == '>' {
                        break;
                    }
                }
                let lowered = tag.to_ascii_lowercase();
                if lowered.starts_with("<script") {
                    skip_until = Some("</script");
                } else if lowered.starts_with("<style") {
                    skip_until = Some("</style");
                } else if lowered.starts_with("<br")
                    || lowered.starts_with("<p")
                    || lowered.starts_with("</p")
                    || lowered.starts_with("<div")
                    || lowered.starts_with("</div")
                    || lowered.starts_with("<tr")
                    || lowered.starts_with("<li")
                    || lowered.starts_with("</h")
                {
                    push_newline(&mut out);
                }
            }
            '&' => {
                let mut entity = String::new();
                while let Some(next) = chars.peek() {
                    if *next == ';' || entity.len() > 8 {
                        break;
                    }
                    entity.push(*next);
                    chars.next();
                }
                if chars.peek() == Some(&';') {
                    chars.next();
                }
                push_entity(&mut out, &entity);
            }
            _ => out.push(c),
        }
    }

    let mut cleaned = String::with_capacity(out.len());
    let mut previous_blank = false;
    for line in out.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            if !previous_blank && !cleaned.is_empty() {
                cleaned.push('\n');
            }
            previous_blank = true;
        } else {
            cleaned.push_str(trimmed);
            cleaned.push('\n');
            previous_blank = false;
        }
    }
    cleaned.trim().to_string()
}

fn push_newline(out: &mut String) {
    if !out.ends_with('\n') {
        out.push('\n');
    }
}

fn push_entity(out: &mut String, entity: &str) {
    let decoded = match entity.to_ascii_lowercase().as_str() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" | "#39" => Some('\''),
        "nbsp" | "#160" => Some(' '),
        _ => None,
    };
    match decoded {
        Some(c) => out.push(c),
        None => {
            out.push('&');
            out.push_str(entity);
            out.push(';');
        }
    }
}

/// Truncate `text` to at most `max_bytes` on a char boundary.
///
/// Returns the (possibly) truncated text and whether truncation happened.
pub fn truncate(text: &str, max_bytes: usize) -> (String, bool) {
    if max_bytes == 0 || text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers_only() {
        let raw = b"From: Mario Rossi <mario@example.com>\r\n\
                    Subject: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?=\r\n\
                    Date: Sat, 29 Nov 2026 09:12:03 +0100\r\n\r\n";
        let summary = parse_summary(raw);
        assert_eq!(
            summary.from.as_deref(),
            Some("Mario Rossi <mario@example.com>")
        );
        assert_eq!(summary.subject.as_deref(), Some("Grüße"));
        assert_eq!(summary.date.as_deref(), Some("2026-11-29T09:12:03+01:00"));
    }

    #[test]
    fn parses_plain_message_body() {
        let raw = b"From: a@example.com\r\nTo: b@example.com\r\nSubject: Hi\r\n\
                    MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
                    Hello world\r\n";
        let parsed = parse_message(raw);
        assert_eq!(parsed.subject.as_deref(), Some("Hi"));
        assert_eq!(parsed.to, vec!["b@example.com".to_string()]);
        assert!(parsed.text.unwrap().contains("Hello world"));
    }

    #[test]
    fn prefers_plain_part_of_alternative() {
        let raw = b"Subject: alt\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=\"X\"\r\n\r\n\
--X\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPLAIN VERSION\r\n\
--X\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>HTML VERSION</p>\r\n--X--\r\n";
        let parsed = parse_message(raw);
        assert_eq!(parsed.text.as_deref(), Some("PLAIN VERSION"));
        assert_eq!(parsed.html.as_deref(), Some("<p>HTML VERSION</p>"));
        assert!(parsed.attachments.is_empty());
    }

    #[test]
    fn html_only_message_still_has_a_text_body() {
        let raw = b"Subject: Rich\r\nMIME-Version: 1.0\r\n\
                    Content-Type: text/html; charset=utf-8\r\n\r\n<p>Hi <b>there</b></p>";
        let parsed = parse_message(raw);
        // mail-parser derives a readable text body from the HTML part.
        assert!(parsed.text.unwrap().contains("there"));
        assert!(parsed.html.unwrap().contains("<b>there</b>"));
    }

    #[test]
    fn lists_attachment_metadata() {
        let raw = b"Subject: file\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"Y\"\r\n\r\n\
--Y\r\nContent-Type: text/plain\r\n\r\nbody\r\n\
--Y\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--Y--\r\n";
        let parsed = parse_message(raw);
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].name, "report.pdf");
        assert_eq!(
            parsed.attachments[0].mime.as_deref(),
            Some("application/pdf")
        );
    }

    #[test]
    fn html_to_text_keeps_structure() {
        let html = "<html><head><style>p{color:red}</style></head><body>\
                    <p>Hello&nbsp;world</p><p>Second&nbsp;line</p>\
                    <script>alert(1)</script></body></html>";
        let text = html_to_text(html);
        assert_eq!(text, "Hello world\nSecond line");
    }

    #[test]
    fn html_to_text_decodes_entities() {
        assert_eq!(
            html_to_text("a &lt; b &amp;&amp; c &gt; d"),
            "a < b && c > d"
        );
        assert_eq!(html_to_text("unknown &foo; stays"), "unknown &foo; stays");
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let (text, truncated) = truncate("Grüße", 4);
        assert!(truncated);
        assert_eq!(text, "Grü");
        let (text, truncated) = truncate("Grüße", 3);
        assert!(truncated);
        assert_eq!(text, "Gr");
        let (text, truncated) = truncate("ok", 10);
        assert!(!truncated);
        assert_eq!(text, "ok");
        let (text, truncated) = truncate("anything", 0);
        assert!(!truncated);
        assert_eq!(text, "anything");
    }
}
