#!/bin/sh
# Shares compiled third-party crates between the per-worktree Cargo target folders when
# sccache is not installed. A new target folder starts as an APFS copy-on-write clone of the
# seed (no extra disk until a file changes), so Cargo compiles only the workspace's own crates
# again; their paths differ per worktree, which is also why one shared target folder is not
# used (two worktrees would replace each other's test binaries).
#   target-seed.sh <target dir>           clone the seed into <target dir> if it does not exist
#   target-seed.sh --refresh-from <dir>   add to the seed what <dir> (a green gate's folder) has
#   Reset: remove target/wt-SEED; the next green gate fills it again (do it after a big
#   dependency update, when the seed holds versions nobody uses).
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
  # Adds what <dir> has and the seed lacks (a `-p <crate>` build and a workspace build compile
  # some crates with other features, so the seed keeps every variant). One writer at a time.
  from="${2:?missing folder}"
  [ -d "$from/debug/build" ] || exit 0
  [ "$from" = "$SEED" ] && exit 0
  if [ -z "${SEED_LOCK_HELD:-}" ] && command -v lockf >/dev/null 2>&1; then
    mkdir -p "$ROOT/.worktrees/_orchestration/locks"
    SEED_LOCK_HELD=1 lockf -k -s -t 0 "$ROOT/.worktrees/_orchestration/locks/target-seed.lock" /bin/sh "$0" "$@"
    exit 0
  fi
  mkdir -p "$SEED/debug/build" || exit 0
  added=0
  for pkg in "$from"/debug/build/*; do
    [ -d "$pkg" ] || continue
    name="$(basename "$pkg")"
    [ -d "$ROOT/crates/$name" ] && continue
    for unit in "$pkg"/*; do
      [ -d "$unit" ] || continue
      hash="$(basename "$unit")"
      [ -e "$SEED/debug/build/$name/$hash" ] && continue
      mkdir -p "$SEED/debug/build/$name"
      tmp="$SEED/debug/build/$name/.new.$$.$hash"
      if cp -cRp "$unit" "$tmp" 2>/dev/null && mv "$tmp" "$SEED/debug/build/$name/$hash"; then
        added=$((added + 1))
      else
        rm -rf "$tmp"
      fi
    done
  done
  for f in .rustc_info.json CACHEDIR.TAG; do
    [ -f "$from/$f" ] && cp -p "$from/$f" "$SEED/" 2>/dev/null
  done
  [ "$added" -gt 0 ] && echo "== target seed: $added compiled units added from $(basename "$from")"
  exit 0
fi

dst="${1:?usage: target-seed.sh <target dir> | --refresh-from <dir>}"
[ -e "$dst" ] && exit 0
[ -d "$SEED/debug/build" ] || exit 0
tmp="$dst.seeding.$$"
rm -rf "$tmp"
if clone "$SEED" "$tmp" && [ ! -e "$dst" ]; then
  mv "$tmp" "$dst" && echo "== target folder seeded: $(basename "$dst")"
else
  rm -rf "$tmp"
fi
exit 0
