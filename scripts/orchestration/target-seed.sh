#!/bin/sh
# Shares compiled third-party crates between the per-worktree Cargo target folders when
# sccache is not installed. A new target folder starts as an APFS copy-on-write clone of the
# seed (no extra disk until a file changes), so Cargo compiles only the workspace's own crates
# again; their paths differ per worktree, which is also why one shared target folder is not
# used (two worktrees would replace each other's test binaries).
#   target-seed.sh <target dir>           clone the seed into <target dir> if it does not exist
#   target-seed.sh --refresh-from <dir>   fill an EMPTY seed with a snapshot of <dir> (a green
#                                         gate's folder); nothing when a seed exists
#   Reset: remove target/wt-SEED; the next green gate whose folder was built in place (not
#   cloned) fills it again. Do it after a dependency update. A build that fails with E0463 in
#   a cloned folder: remove that target folder and the seed.
# Never fails a caller: without a seed, off macOS or on an error it does nothing.
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
SEED="$ROOT/target/wt-SEED"
[ "$(uname -s)" = "Darwin" ] || exit 0

clone() { # clone <from> <to>: every compiled package but the workspace's own (`cp -c` clones).
  [ -d "$1/debug/build" ] || return 1
  mkdir -p "$2/debug/build" || return 1
  for pkg in "$1"/debug/build/*; do
    [ -d "$pkg" ] || continue
    [ -d "$ROOT/crates/$(basename "$pkg")" ] && continue
    cp -cRp "$pkg" "$2/debug/build/" 2>/dev/null || return 1
  done
  for f in .rustc_info.json CACHEDIR.TAG; do
    [ -f "$1/$f" ] && cp -p "$1/$f" "$2/" 2>/dev/null
  done
  return 0
}

if [ "${1:-}" = "--refresh-from" ]; then
  # Fills an EMPTY seed with a snapshot of <dir>; with a seed in place it does nothing. A seed
  # is one folder's snapshot, never a mix of folders: two folders can each hold their own build
  # of a crate that a third crate was compiled against, and a mixed seed then has units that
  # Cargo calls fresh and rustc refuses (E0463 "can't find crate", seen 2026-12-20). A folder
  # that was itself cloned from a seed is not taken either. One writer at a time.
  from="${2:?missing folder}"
  [ -d "$from/debug/build" ] || exit 0
  [ "$from" = "$SEED" ] && exit 0
  [ -e "$SEED" ] && exit 0
  [ -f "$from/.seeded-clone" ] && exit 0
  if [ -z "${SEED_LOCK_HELD:-}" ] && command -v lockf >/dev/null 2>&1; then
    mkdir -p "$ROOT/.worktrees/_orchestration/locks"
    SEED_LOCK_HELD=1 lockf -k -s -t 0 "$ROOT/.worktrees/_orchestration/locks/target-seed.lock" /bin/sh "$0" "$@"
    exit 0
  fi
  tmp="$SEED.new.$$"
  rm -rf "$tmp"
  if clone "$from" "$tmp" && [ ! -e "$SEED" ]; then
    echo "snapshot of $(basename "$from"), $(date '+%Y-%m-%d %H:%M')" > "$tmp/SEED-ORIGIN"
    mv "$tmp" "$SEED" && echo "== target seed: snapshot of $(basename "$from")"
  else
    rm -rf "$tmp"
  fi
  exit 0
fi

dst="${1:?usage: target-seed.sh <target dir> | --refresh-from <dir>}"
[ -e "$dst" ] && exit 0
[ -d "$SEED/debug/build" ] || exit 0
tmp="$dst.seeding.$$"
rm -rf "$tmp"
if clone "$SEED" "$tmp" && [ ! -e "$dst" ]; then
  : > "$tmp/.seeded-clone"
  mv "$tmp" "$dst" && echo "== target folder seeded: $(basename "$dst")"
else
  rm -rf "$tmp"
fi
exit 0
