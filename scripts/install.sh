#!/bin/sh
# Installs Prometheon for this user on macOS or Linux: no sudo, no network, no Node or pnpm.
#
# A release (an unpacked folder next to this script, or a .tar.gz given with --from-archive)
# holds `flow-daemon` and the built web UI in `ui/`. They go to <prefix>/lib/prometheon, and
# the `prometheon` launcher to <prefix>/bin. Running it again installs the same files over
# the old ones. install.ps1 is the same installer for Windows.
set -eu

PREFIX="${PROMETHEON_PREFIX:-${HOME:?HOME is not set}/.local}"
ARCHIVE=""
UNINSTALL=0
REMOVE_DATA=0
YES=0

die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
step() { printf '==> %s\n' "$*"; }

usage() {
  cat <<'EOF'
Usage: install.sh [--from-archive <prometheon-*.tar.gz>] [--prefix <dir>]
       install.sh --uninstall [--remove-data] [--yes] [--prefix <dir>]

  --from-archive <file>  Install from a release archive on this computer (never downloads).
  --prefix <dir>         Where to install (default: $PROMETHEON_PREFIX or ~/.local).
  --uninstall            Remove the launcher and the app; asks first. Your data is kept.
  --remove-data          With --uninstall: also delete the data folder (prometheon uninstall --remove-data).
  --yes                  Do not ask (needed when no terminal can answer).
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --from-archive) [ $# -ge 2 ] || die "--from-archive needs a file"; ARCHIVE="$2"; shift 2 ;;
    --prefix) [ $# -ge 2 ] || die "--prefix needs a folder"; PREFIX="$2"; shift 2 ;;
    --uninstall) UNINSTALL=1; shift ;;
    --remove-data) REMOVE_DATA=1; shift ;;
    --yes) YES=1; shift ;;
    -h | --help) usage; exit 0 ;;
    *) die "unknown option '$1' (see --help)" ;;
  esac
done

[ "$(id -u)" -ne 0 ] || die "run this as your own user, not as root: Prometheon installs for one user and never needs sudo."
case "$PREFIX" in
  /*) ;;
  *) die "--prefix must be an absolute folder, not '$PREFIX'." ;;
esac
case "$PREFIX" in
  *"'"*) die "--prefix cannot contain a single quote." ;;
esac

APP_DIR="$PREFIX/lib/prometheon"
BIN_DIR="$PREFIX/bin"
SHIM="$BIN_DIR/prometheon"

confirm() {
  [ "$YES" -eq 1 ] && return 0
  [ -t 0 ] || die "nothing was removed: no terminal can confirm, so pass --yes."
  printf 'Type yes to continue: '
  answer=""
  read -r answer || true
  [ "$answer" = "yes" ] || die "cancelled; nothing was removed."
}

uninstall() {
  if [ ! -e "$SHIM" ] && [ ! -e "$APP_DIR" ]; then
    printf 'Prometheon is not installed under %s; nothing to remove.\n' "$PREFIX"
    return 0
  fi
  printf 'This removes:\n  %s\n  %s\n' "$SHIM" "$APP_DIR"
  if [ "$REMOVE_DATA" -eq 1 ]; then
    printf '  and your Prometheon data folder. Workspaces keep their .prometheon folders.\n'
  else
    printf 'Your data is kept (add --remove-data to delete it). Workspaces keep their .prometheon folders.\n'
  fi
  confirm
  if [ "$REMOVE_DATA" -eq 1 ]; then
    [ -x "$APP_DIR/flow-daemon" ] || die "cannot find $APP_DIR/flow-daemon to remove your data; nothing was removed."
    step "Removing your data folder (prometheon uninstall --remove-data)"
    "$APP_DIR/flow-daemon" uninstall --remove-data --yes </dev/null || die "your data folder was not removed; nothing else was removed."
  fi
  step "Removing $SHIM"
  rm -f "$SHIM"
  step "Removing $APP_DIR"
  rm -rf "$APP_DIR"
  printf 'Prometheon is uninstalled.\n'
}

install() {
  if [ -n "$ARCHIVE" ]; then
    [ -f "$ARCHIVE" ] || die "'$ARCHIVE' is not a file on this computer; this installer never downloads anything."
    STAGE=$(mktemp -d "${TMPDIR:-/tmp}/prometheon-install.XXXXXX")
    trap 'rm -rf "$STAGE"' EXIT
    step "Unpacking $ARCHIVE"
    tar -xf "$ARCHIVE" -C "$STAGE"
    SRC="$STAGE"
  else
    SRC=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
  fi
  [ -f "$SRC/flow-daemon" ] || die "no flow-daemon in '$SRC': run this from an unpacked release, or pass --from-archive <prometheon-*.tar.gz>."
  [ -f "$SRC/ui/index.html" ] || die "no ui/index.html in '$SRC': the release is incomplete."

  step "Creating $APP_DIR and $BIN_DIR"
  mkdir -p "$APP_DIR" "$BIN_DIR"
  step "Copying flow-daemon to $APP_DIR"
  cp "$SRC/flow-daemon" "$APP_DIR/flow-daemon.new"
  chmod 755 "$APP_DIR/flow-daemon.new"
  mv -f "$APP_DIR/flow-daemon.new" "$APP_DIR/flow-daemon"
  step "Copying the web UI to $APP_DIR/ui"
  rm -rf "$APP_DIR/ui.new"
  cp -R "$SRC/ui" "$APP_DIR/ui.new"
  rm -rf "$APP_DIR/ui"
  mv "$APP_DIR/ui.new" "$APP_DIR/ui"
  if [ "$(uname -s)" = "Darwin" ]; then
    # An unsigned build from a downloaded archive would be stopped by Gatekeeper at first run.
    step "Clearing the download quarantine on $APP_DIR"
    xattr -dr com.apple.quarantine "$APP_DIR" 2>/dev/null || true
  fi
  step "Writing the prometheon launcher to $SHIM"
  printf '#!/bin/sh\nexec '\''%s/flow-daemon'\'' "$@"\n' "$APP_DIR" >"$SHIM.new"
  chmod 755 "$SHIM.new"
  mv -f "$SHIM.new" "$SHIM"

  printf 'Prometheon is installed. Start it with: prometheon start\n'
  case ":${PATH:-}:" in
    *":$BIN_DIR:"*) ;;
    *) printf 'Add %s to your PATH (for example in ~/.profile) to run prometheon from any terminal.\n' "$BIN_DIR" ;;
  esac
}

if [ "$UNINSTALL" -eq 1 ]; then
  uninstall
else
  [ "$REMOVE_DATA" -eq 0 ] && [ "$YES" -eq 0 ] || die "--remove-data and --yes go with --uninstall."
  install
fi
