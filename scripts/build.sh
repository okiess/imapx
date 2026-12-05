#!/usr/bin/env bash
# Build imapx: format check, clippy, tests, release binary (and optional install).
#
# Usage:
#   scripts/build.sh              # checks + release build, prints binary path/size
#   scripts/build.sh --install    # same, then copy to ~/.local/bin/imapx
#   scripts/build.sh --skip-checks
#
# Environment: BINDIR (default ~/.local/bin) for --install.
set -euo pipefail

cd "$(dirname "$0")/.."

INSTALL=0
SKIP_CHECKS=0
for arg in "$@"; do
  case "$arg" in
    --install) INSTALL=1 ;;
    --skip-checks) SKIP_CHECKS=1 ;;
    -h | --help)
      sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 1
      ;;
  esac
done

step() { printf '\n== %s\n' "$*"; }

if [ "$SKIP_CHECKS" -eq 0 ]; then
  step "cargo fmt --check"
  cargo fmt --check

  step "cargo clippy"
  cargo clippy --all-targets -- -D warnings

  step "cargo test"
  cargo test
fi

step "cargo build --release"
cargo build --release

BINARY="target/release/imapx"
SMTPX_BINARY="target/release/smtpx"
SIZE=$(ls -lh "$BINARY" | awk '{print $5}')
step "built $BINARY ($SIZE)"
"$BINARY" --version
"$SMTPX_BINARY" --version

if [ "$INSTALL" -eq 1 ]; then
  # ~/.local/bin is the usual place for user-installed binaries (uv, pipx, ...).
  BINDIR=${BINDIR:-$HOME/.local/bin}
  step "install to $BINDIR/imapx and $BINDIR/smtpx"
  mkdir -p "$BINDIR"
  install -m 755 "$BINARY" "$BINDIR/imapx"
  install -m 755 "$SMTPX_BINARY" "$BINDIR/smtpx"
  echo "installed: $BINDIR/imapx"
  echo "installed: $BINDIR/smtpx"
  case ":$PATH:" in
    *":$BINDIR:"*) ;;
    *) echo "note: $BINDIR is not in PATH" >&2 ;;
  esac
fi
