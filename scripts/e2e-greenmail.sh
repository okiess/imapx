#!/usr/bin/env bash
# End-to-end test against a throwaway GreenMail IMAP server.
#
# Requirements: docker, python3, cargo. Nothing outside /tmp is touched.
set -uo pipefail

CONTAINER=imapx-e2e
IMAP_PORT=3143
SMTP_PORT=3025
BIN=${BIN:-./target/debug/imapx}
SMTPX_BIN=${SMTPX_BIN:-./target/debug/smtpx}
WORKDIR=$(mktemp -d)
CONFIG="$WORKDIR/config.toml"
FAILURES=0

log() { printf '\n== %s\n' "$*" >&2; }
pass() { printf 'PASS  %s\n' "$*" >&2; }
fail() {
  printf 'FAIL  %s\n' "$*" >&2
  FAILURES=$((FAILURES + 1))
}

cleanup() {
  docker rm -f "$CONTAINER" >/dev/null 2>&1
  rm -rf "$WORKDIR"
}
trap cleanup EXIT

expect_exit() {
  local expected=$1 name=$2
  shift 2
  local output
  output=$("$@" 2>&1)
  local code=$?
  if [ "$code" -eq "$expected" ]; then
    pass "$name (exit $code)"
  else
    fail "$name: expected exit $expected, got $code: $output"
  fi
  printf '%s' "$output"

}

expect_contains() {
  local haystack=$1 needle=$2 name=$3
  if printf '%s' "$haystack" | grep -qF -- "$needle"; then
    pass "$name"
  else
    fail "$name: \"$needle\" not found in: $haystack"
  fi
}

[ -x "$BIN" ] || {
  echo "missing binary: $BIN (cargo build first)"
  exit 1
}
[ -x "$SMTPX_BIN" ] || {
  echo "missing binary: $SMTPX_BIN (cargo build first)"
  exit 1
}

log "starting greenmail"
docker rm -f "$CONTAINER" >/dev/null 2>&1
docker run -d --rm --name "$CONTAINER" \
  -p "$IMAP_PORT:3143" -p "$SMTP_PORT:3025" -p 3993:3993 \
  -e GREENMAIL_OPTS='-Dgreenmail.setup.test.all -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.users=test:pass@example.com' \
  greenmail/standalone:latest >/dev/null || {
  echo "docker run failed"
  exit 1
}

for _ in $(seq 1 30); do
  if python3 -c "import socket,sys; s=socket.socket(); sys.exit(0 if s.connect_ex(('127.0.0.1',$IMAP_PORT))==0 else 1)"; then
    break
  fi
  sleep 1
done

log "seeding mailboxes and messages"
python3 - "$IMAP_PORT" "$SMTP_PORT" <<'PY' || exit 1
import sys, time
import imaplib, smtplib
from email.message import EmailMessage

imap_port, smtp_port = int(sys.argv[1]), int(sys.argv[2])
for attempt in range(30):
    try:
        imap = imaplib.IMAP4("127.0.0.1", imap_port)
        imap.login("test", "pass")
        break
    except Exception:
        time.sleep(1)
else:
    raise SystemExit("imap login failed")

for box in ("Trash", "Archive"):
    imap.create(box)
imap.logout()

def send(subject, body, sender="Mario Rossi <mario@example.com>"):
    message = EmailMessage()
    message["From"] = sender
    message["To"] = "test@example.com"
    message["Subject"] = subject
    message.set_content(body)
    with smtplib.SMTP("127.0.0.1", smtp_port) as client:
        client.send_message(message)

send("Grüße aus Köln", "Hallo Oliver,\n\ndies ist Mail 1.\n")
send("Second mail", "Body two\n")
send("Third mail", "Body three\n")
PY

cat >"$CONFIG" <<EOF
default_account = "e2e"

[accounts.e2e]
host = "127.0.0.1"
port = $IMAP_PORT
username = "test"
security = "plain"
timeout_secs = 10

[accounts.e2e.auth]
password = "pass"

[accounts.e2e.smtp]
host = "127.0.0.1"
port = $SMTP_PORT
security = "plain"
EOF
chmod 600 "$CONFIG"

IMAPX=("$BIN" --config "$CONFIG")
SMTPX=("$SMTPX_BIN" --config "$CONFIG")

log "config check"
out=$(expect_exit 0 "config check" "${IMAPX[@]}" config check)
expect_contains "$out" "trash:      Trash" "trash detected"

log "folders"
out=$(expect_exit 0 "folders --counts" "${IMAPX[@]}" folders --counts)
expect_contains "$out" "INBOX	3	3" "INBOX counts"

log "list"
out=$(expect_exit 0 "list" "${IMAPX[@]}" list)
expect_contains "$out" "Grüße aus Köln" "umlaut subject decoded"
first_uid=$(printf '%s\n' "$out" | head -1 | cut -f1)
[ "$first_uid" = "3" ] && pass "list is newest first" || fail "list order: got $first_uid, want 3"

log "reading must not change flags"
before=$("${IMAPX[@]}" list --unread --quiet)
expect_exit 0 "show $first_uid" "${IMAPX[@]}" show "$first_uid" >/dev/null
after=$("${IMAPX[@]}" list --unread --quiet)
[ "$before" = "$after" ] && pass "show keeps messages unread" || fail "show changed flags: $before -> $after"

log "json and fields"
out=$("${IMAPX[@]}" list -n 1 --json)
printf '%s' "$out" | python3 -c "import json,sys; d=json.load(sys.stdin); assert d[0]['unread'] is True" \
  && pass "json has unread flag" || fail "json invalid or unread missing: $out"
out=$("${IMAPX[@]}" list -n 1 --fields uid --quiet)
case "$out" in 3) pass "quiet prints uids" ;; *) fail "quiet output: $out" ;; esac

log "mark"
expect_exit 0 "mark 1 --read" "${IMAPX[@]}" mark 1 --read >/dev/null
out=$("${IMAPX[@]}" list --unread --quiet)
printf '%s' "$out" | grep -qx "1" && fail "uid 1 still unread" || pass "uid 1 is read now"

log "rm to trash"
expect_exit 0 "rm 2" "${IMAPX[@]}" rm 2 >/dev/null
out=$("${IMAPX[@]}" list Trash --quiet)
printf '%s' "$out" | grep -qx "1" && pass "message landed in Trash" || fail "Trash content: $out"

log "permanent delete needs --yes"
expect_exit 6 "rm 3 --permanent without --yes" "${IMAPX[@]}" rm 3 --permanent >/dev/null
out=$("${IMAPX[@]}" list --quiet)
printf '%s' "$out" | grep -qx "3" && pass "message still there" || fail "message disappeared: $out"

log "dry run changes nothing"
expect_exit 0 "rm 3 --dry-run" "${IMAPX[@]}" rm 3 --dry-run >/dev/null
out=$("${IMAPX[@]}" list --quiet)
printf '%s' "$out" | grep -qx "3" && pass "dry run kept the message" || fail "dry run removed the message"

log "move to another mailbox"
expect_exit 0 "move 3 Archive" "${IMAPX[@]}" move 3 Archive >/dev/null
out=$("${IMAPX[@]}" list Archive --quiet)
archive_uid=$(printf '%s\n' "$out" | head -1)
[ -n "$archive_uid" ] && pass "message is in Archive" || fail "Archive empty: $out"
expect_exit 0 "show Archive/$archive_uid" "${IMAPX[@]}" show "Archive/$archive_uid" --headers-only >/dev/null

log "permanent delete with --yes"
expect_exit 0 "rm 1 --permanent --yes" "${IMAPX[@]}" rm 1 --permanent --yes >/dev/null
out=$("${IMAPX[@]}" list --quiet)
printf '%s' "$out" | grep -qx "1" && fail "uid 1 still in INBOX" || pass "uid 1 deleted permanently"

log "not found"
expect_exit 2 "show 999" "${IMAPX[@]}" show 999 >/dev/null

log "smtpx send and read back"
expect_exit 0 "smtpx send" "${SMTPX[@]}" send --to test@example.com --from test@example.com --subject "smtpx roundtrip" --body "sent via smtpx"
sleep 1
out=$("${IMAPX[@]}" list --subject "smtpx roundtrip")
expect_contains "$out" "smtpx roundtrip" "smtpx message delivered to INBOX"

log "auth failure"
sed -i.bak 's/password = "pass"/password = "wrong"/' "$CONFIG"
expect_exit 3 "wrong password" "${IMAPX[@]}" list >/dev/null
mv "$CONFIG.bak" "$CONFIG"

printf '\n'
if [ "$FAILURES" -eq 0 ]; then
  echo "e2e: all checks passed"
  exit 0
fi
echo "e2e: $FAILURES check(s) failed"
exit 1
