# imapx

Minimal, fast IMAP CLI to **read and tidy a mailbox** - built for humans and for
AI agents. IMAP only: no SMTP, no sending, no local cache.

`smtpx` (in this same repo) is its companion for **sending** mail - see the
["smtpx"](#smtpx-sending) section.

```
imapx folders                 # mailboxes (optionally with counts)
imapx list --unread -n 5      # newest messages, compact, one per line
imapx show 4711               # one message in detail
imapx mark 4711 --read        # set/clear \Seen or \Flagged
imapx rm 4711                 # move to trash
imapx move 4711 Archive       # move elsewhere
imapx config check            # verify config, TLS, login, trash detection
```

## Install

```sh
scripts/build.sh --install    # builds and copies to ~/.local/bin/imapx
cargo install --path .        # alternative: cargo-managed install
```

Requires Rust 1.98+. On macOS TLS uses the system Security.framework; on Linux
`libssl-dev` is needed (native-tls).

## Configuration

`~/.config/imapx/config.toml` (override with `--config` or `$IMAPX_CONFIG`).
Create it with `imapx config example > ~/.config/imapx/config.toml` and
`chmod 600`.

```toml
default_account = "main"

[accounts.main]
host         = "imap.example.com"
port         = 993
username     = "me@example.com"
security     = "tls"          # "tls" (993) | "starttls" (143) | "plain"
trash        = "Trash"        # optional, autodetected otherwise
timeout_secs = 20

[accounts.main.auth]
env = "IMAPX_PASSWORD_MAIN"

# optional: SMTP settings for `smtpx send`
# [accounts.main.smtp]
# host     = "smtp.example.com"
# port     = 587
# security = "starttls"      # "tls" (465) | "starttls" (587) | "plain"
# username = "me@example.com"  # optional, defaults to the account username
```

Multiple accounts are supported: `imapx --account work list`.

### Password sources

Resolved in this order, first hit wins:

1. `accounts.<name>.auth.env` (if set and non-empty)
2. `$IMAPX_PASSWORD_<ACCOUNT>` (upper case, non-alphanumerics become `_`)
3. `$IMAPX_PASSWORD`
4. `auth.command` - shell command, stdout is trimmed (e.g. `security find-generic-password -w -s imap-main`)
5. `auth.file` - file content, trimmed (`~/` is expanded)
6. `auth.password` - plaintext, discouraged

`auth.keyring` is accepted but not implemented yet; point `auth.command` at
`security find-generic-password` instead. Passwords never appear in output,
`--json` payloads or error messages.

## Commands

| Command | Notes |
|---|---|
| `folders [--counts] [--pattern '*']` | `LIST`; `--counts` adds an extra `STATUS` per selectable mailbox |
| `list [MAILBOX] [-n N] [--unread] [--since WHEN] [--from P] [--subject P]` | newest first, `-n 0` = all, `--since` takes `7d`, `24h`, `today`, `2026-11-01` |
| `show <UID\|MAILBOX/UID> [--html] [--raw] [--headers-only] [--max-body-bytes N]` | text/plain preferred, HTML converted to text, 32 KiB cap by default |
| `mark <UID...\|all> (--read\|--unread\|--flag\|--unflag) [-f MAILBOX]` | |
| `rm <UID...\|all> [--permanent] [-f MAILBOX]` | default: move to trash, `--permanent` needs `--yes` |
| `move <UID...\|all> MAILBOX [-f MAILBOX]` | uses `UID MOVE` when available, else COPY + STORE + EXPUNGE |
| `config check\|path\|example` | |

Global flags: `--config PATH`, `--account NAME`, `--dry-run`, `--yes`, `--debug`.

## Safety and correctness

- `list` and `show` never change flags: `EXAMINE` (read-only) plus
  `BODY.PEEK[...]` only. Reading a message does **not** mark it as read.
- Destructive actions are opt-in: `rm` moves to trash, `rm --permanent`
  requires `--yes`, `--dry-run` prints the planned IMAP commands instead of
  running them.
- Trash detection: `trash` in the config, else the `\Trash` special-use
  attribute, else names like `Trash`, `Papierkorb`, `Deleted Items`,
  `INBOX.Trash`. If nothing matches, imapx stops and asks for the config key.
- Messages are always addressed by **UID**, never by sequence number.
- The config file is checked for permissive permissions (`chmod 600` warning).

## Agent-friendly output

Default output is plain text, one message per line, tab separated:
`uid  date(RFC3339)  from  subject  size  flags`, where `flags` are the
semantic ones (`unread`, `flagged`, `answered`, `draft`).

```sh
imapx list -n 3
# 4821  2026-11-29T09:12:03+01:00  Mario Rossi <mario@example.com>  AW: SAM update  18422  unread
```

* `--json` / `--jsonl` - stable field names, ISO-8601 dates, `null` for missing values,
  plus an explicit `unread` boolean next to the raw `flags` array
* `--quiet` - only UIDs, one per line (perfect for piping)
* `--fields uid,from,subject` - trim columns/keys to save tokens
  (list fields: `uid`, `date`, `from`, `subject`, `size`, `flags`, `unread`)

Recipes:

```sh
# mark everything unseen as read
imapx list --unread --quiet | xargs -n 50 imapx mark --read

# read the newest unread message and move it away afterwards
uid=$(imapx list --unread --quiet | head -1)
imapx show "$uid"
imapx move "$uid" Archive

# what would a cleanup do?
imapx rm all --dry-run
```

Exit codes (documented so agents can branch on them):

| Code | Meaning |
|---|---|
| 0 | success (also: empty result) |
| 1 | usage/config error |
| 2 | UID or mailbox not found |
| 3 | login failed |
| 4 | network/TLS error |
| 5 | server said NO/BAD |
| 6 | refused (destructive action without `--yes`) |

## Notes and limits

* UIDs are per mailbox. After `imapx move`, the message has a **new** UID in the
  target mailbox - address it with `MAILBOX/<new-uid>`.
* UID lists are sent as compact ranges (`1990:4179`), so `--dry-run` stays short
  even for `all`.
* `imapx show` fetches the whole message (`BODY.PEEK[]`) and only prints up to
  `--max-body-bytes`; large mails cost one full download.
* HTML-only mails are converted to text by mail-parser; `--html` gives you the
  raw HTML part.
* One connection per invocation, no daemon, no cache.

## smtpx (sending)

`smtpx` sends a text/plain message from the command line, reading the same
config file as `imapx`. Add an `[accounts.<name>.smtp]` section to the account:

```toml
[accounts.main.smtp]
host     = "smtp.example.com"
port     = 587              # default 587
security = "starttls"       # "tls" (465) | "starttls" (587) | "plain"
username = "me@example.com" # optional, defaults to the account username
# credentials default to the account credentials; override with
# [accounts.main.smtp.auth]  (same fields as [accounts.main.auth])
```

```sh
echo "Hi Oliver" | smtpx send --to o@example.com --subject "Update"
smtpx send --to a@example.com --cc b@example.com --subject "Hi" --body "text"
smtpx send --to a@example.com --subject "Hi" --body "text" --dry-run  # offline preview
```

- Body comes from `--body` or stdin (stdin is the agent-friendly default).
- `--to` (required), `--cc` and `--bcc` are repeatable and comma-separated.
- `--from` defaults to the account/smtp username; `Name <email>` is accepted.
- `--dry-run` prints the envelope without connecting; on success stdout stays
  empty (a confirmation goes to stderr).
- Exit codes match `imapx` (1 usage, 3 auth, 4 network, 5 server rejected).
- No attachments and no HTML body in this version.

## Development

```sh
scripts/build.sh           # fmt check, clippy, tests, release build (prints size)
scripts/build.sh --install # same, then copy to ~/.local/bin/imapx
scripts/build.sh --skip-checks

scripts/e2e-greenmail.sh   # end-to-end test against a throwaway Greenmail IMAP server (docker)
```

Layout: `cli.rs` (arguments), `config.rs`/`credentials.rs` (settings and
secrets), `connection.rs` (TLS/login plus the `MailClient` trait),
`ops.rs` (command logic), `message.rs` (MIME via mail-parser), `output.rs`
(rendering), `error.rs` (exit-code mapping).

## Not included (by design)

Attachments, HTML bodies, OAuth2, mailbox creation, full-text search beyond
IMAP `SEARCH`, offline cache/daemon mode.

## Server quirks this CLI already handles

* **UTF-7 mailbox names** - servers send `Gel&APY-schte Elemente`, imapx shows
  and accepts `Gelöschte Elemente` (RFC 3501 modified UTF-7, encoded/decoded in
  `src/utf7.rs`). Use the decoded name everywhere, including `trash` in the config.
* **Empty `UID SEARCH` results** - some servers (grommunio) answer with a bare
  `* SEARCH ` line that imap 2.4 mis-parses. imapx treats it as "no matches" and
  never sends anything else on that connection apart from `LOGOUT`.
* **`STATUS` attributes** - `Session::status` drops them in imap 2.4, so
  `--counts` parses the raw response itself.
* **Client panics** - as a last resort a panic inside the IMAP client is turned
  into exit code 5 with a short message instead of a stack trace (`--debug`
  keeps the original panic output).
