#!/bin/sh
# Verification gate for a checkout or worktree. Exit 0 only when everything passes.
# usage: gate.sh <dir> [--rust]
#   always: tsc --build, oxlint --type-aware, vitest, DESIGN.md token grep, credential grep,
#           generated definitions bundle check
#   --rust: also Specta sync check, cargo clippy -D warnings, cargo test (shared target dir)
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
dir="$1"; rust="${2:-}"
cd "$dir" || exit 2
BIN="$ROOT/node_modules/.bin"
tmp="$ROOT/.worktrees/_orchestration/logs/gate-$$"; mkdir -p "$(dirname "$tmp")"
fail=0
"$BIN/tsc" --build --checkers 4 > "$tmp.tsc" 2>&1 && echo "== tsc ok" || { fail=1; echo "== tsc FAILED"; tail -40 "$tmp.tsc"; }
"$BIN/oxlint" --type-aware > "$tmp.ox" 2>&1 && { [ -s "$tmp.ox" ] && { echo "== oxlint output (must be empty):"; tail -20 "$tmp.ox"; grep -q "warning\|error" "$tmp.ox" && fail=1; } || echo "== oxlint ok"; } || { fail=1; echo "== oxlint FAILED"; tail -40 "$tmp.ox"; }
"$BIN/vitest" run > "$tmp.vt" 2>&1 && echo "== vitest ok: $(grep -E 'Tests ' "$tmp.vt" | tr -s ' ')" || { fail=1; echo "== vitest FAILED"; grep -vE "ECONNREFUSED|TCPConnectWrap|errno|  code:|syscall|address:|  port:|^\}$" "$tmp.vt" | tail -80; }
n=$(grep -rnE "(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all" packages/ui/src packages/nodes/src packages/inspectors/src packages/canvas/src --exclude="*.test.ts" --exclude="*.test.tsx" --exclude="styles.css" | wc -l | tr -d ' ')
[ "$n" = "0" ] && echo "== design token grep ok" || { fail=1; echo "== design token grep: $n matches (must be 0)"; }
c=$(grep -rniE "keychain|keyring|secret[-_ ]?service|libsecret|api[_-]?key|access[_-]?token|client[_-]?secret" crates/*/src packages/*/src --include="*.rs" --include="*.ts" --include="*.tsx" 2>/dev/null | grep -viE "\.test\.|/tests/|never store|no api key|zero[- ]credential|secret[-_ ]scan|forbidden|SECRET_PATTERN|looks like a secret|redact" | wc -l | tr -d ' ')
echo "== credential grep: $c candidate lines (review any new ones; hard constraint 2)"
node scripts/sync-definitions.mjs --check > "$tmp.sync" 2>&1 && echo "== definitions bundle ok" || { fail=1; echo "== definitions bundle STALE (run: node scripts/sync-definitions.mjs)"; tail -10 "$tmp.sync"; }
if [ "$rust" = "--rust" ]; then
  # One target folder per worktree, built fresh: parallel sub-agents sharing one replace each
  # other's artifacts mid-test. Remove target/wt-<name> when the worktree is removed.
  export PATH="$HOME/.cargo/bin:$PATH"; export CARGO_TARGET_DIR="$ROOT/target/wt-$(basename "$PWD")"
  node scripts/verify-types.mjs > "$tmp.types" 2>&1 && echo "== specta types ok" || { fail=1; echo "== specta types FAILED"; tail -20 "$tmp.types"; }
  cargo clippy --workspace --all-targets -- -D warnings > "$tmp.clippy" 2>&1 && echo "== clippy ok" || { fail=1; echo "== clippy FAILED"; tail -40 "$tmp.clippy"; }
  cargo test --workspace > "$tmp.ct" 2>&1 && echo "== cargo test ok" || { fail=1; echo "== cargo test FAILED"; grep -E "FAILED|failed|panicked|error" "$tmp.ct" | tail -40; }
fi
rm -f "$tmp".*
exit $fail
