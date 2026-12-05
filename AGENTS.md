# AGENTS.md — imapx

Guidance for AI agents working in this repository. Read it before changing
code.

## What this project is

This repo contains two small, agent-friendly CLIs that share one config file:

- **imapx** — read and tidy a mailbox over IMAP (no sending).
- **smtpx** — send a text/plain message over SMTP (no attachments, no HTML).

imapx is IMAP only; smtpx is SMTP only. No local cache or daemon; one
connection per invocation; imapx always addresses messages by UID.

- Language: **Rust** (edition 2024), `rust-version = "1.98"`.
- Human language for code, comments, variables and commit messages: **English**.
- Scope is deliberately small — resist feature creep (see "Not included" in
  the README).

### Layout

The package is a lib + two binaries. `src/lib.rs` exposes the shared modules
(`config`, `credentials`, `error`); `src/main.rs` is the `imapx` binary and
`src/bin/smtpx.rs` is the `smtpx` binary. `smtpx` reuses the config, credential
resolution and exit-code mapping from the lib.


## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                     # unit + CLI tests, no server needed
scripts/build.sh               # fmt + clippy + tests + release build (prints size)
scripts/build.sh --install     # same, then copy to ~/.local/bin/imapx and smtpx
scripts/build.sh --skip-checks # skip fmt/clippy/tests
scripts/e2e-greenmail.sh       # end-to-end against throwaway GreenMail (needs docker)
```

CI runs `fmt`, `clippy`, `build`, and `test` on ubuntu and macos
(`.github/workflows/ci.yml`). On Linux, `native-tls` needs `libssl-dev`.

## Behaviour guarantees (do not break)

These are the point of the tool and are asserted by tests and the PR template:

- `list` and `show` never change flags: read-only `EXAMINE` plus
  `BODY.PEEK[...]` only. Reading a message must **not** mark it read.
- Every mutation has a `--dry-run`; destructive actions are opt-in
  (`rm --permanent` requires `--yes`).
- Exit codes are stable and documented in the README — match on the code, do
  not change them (see below).
- UTF-7 mailbox names work as UTF-8 on the command line (use the decoded name
  everywhere, including `trash` in config).
- Messages are always addressed by **UID**, never by sequence number.
- Passwords never appear in output, `--json` payloads, or error messages.
- `smtpx send` has an offline `--dry-run` and keeps stdout empty on success.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | success (also empty result) |
| 1 | usage/config error |
| 2 | UID or mailbox not found |
| 3 | login failed |
| 4 | network/TLS error |
| 5 | server said NO/BAD |
| 6 | refused (destructive action without `--yes`) |

`src/error.rs` has a test asserting these numbers; keep it in sync with the
README if anything ever has to change.

## Server quirks already handled (be careful around these)

These are intentional workarounds; do not "clean them up" without understanding
them (see `src/connection.rs`):

- Empty `UID SEARCH` results (`* SEARCH ` with trailing space, grommunio) are
  parsed raw and treated as "no matches". After that error the connection is
  unusable — callers treat an empty result as end of work for that mailbox.
- `STATUS` attributes are parsed from the raw response because
  `Session::status` drops them in imap 2.4.
- A panic inside the IMAP client is converted (via `catch_unwind` + a no-op
  panic hook) into exit code 5 instead of a stack trace; `--debug` restores the
  original panic output.

## Conventions

- **Code style:** Clean Code and SOLID principles as the standard.
- **Commit messages:** Conventional Commits (`fix:`, `feat:`, `chore:`,
  `docs:`, `refactor:`), lowercase, imperative. See `git log` for examples.
- **No secrets:** never commit credentials or real account details; test
  fixtures use placeholders like `me@example.com`.
- Add or update tests for changed behaviour. `cargo test` covers unit and CLI
  behaviour without a server; use `scripts/e2e-greenmail.sh` for protocol-level
  changes.

## Security notes

imapx and smtpx handle mailbox credentials. Any change to credential handling,
TLS, SMTP transport, or anything that could leak message data or secrets is
security-relevant — see `SECURITY.md` (report privately to
<kiessler@inceedo.com>, do not open a public issue). Out of scope: attachments,
OAuth2, mailbox creation, full-text search beyond IMAP `SEARCH`, offline/daemon
mode.
