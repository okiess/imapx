## Summary

What does this PR change and why?

## Related issue

Closes #... (or "none")

## Behaviour guarantees

Confirm you preserved the documented properties (read-only `list`/`show`,
`--dry-run` on mutations, stable exit codes, UTF-7 mailbox names):

- [ ] `list` and `show` do not change flags
- [ ] mutations have `--dry-run` and stay opt-in
- [ ] exit codes unchanged (or updated in the README)
- [ ] UTF-7 mailbox names still work

## Test plan

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] manual check (describe below)

## Notes

Anything the reviewer should know.
