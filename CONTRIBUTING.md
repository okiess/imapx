# Contributing to imapx

Thanks for your interest in contributing. imapx is a small, focused IMAP CLI:
read and tidy a mailbox, with machine-friendly output and safe defaults. `smtpx`
(in the same repo) sends mail with the same philosophy. Keep that scope in mind
when proposing changes.

## Getting started

```sh
git clone https://github.com/okiess/imapx.git
cd imapx
cargo build
cargo test            # unit + CLI tests, no server needed
./scripts/e2e-greenmail.sh   # optional end-to-end test (needs Docker)
```

Requires Rust 1.98+ (see `rust-version` in `Cargo.toml`). On Linux `native-tls`
needs `libssl-dev`; on macOS it uses the system Security.framework.

## Development workflow

1. Open an issue first for anything beyond a trivial fix, so we can agree on
   scope before you invest time.
2. Branch from `main`, keep commits focused and atomic.
3. Before submitting, run the same checks CI runs:

   ```sh
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

4. Add or update tests for changed behaviour.

## Conventions

- **Language:** code, comments, variables and commit messages in English.
- **Commit messages:** Conventional Commits
  (`fix:`, `feat:`, `chore:`, `docs:`, `refactor:`), lowercase, imperative.
- **Code style:** Clean Code and SOLID principles; keep changes minimal and
  reuse what already exists.
- **No secrets:** never commit credentials or account details. Test fixtures use
  placeholders like `me@example.com`.

## Behaviour guarantees

Please preserve these properties, they are the point of the tool:

- `list` and `show` never change flags (read-only `EXAMINE` + `BODY.PEEK`).
- Every mutation has a `--dry-run`, and destructive actions are opt-in.
- Exit codes are stable and documented in the README; match on the code.
- UTF-7 mailbox names work as UTF-8 on the command line.
- `smtpx send` has an offline `--dry-run` and keeps stdout empty on success.
