//! IMAP transport: connection setup plus a small owned-data client trait.
//!
//! Everything the CLI needs is expressed on [`MailClient`] with owned return
//! values, so the concrete IMAP session type (TLS, STARTTLS or plain) stays an
//! implementation detail and tests can plug in a mock.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use imap::types::{Flag, NameAttribute};

use crate::config::{Account, Security};
use crate::error::{AppError, from_imap};

/// Server capabilities we care about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub imap_move: bool,
    pub uidplus: bool,
}

/// One mailbox from `LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxEntry {
    pub name: String,
    pub attributes: Vec<String>,
    pub delimiter: Option<String>,
    pub selectable: bool,
}

/// Result of `STATUS <mailbox> (MESSAGES UNSEEN)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MailboxStatus {
    pub messages: u32,
    pub unseen: u32,
}

/// Flag change requested by `imapx mark`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagOp {
    Read,
    Unread,
    Flag,
    Unflag,
}

impl FlagOp {
    /// IMAP `STORE` argument, e.g. `+FLAGS.SILENT (\Seen)`.
    pub fn store_arg(self) -> &'static str {
        match self {
            FlagOp::Read => "+FLAGS.SILENT (\\Seen)",
            FlagOp::Unread => "-FLAGS.SILENT (\\Seen)",
            FlagOp::Flag => "+FLAGS.SILENT (\\Flagged)",
            FlagOp::Unflag => "-FLAGS.SILENT (\\Flagged)",
        }
    }
}

/// A message as fetched from the server (nothing parsed yet).
#[derive(Debug, Clone, Default)]
pub struct RawMessage {
    pub uid: u32,
    pub flags: Vec<String>,
    /// IMAP `INTERNALDATE` as RFC 3339.
    pub internal_date: Option<String>,
    pub size: Option<u32>,
    /// Raw header block, present when fetched with `fetch_headers`.
    pub header: Option<Vec<u8>>,
    /// Raw full message, present when fetched with `fetch_message`.
    pub body: Option<Vec<u8>>,
}

/// Header fields requested for list output.
const HEADER_FIELDS: &str =
    "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (DATE FROM TO SUBJECT)])";
/// Full message without touching the `\Seen` flag.
const FULL_MESSAGE: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])";

/// Minimal IMAP surface needed by imapx.
pub trait MailClient {
    fn capabilities(&mut self) -> Result<Capabilities, AppError>;
    fn list_mailboxes(&mut self, pattern: &str) -> Result<Vec<MailboxEntry>, AppError>;
    fn status(&mut self, mailbox: &str) -> Result<MailboxStatus, AppError>;
    /// Open a mailbox read-only (`EXAMINE`).
    fn examine(&mut self, mailbox: &str) -> Result<(), AppError>;
    /// Open a mailbox read-write (`SELECT`).
    fn select(&mut self, mailbox: &str) -> Result<(), AppError>;
    fn search(&mut self, criteria: &str) -> Result<Vec<u32>, AppError>;
    fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<RawMessage>, AppError>;
    fn fetch_message(&mut self, uid: u32) -> Result<Option<RawMessage>, AppError>;
    fn store_flags(&mut self, uids: &[u32], op: FlagOp) -> Result<(), AppError>;
    fn copy(&mut self, uids: &[u32], target: &str) -> Result<(), AppError>;
    fn move_to(&mut self, uids: &[u32], target: &str) -> Result<(), AppError>;
    fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), AppError>;
    /// `UID EXPUNGE` when `uidplus` is set, otherwise `EXPUNGE`.
    fn expunge(&mut self, uids: &[u32], uidplus: bool) -> Result<(), AppError>;
    fn logout(&mut self) -> Result<(), AppError>;
}

impl<T: Read + Write> MailClient for imap::Session<T> {
    fn capabilities(&mut self) -> Result<Capabilities, AppError> {
        let caps = self
            .capabilities()
            .map_err(|e| from_imap("CAPABILITY", e))?;
        Ok(Capabilities {
            imap_move: caps.has_str("MOVE"),
            uidplus: caps.has_str("UIDPLUS"),
        })
    }

    fn list_mailboxes(&mut self, pattern: &str) -> Result<Vec<MailboxEntry>, AppError> {
        let names = self
            .list(None, Some(pattern))
            .map_err(|e| from_imap("LIST", e))?;
        Ok(names
            .iter()
            .map(|name| MailboxEntry {
                name: name.name().to_string(),
                attributes: name.attributes().iter().map(attribute_name).collect(),
                delimiter: name.delimiter().map(str::to_string),
                selectable: !name
                    .attributes()
                    .iter()
                    .any(|a| matches!(a, NameAttribute::NoSelect)),
            })
            .collect())
    }

    fn status(&mut self, mailbox: &str) -> Result<MailboxStatus, AppError> {
        // `Session::status` drops the STATUS attributes into the unsolicited
        // channel in imap 2.4, so the raw response is parsed here instead.
        let response = self
            .run_command_and_read_response(format!(
                "STATUS {} (MESSAGES UNSEEN)",
                quote_mailbox(mailbox)
            ))
            .map_err(|e| from_imap("STATUS", e))?;
        parse_status(&response)
            .ok_or_else(|| AppError::server(format!("STATUS {mailbox}: unexpected response")))
    }

    fn examine(&mut self, mailbox: &str) -> Result<(), AppError> {
        self.examine(mailbox)
            .map(|_| ())
            .map_err(|e| from_imap("EXAMINE", e))
    }

    fn select(&mut self, mailbox: &str) -> Result<(), AppError> {
        self.select(mailbox)
            .map(|_| ())
            .map_err(|e| from_imap("SELECT", e))
    }

    fn search(&mut self, criteria: &str) -> Result<Vec<u32>, AppError> {
        let mut uids: Vec<u32> = self
            .uid_search(criteria)
            .map_err(|e| from_imap("UID SEARCH", e))?
            .into_iter()
            .collect();
        uids.sort_unstable();
        Ok(uids)
    }

    fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<RawMessage>, AppError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = uid_set(uids);
        let fetches = self
            .uid_fetch(&set, HEADER_FIELDS)
            .map_err(|e| from_imap("UID FETCH", e))?;
        Ok(fetches
            .iter()
            .map(|fetch| RawMessage {
                uid: fetch.uid.unwrap_or_default(),
                flags: fetch.flags().iter().map(flag_name).collect(),
                internal_date: fetch.internal_date().map(|d| d.to_rfc3339()),
                size: fetch.size,
                header: fetch.header().map(<[u8]>::to_vec),
                body: None,
            })
            .collect())
    }

    fn fetch_message(&mut self, uid: u32) -> Result<Option<RawMessage>, AppError> {
        let fetches = self
            .uid_fetch(uid.to_string(), FULL_MESSAGE)
            .map_err(|e| from_imap("UID FETCH", e))?;
        Ok(fetches.iter().next().map(|fetch| RawMessage {
            uid: fetch.uid.unwrap_or(uid),
            flags: fetch.flags().iter().map(flag_name).collect(),
            internal_date: fetch.internal_date().map(|d| d.to_rfc3339()),
            size: fetch.size,
            header: None,
            body: fetch.body().map(<[u8]>::to_vec),
        }))
    }

    fn store_flags(&mut self, uids: &[u32], op: FlagOp) -> Result<(), AppError> {
        if uids.is_empty() {
            return Ok(());
        }
        self.uid_store(uid_set(uids), op.store_arg())
            .map(|_| ())
            .map_err(|e| from_imap("UID STORE", e))
    }

    fn copy(&mut self, uids: &[u32], target: &str) -> Result<(), AppError> {
        self.uid_copy(uid_set(uids), target)
            .map_err(|e| from_imap("UID COPY", e))
    }

    fn move_to(&mut self, uids: &[u32], target: &str) -> Result<(), AppError> {
        self.uid_mv(uid_set(uids), target)
            .map_err(|e| from_imap("UID MOVE", e))
    }

    fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), AppError> {
        if uids.is_empty() {
            return Ok(());
        }
        self.uid_store(uid_set(uids), "+FLAGS.SILENT (\\Deleted)")
            .map(|_| ())
            .map_err(|e| from_imap("UID STORE \\Deleted", e))
    }

    fn expunge(&mut self, uids: &[u32], uidplus: bool) -> Result<(), AppError> {
        if uidplus {
            self.uid_expunge(uid_set(uids))
                .map(|_| ())
                .map_err(|e| from_imap("UID EXPUNGE", e))
        } else {
            self.expunge()
                .map(|_| ())
                .map_err(|e| from_imap("EXPUNGE", e))
        }
    }

    fn logout(&mut self) -> Result<(), AppError> {
        self.logout().map_err(|e| from_imap("LOGOUT", e))
    }
}

/// An open, authenticated session.
pub struct Connection {
    client: Box<dyn MailClient>,
    pub capabilities: Capabilities,
}

impl Connection {
    /// Connect, log in and read the server capabilities.
    pub fn open(
        account_name: &str,
        account: &Account,
        password: &str,
    ) -> Result<Connection, AppError> {
        let timeout = Duration::from_secs(account.timeout_secs.max(1));
        let client: Box<dyn MailClient> = match account.security {
            Security::Tls => {
                let tcp = tcp_connect(account, timeout)?;
                let tls = tls_connector()?;
                let stream = tls.connect(&account.host, tcp).map_err(|e| {
                    AppError::network(format!("tls handshake with {}: {e}", account.host))
                })?;
                let mut raw = imap::Client::new(stream);
                raw.read_greeting().map_err(|e| from_imap("greeting", e))?;
                Box::new(login(raw, account, password)?)
            }
            Security::Starttls => {
                let tcp = tcp_connect(account, timeout)?;
                let tls = tls_connector()?;
                let mut raw = imap::Client::new(tcp);
                raw.read_greeting().map_err(|e| from_imap("greeting", e))?;
                let raw = raw
                    .secure(&account.host, &tls)
                    .map_err(|e| from_imap("STARTTLS", e))?;
                Box::new(login(raw, account, password)?)
            }
            Security::Plain => {
                let tcp = tcp_connect(account, timeout)?;
                let mut raw = imap::Client::new(tcp);
                raw.read_greeting().map_err(|e| from_imap("greeting", e))?;
                Box::new(login(raw, account, password)?)
            }
        };

        let _ = account_name;
        let mut connection = Connection {
            client,
            capabilities: Capabilities::default(),
        };
        connection.capabilities = connection.client.capabilities()?;
        Ok(connection)
    }

    pub fn client(&mut self) -> &mut dyn MailClient {
        self.client.as_mut()
    }

    /// Best-effort logout; errors are ignored because the work is already done.
    pub fn close(&mut self) {
        let _ = self.client.logout();
    }
}

fn login<T: Read + Write>(
    client: imap::Client<T>,
    account: &Account,
    password: &str,
) -> Result<imap::Session<T>, AppError> {
    client
        .login(&account.username, password)
        .map_err(|(e, _)| from_imap("LOGIN", e))
}

fn tcp_connect(account: &Account, timeout: Duration) -> Result<TcpStream, AppError> {
    let target = format!("{}:{}", account.host, account.port);
    let addr = target
        .to_socket_addrs()
        .map_err(|e| AppError::network(format!("resolve {target}: {e}")))?
        .next()
        .ok_or_else(|| AppError::network(format!("resolve {target}: no address")))?;
    let tcp = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| AppError::network(format!("connect {target}: {e}")))?;
    tcp.set_read_timeout(Some(timeout))
        .map_err(|e| AppError::network(format!("socket options: {e}")))?;
    tcp.set_write_timeout(Some(timeout))
        .map_err(|e| AppError::network(format!("socket options: {e}")))?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

fn tls_connector() -> Result<native_tls::TlsConnector, AppError> {
    native_tls::TlsConnector::builder()
        .build()
        .map_err(|e| AppError::network(format!("tls setup: {e}")))
}

/// Comma separated UID set.
pub fn uid_set(uids: &[u32]) -> String {
    uids.iter()
        .map(|uid| uid.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Quote a mailbox name for the wire (`"a b"`, `"a\\b"`).
pub fn quote_mailbox(mailbox: &str) -> String {
    format!("\"{}\"", mailbox.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Parse `* STATUS "INBOX" (MESSAGES 3 UNSEEN 1)`.
fn parse_status(response: &[u8]) -> Option<MailboxStatus> {
    let text = String::from_utf8_lossy(response);
    let open = text.find('(')?;
    let close = text[open..].find(')')? + open;
    let mut status = MailboxStatus::default();
    let tokens: Vec<&str> = text[open + 1..close].split_whitespace().collect();
    for pair in tokens.chunks(2) {
        let [name, value] = pair else { continue };
        let value: u32 = value.parse().ok()?;
        match name.to_ascii_uppercase().as_str() {
            "MESSAGES" => status.messages = value,
            "UNSEEN" => status.unseen = value,
            _ => {}
        }
    }
    Some(status)
}

fn flag_name(flag: &Flag<'_>) -> String {
    match flag {
        Flag::Seen => "\\Seen".into(),
        Flag::Answered => "\\Answered".into(),
        Flag::Flagged => "\\Flagged".into(),
        Flag::Deleted => "\\Deleted".into(),
        Flag::Draft => "\\Draft".into(),
        Flag::Recent => "\\Recent".into(),
        Flag::MayCreate => "\\*".into(),
        Flag::Custom(name) => name.to_string(),
    }
}

fn attribute_name(attribute: &NameAttribute<'_>) -> String {
    match attribute {
        NameAttribute::NoInferiors => "\\Noinferiors".into(),
        NameAttribute::NoSelect => "\\Noselect".into(),
        NameAttribute::Marked => "\\Marked".into(),
        NameAttribute::Unmarked => "\\Unmarked".into(),
        NameAttribute::Custom(name) => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_set_is_comma_separated() {
        assert_eq!(uid_set(&[1, 2, 3]), "1,2,3");
        assert_eq!(uid_set(&[]), "");
    }

    #[test]
    fn parses_status_response() {
        let parsed =
            parse_status(b"* STATUS \"INBOX\" (MESSAGES 12 UNSEEN 3)\r\n").expect("status");
        assert_eq!(parsed.messages, 12);
        assert_eq!(parsed.unseen, 3);
    }

    #[test]
    fn parses_status_without_unseen() {
        let parsed = parse_status(b"* STATUS Trash (MESSAGES 0 UNSEEN 0)\r\n").expect("status");
        assert_eq!(parsed.messages, 0);
    }

    #[test]
    fn quotes_mailbox_names() {
        assert_eq!(quote_mailbox("INBOX"), "\"INBOX\"");
        assert_eq!(quote_mailbox("A B"), "\"A B\"");
    }

    #[test]
    fn flag_store_arguments() {
        assert_eq!(FlagOp::Read.store_arg(), "+FLAGS.SILENT (\\Seen)");
        assert_eq!(FlagOp::Unread.store_arg(), "-FLAGS.SILENT (\\Seen)");
        assert_eq!(FlagOp::Flag.store_arg(), "+FLAGS.SILENT (\\Flagged)");
        assert_eq!(FlagOp::Unflag.store_arg(), "-FLAGS.SILENT (\\Flagged)");
    }
}
