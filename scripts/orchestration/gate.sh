#!/bin/sh
# Verification gate for a checkout or worktree. Exit 0 only when everything passes.
#
# usage:
#   gate.sh <dir>                                    # full TS + lint + vitest + design/secret/bundle checks
#   gate.sh <dir> --rust                             # above + Specta parity + workspace clippy + workspace cargo test
#   gate.sh <dir> --fast [--task ID] [--base REF]    # fast sub-agent mode (30-90s):
#                                                    #   - D-040 diff size & file-scope pre-review guard
#                                                    #   - design token, credential, and definitions bundle checks
#                                                    #   - tsc/oxlint + `vitest run --changed` ONLY if TS/defs/contracts changed
#                                                    #   - targeted `cargo clippy -p <crate>` + `cargo test -p <crate>`
#                                                    #     (plus `cargo check --workspace --tests` if library crates changed)
#
# env overrides:
#   GATE_MAX_NONTEST_ADDITIONS=650   Max added non-test lines in --fast mode before failing (D-040 guard)
#   GATE_ALLOW_LARGE=1               Bypass the D-040 non-test line cap
#   GATE_STRICT_SCOPE=1              Fail (instead of warn) when non-test files outside task scope change
set -u
[ -d /tmp ] && [ -w /tmp ] && export TMPDIR="/tmp"
ulimit -n 4096 2>/dev/null || true
export RUST_TEST_THREADS="${RUST_TEST_THREADS:-2}"

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac

if [ "$#" -lt 1 ]; then
  echo "usage: gate.sh <dir> [--rust | --fast] [--task <ID>] [--base <git-ref>]" >&2
  exit 2
fi

# Shared machine (docs/plan/RULES.md): one full gate at a time across every checkout and both
# lines of work, and at most two fast gates (three while no full gate runs). The locks are kernel file locks (lockf), so a gate
# that dies frees its lock; they live under the main checkout whichever copy of this script
# runs. GATE_NO_LOCK=1 skips them.
LOCKS="$ROOT/.worktrees/_orchestration/locks"
case " $* " in *" --fast "*) gate_kind="fast" ;; *) gate_kind="full" ;; esac
if [ -z "${GATE_LOCK_HELD:-}" ] && [ -z "${GATE_NO_LOCK:-}" ] && command -v lockf >/dev/null 2>&1; then
  mkdir -p "$LOCKS"
  if [ "$gate_kind" = "full" ]; then
    if ! lockf -k -s -t 0 "$LOCKS/full-gate.lock" true; then
      echo "== full gate lock: waiting for $(cat "$LOCKS/full-gate.holder" 2>/dev/null || echo 'another full gate')"
    fi
    export GATE_LOCK_HELD="full"
    exec lockf -k "$LOCKS/full-gate.lock" /bin/sh "$0" "$@"
  fi
  waited=0
  while :; do
    # A third fast slot (4 threads) opens only while no full gate (8 threads) runs, so the
    # gates together never pass the 16 cores.
    slots="1 2"
    if lockf -k -s -t 0 "$LOCKS/full-gate.lock" true 2>/dev/null; then slots="1 2 3"; fi
    for slot in $slots; do
      GATE_LOCK_HELD="fast-$slot" lockf -k -s -t 0 "$LOCKS/fast-gate.$slot.lock" /bin/sh "$0" "$@"
      rc=$?
      [ "$rc" -eq 75 ] || exit "$rc"
    done
    [ "$waited" -eq 1 ] || { echo "== fast gate lock: every fast gate slot is taken; waiting for a slot"; waited=1; }
    sleep 10
  done
fi

dir="$1"; shift
mode="ts"
task_id="${GATE_TASK:-}"
base_ref=""

fast_flag=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --rust) [ "$fast_flag" -eq 1 ] || mode="rust"; shift ;;
    --fast) fast_flag=1; mode="fast"; shift ;;
    --task) task_id="${2:?missing value for --task}"; shift 2 ;;
    --base) base_ref="${2:?missing value for --base}"; shift 2 ;;
    *) echo "gate.sh: unknown argument '$1'" >&2; exit 2 ;;
  esac
done
# --fast always wins: a quick gate never runs the whole workspace suite (it holds a quick slot).
# Rust checks run in --fast whenever crates/ changed; --rust alone is the full gate.

[ "${GATE_LOCK_HELD:-}" = "full" ] && echo "pid $$, $dir, since $(date '+%H:%M')" > "$LOCKS/full-gate.holder"

# Each gate caps its own threads, so one full gate (half the cores) and two fast gates (a
# quarter each) together stay at the core count. GATE_JOBS overrides.
ncpu="$(sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 8)"
if [ "$mode" = "fast" ]; then gate_jobs=$((ncpu / 4)); else gate_jobs=$((ncpu / 2)); fi
[ "$gate_jobs" -ge 2 ] || gate_jobs=2
GATE_JOBS="${GATE_JOBS:-$gate_jobs}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$GATE_JOBS}"
export GOMAXPROCS="${GOMAXPROCS:-$GATE_JOBS}"
ts_checkers=4; [ "$GATE_JOBS" -ge 4 ] || ts_checkers="$GATE_JOBS"

cd "$dir" || exit 2
# The daemon looks for its plugins folder upward from the running binary when nothing names it
# (library_db.rs, resolve_plugins_dir), and the target folders live under the main checkout: a
# worktree's tests would read the main checkout's plugins. Name the worktree's own.
if [ -d "$PWD/plugins" ]; then export FLOW_PLUGINS_DIR="$PWD/plugins"; fi
# A gate never looks into the developer's own CLI session folders: a harness class that follows
# its CLI's session record (FTR-LIVE) is pointed at an empty folder for the whole gate.
CODEX_HOME="$(mktemp -d "${TMPDIR:-/tmp}/gate-codex-home.XXXXXX")"; export CODEX_HOME
BIN="$ROOT/node_modules/.bin"
O="$ROOT/scripts/orchestration"
tmp="$ROOT/.worktrees/_orchestration/logs/gate-$$"
mkdir -p "$(dirname "$tmp")"
trap 'rm -f "$tmp".*' EXIT
fail=0

# Infer task_id from branch `task/<ID>` if not explicitly supplied.
cur_branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo "")"
if [ -z "$task_id" ]; then
  case "$cur_branch" in
    task/*) task_id="${cur_branch#task/}" ;;
  esac
fi

# Resolve merge-base for diff-aware checks (--fast and --task scope/size checks).
if [ -z "$base_ref" ] && [ -n "$task_id" ] && [ -f "$O/brief.py" ]; then
  feat_branch="$(python3 "$O/brief.py" "$task_id" --field branch 2>/dev/null || true)"
  if [ -n "$feat_branch" ] && git show-ref --verify --quiet "refs/heads/$feat_branch" 2>/dev/null; then
    base_ref="$feat_branch"
  fi
fi
merge_base=""
if [ -n "$base_ref" ]; then
  merge_base="$(git merge-base HEAD "$base_ref" 2>/dev/null || true)"
fi
if [ -z "$merge_base" ]; then
  merge_base="$(git rev-parse HEAD~1 2>/dev/null || true)"
fi

# Collect changed files when in --fast mode or when checking task scope/size.
changed_files=""
if [ -n "$merge_base" ]; then
  changed_files="$(
    {
      git diff --name-only "$merge_base" 2>/dev/null
      git status --porcelain -uall 2>/dev/null | sed 's/^...//; s/.* -> //'
    } | awk 'NF' | sort -u
  )"
fi

# 1. Pre-review D-040 size budget & file-scope check (prevents 1,600-line over-builds before Opus review).
if [ -n "$task_id" ] && [ -n "$merge_base" ] && [ -f "$O/brief.py" ]; then
  last_msg="$(git log -1 --format=%B 2>/dev/null || true)"
  scope_status="$(
    GATE_TASK_ID="$task_id" \
    GATE_MERGE_BASE="$merge_base" \
    GATE_MAX_LINES="${GATE_MAX_NONTEST_ADDITIONS:-650}" \
    GATE_ALLOW_LARGE="${GATE_ALLOW_LARGE:-0}" \
    GATE_STRICT_SCOPE="${GATE_STRICT_SCOPE:-0}" \
    GATE_MODE="$mode" \
    GATE_LAST_MSG="$last_msg" \
    GATE_BRIEF_PY="$O/brief.py" \
    python3 - <<'PY'
import os, subprocess, sys

task_id = os.environ["GATE_TASK_ID"]
base = os.environ["GATE_MERGE_BASE"]
max_lines = int(os.environ["GATE_MAX_LINES"])
# The size-ok mark counts only when the orchestrator wrote it into the row of the task in the plan:
# a sub-agent cannot approve its own oversized change by putting the mark in a commit message.
# (No apostrophes in this block: bash 3.2 misreads them in a heredoc inside a command substitution.)
def _row_allows_large():
    plan = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(brief_py_path))), "IMPLEMENTATION_PLAN.md")
    try:
        with open(plan, encoding="utf-8") as fh:
            return any(line.startswith(f"| **{task_id}** |") and "[size-ok]" in line for line in fh)
    except OSError:
        return False
brief_py_path = os.environ["GATE_BRIEF_PY"]
allow_large = os.environ["GATE_ALLOW_LARGE"] == "1" or (
    "[size-ok]" in os.environ.get("GATE_LAST_MSG", "") and _row_allows_large()
)
strict_scope = os.environ["GATE_STRICT_SCOPE"] == "1"
mode = os.environ["GATE_MODE"]
brief_py = os.environ["GATE_BRIEF_PY"]

try:
    allowed_raw = subprocess.check_output(
        ["python3", brief_py, task_id, "--field", "files"],
        stderr=subprocess.DEVNULL,
        text=True,
    ).splitlines()
except Exception:
    sys.exit(0)

allowed = [a.strip() for a in allowed_raw if a.strip()]
always_ok = {
    "packages/contracts/src/bindings.ts",
    "packages/domain/src/generatedDefinitions.ts",
    "Cargo.lock",
}

def is_test_or_generated(path):
    if path in always_ok or path.startswith("tests/"):
        return True
    if "/tests/" in f"/{path}" or "/testing/" in f"/{path}":
        return True
    if path.endswith((".test.ts", ".test.tsx", ".spec.ts", ".spec.tsx", ".test.mjs")):
        return True
    return False

def in_scope(path):
    if is_test_or_generated(path):
        return True
    for a in allowed:
        if path == a or path.startswith(a.rstrip("/") + "/"):
            return True
    return False

def rust_test_module_additions(path):
    # Added lines that sit inside the unit-test module at the end of a Rust source file
    # (from the first line that is exactly the cfg(test) attribute to the end of the file).
    try:
        with open(path, encoding="utf-8") as fh:
            lines = fh.read().split("\n")
    except OSError:
        return 0
    start = next((i + 1 for i, l in enumerate(lines) if l.strip() == "#[cfg(test)]" and not l.startswith(" ")), None)
    if start is None:
        return 0
    try:
        hunks = subprocess.check_output(["git", "diff", "-U0", base, "--", path], stderr=subprocess.DEVNULL, text=True)
    except Exception:
        return 0
    count = 0
    for h in hunks.split("\n"):
        if not h.startswith("@@"):
            continue
        plus = h.split("+", 1)[1].split(" ", 1)[0]
        first, _, length = plus.partition(",")
        first, length = int(first), int(length) if length else 1
        count += len([n for n in range(first, first + length) if n >= start])
    return count

numstat = subprocess.check_output(
    ["git", "diff", "--numstat", base],
    stderr=subprocess.DEVNULL,
    text=True,
).splitlines()

nontest_added = 0
test_added = 0
out_of_scope = []

for row in numstat:
    parts = row.split("\t")
    if len(parts) < 3:
        continue
    add_s, _, path = parts[0], parts[1], parts[2]
    # Handle rename notation `a/{old => new}/b`
    if " => " in path:
        path = path.split(" => ")[-1].replace("}", "")
    added = int(add_s) if add_s.isdigit() else 0
    if is_test_or_generated(path) or path.startswith("definitions/"):
        if path not in always_ok and not path.startswith("definitions/"):
            test_added += added
    else:
        in_file_tests = rust_test_module_additions(path) if path.endswith(".rs") else 0
        in_file_tests = min(in_file_tests, added)
        test_added += in_file_tests
        nontest_added += added - in_file_tests
    if allowed and not in_scope(path):
        out_of_scope.append(path)

fail = False
msgs = [f"== scope & size ({task_id}): +{nontest_added} non-test lines, +{test_added} test lines"]
if out_of_scope:
    joined = ", ".join(out_of_scope[:8])
    if strict_scope:
        fail = True
        msgs.append(f"== scope FAILED: out-of-scope files modified: {joined}")
    else:
        msgs.append(f"== scope NOTE: files outside brief scope ({joined}) — revert if accidental, or justify compile necessity in reply")

if mode == "fast" and nontest_added > max_lines and not allow_large:
    fail = True
    msgs.append(
        f"== size budget FAILED: +{nontest_added} non-test lines exceeds cap ({max_lines}; target ~400). "
        "Cut unrequested helpers/options (D-040). Only the orchestrator can allow a larger change."
    )
elif nontest_added > 450:
    msgs.append(f"== size NOTE: +{nontest_added} non-test lines exceeds ~400-line target (D-040); trim anything unrequested")

print(("FAIL\n" if fail else "OK\n") + "\n".join(msgs))
PY
  )"
  if [ -n "$scope_status" ]; then
    first_line="$(printf '%s\n' "$scope_status" | head -n 1)"
    printf '%s\n' "$scope_status" | tail -n +2
    [ "$first_line" = "FAIL" ] && fail=1
  fi
fi

# Decide whether TS / Rust checks need to run.
run_ts=1
run_rust=0
rust_crates=""
contracts_touched=0
broad_vitest=1

if [ "$mode" = "rust" ]; then
  run_ts=1
  run_rust=1
elif [ "$mode" = "fast" ]; then
  if [ -z "$changed_files" ]; then
    # Fallback when no diff base exists: run TS fast checks; add Rust if cargo files dirty.
    run_ts=1
    run_rust=0
  else
    run_ts=0
    broad_vitest=0
    for f in $changed_files; do
      case "$f" in
        packages/contracts/*|definitions/*|scripts/sync-definitions.mjs|tsconfig*)
          run_ts=1
          broad_vitest=1
          ;;
        packages/*|plugins/*|vitest.config.ts)
          run_ts=1
          ;;
        crates/flow-contracts/*)
          run_ts=1
          broad_vitest=1
          run_rust=1
          contracts_touched=1
          ;;
        crates/*)
          run_rust=1
          ;;
        tests/fixtures/*|tests/*/fixtures/*)
          run_rust=1
          ;;
      esac
      case "$f" in
        packages/contracts/src/bindings.ts) contracts_touched=1 ;;
      esac
      case "$f" in
        crates/*/*)
          crate_dir="${f#crates/}"
          crate_name="${crate_dir%%/*}"
          case " $rust_crates " in
            *" $crate_name "*) ;;
            *) rust_crates="$rust_crates $crate_name" ;;
          esac
          ;;
      esac
    done
  fi
fi

# 2. TypeScript build, type-aware oxlint, and Vitest.
#    oxlint runs with --deny-warnings: under an agent it prints one line per finding and no
#    'Found N warnings' line, so the count test below alone let warnings through.
if [ "$run_ts" -eq 1 ]; then
  # Vitest's module cache keeps each module's resolved imports. In a worktree whose package links
  # were made or fixed after a run, it would keep loading @prometheon/* from the main checkout.
  if [ "$PWD" != "$ROOT" ]; then rm -rf "$PWD/node_modules/.vitest-cache" "$PWD/node_modules/.vite"; fi
  "$BIN/tsc" --build --checkers "$ts_checkers" > "$tmp.tsc" 2>&1 && echo "== tsc ok" || { fail=1; echo "== tsc FAILED"; tail -40 "$tmp.tsc"; }
  "$BIN/oxlint" --type-aware --deny-warnings --threads="$GATE_JOBS" > "$tmp.ox" 2>&1 && { grep -qE "Found [1-9][0-9]* (warning|error)" "$tmp.ox" && { fail=1; echo "== oxlint warnings/errors:"; tail -25 "$tmp.ox"; } || echo "== oxlint ok"; } || { fail=1; echo "== oxlint FAILED"; tail -40 "$tmp.ox"; }
  if [ "$mode" = "fast" ] && [ "$broad_vitest" -eq 0 ] && [ -n "$merge_base" ]; then
    "$BIN/vitest" run --maxWorkers="$GATE_JOBS" --changed "$merge_base" --passWithNoTests > "$tmp.vt" 2>&1 \
      && echo "== vitest (--changed) ok: $(grep -E 'Tests |No test files found' "$tmp.vt" | tail -1 | tr -s ' ')" \
      || { fail=1; echo "== vitest (--changed) FAILED"; grep -vE "ECONNREFUSED|TCPConnectWrap|errno|  code:|syscall|address:|  port:|^\}$" "$tmp.vt" | tail -80; }
  else
    "$BIN/vitest" run --maxWorkers="$GATE_JOBS" > "$tmp.vt" 2>&1 \
      && echo "== vitest ok: $(grep -E 'Tests ' "$tmp.vt" | tr -s ' ')" \
      || { fail=1; echo "== vitest FAILED"; grep -vE "ECONNREFUSED|TCPConnectWrap|errno|  code:|syscall|address:|  port:|^\}$" "$tmp.vt" | tail -80; }
  fi
else
  echo "== ts/vitest skipped (--fast: no packages/ or definitions/ changes)"
fi

# 3. Always-run fast static invariant checks (<1s): theme contract lint (replaces DESIGN.md token grep), HC2 credentials, definitions bundle.
if [ -f scripts/theme-lint.mjs ]; then
  node scripts/theme-lint.mjs --strict > "$tmp.themelint" 2>&1 && echo "== $(tail -1 "$tmp.themelint")" || { fail=1; echo "== theme lint FAILED"; tail -40 "$tmp.themelint"; }
else
  n=$(grep -rnE "(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all" packages/ui/src packages/nodes/src packages/inspectors/src packages/canvas/src --exclude="*.test.ts" --exclude="*.test.tsx" --exclude="styles.css" | wc -l | tr -d ' ')
  [ "$n" = "0" ] && echo "== design token grep ok" || { fail=1; echo "== design token grep: $n matches (must be 0)"; }
fi
if [ -f scripts/check-hardening-guards.mjs ]; then
  node scripts/check-hardening-guards.mjs > "$tmp.guards" 2>&1 && echo "== $(tail -1 "$tmp.guards")" || { fail=1; echo "== hardening guards FAILED"; tail -40 "$tmp.guards"; }
fi

c=$(grep -rniE "keychain|keyring|secret[-_ ]?service|libsecret|api[_-]?key|access[_-]?token|client[_-]?secret" crates/*/src packages/*/src --include="*.rs" --include="*.ts" --include="*.tsx" 2>/dev/null | grep -viE "\.test\.|/tests/|never store|no api key|zero[- ]credential|secret[-_ ]scan|forbidden|SECRET_PATTERN|looks like a secret|redact" | wc -l | tr -d ' ')
echo "== credential grep: $c candidate lines (review any new ones; hard constraint 2)"

node scripts/sync-definitions.mjs --check > "$tmp.sync" 2>&1 && echo "== definitions bundle ok" || { fail=1; echo "== definitions bundle STALE (run: node scripts/sync-definitions.mjs)"; tail -10 "$tmp.sync"; }
# The English catalog the daemon checks language packs against (definitions/languages/en.json),
# exported from packages/ui/src/i18n/en.ts. Skipped in a checkout made before it existed.
if [ -f definitions/languages/en.json ]; then
  node scripts/export-english-catalog.mjs --check > "$tmp.en" 2>&1 && echo "== english catalog ok" || { fail=1; echo "== english catalog STALE (run: node scripts/export-english-catalog.mjs)"; tail -5 "$tmp.en"; }
fi
if [ -f scripts/theme-tools/theme-tools.test.mjs ]; then
  node --test scripts/theme-tools/theme-tools.test.mjs > "$tmp.themetools" 2>&1 && echo "== theme tools tests ok" || { fail=1; echo "== theme tools tests FAILED"; tail -15 "$tmp.themetools"; }
fi
if [ -f scripts/codemods/type-scale.test.mjs ]; then
  node --test scripts/codemods/type-scale.test.mjs > "$tmp.typescale" 2>&1 && echo "== type-scale codemod tests ok" || { fail=1; echo "== type-scale codemod tests FAILED"; tail -15 "$tmp.typescale"; }
fi
if [ -f scripts/codemods/icons.test.mjs ]; then
  node --test scripts/codemods/icons.test.mjs > "$tmp.iconscodemod" 2>&1 && echo "== icons codemod tests ok" || { fail=1; echo "== icons codemod tests FAILED"; tail -15 "$tmp.iconscodemod"; }
fi
if [ -f scripts/sync-builtin-theme.mjs ]; then
  node scripts/sync-builtin-theme.mjs --verify-css > "$tmp.basetheme" 2>&1 && echo "== base theme matches styles.css" || { fail=1; echo "== base theme DIFFERS from styles.css (node scripts/sync-builtin-theme.mjs --verify-css)"; tail -15 "$tmp.basetheme"; }
fi
if grep -q -- '--self-test' scripts/sync-definitions.mjs; then
  node scripts/sync-definitions.mjs --self-test > "$tmp.synct" 2>&1 && echo "== definitions self-test ok" || { fail=1; echo "== definitions self-test FAILED"; tail -10 "$tmp.synct"; }
fi


# cargo test with one retry of only the failed targets: a timing test that fails under load and
# passes alone no longer costs a whole gate. Prints the summary line(s); returns 0 when green.
run_cargo_tests() {
  label="$1"; shift
  rm -f "$tmp.still"
  # shellcheck disable=SC2068
  if cargo test $@ --no-fail-fast > "$tmp.ct" 2>&1; then echo "== cargo test ($label) ok"; return 0; fi
  # cargo names each failed target: "to rerun pass `-p x --test y`", or under --no-fail-fast
  # "error: N targets failed:" followed by one "`-p x --test y`" line each.
  reruns="$( { sed -n 's/.*to rerun pass `\(.*\)`.*/\1/p' "$tmp.ct"; sed -n 's/^[[:space:]]*`\(-p [^`]*\)`[[:space:]]*$/\1/p' "$tmp.ct"; } | sort -u)"
  if [ -z "$reruns" ]; then
    echo "== cargo test ($label) FAILED"; grep -vE "^test result: ok|\.\.\. ok$" "$tmp.ct" | grep -E -A4 "FAILED|failed|panicked|error" | tail -80; return 1
  fi
  echo "$reruns" | while IFS= read -r args; do
    [ -n "$args" ] || continue
    # shellcheck disable=SC2086
    if cargo test $args > "$tmp.rt" 2>&1; then echo "== retried once, passed: $args"; else echo "== retried once, still FAILED: $args"; grep -vE "^test result: ok|\.\.\. ok$" "$tmp.rt" | grep -E -A4 "FAILED|failed|panicked" | tail -40; echo x >> "$tmp.still"; fi
  done
  if [ -s "$tmp.still" ]; then rm -f "$tmp.still"; echo "== cargo test ($label) FAILED"; return 1; fi
  echo "== cargo test ($label) ok (after one retry of the failed targets)"; return 0
}

# 4. Rust verification: full workspace (--rust) vs targeted crate fast path (--fast).
if [ "$mode" = "rust" ]; then
  # One target folder per worktree: parallel sub-agents sharing one replace artifacts mid-test.
  export PATH="$HOME/.cargo/bin:$PATH"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/wt-$(basename "$PWD")}"
  "$O/target-seed.sh" "$CARGO_TARGET_DIR" || true
  if command -v sccache >/dev/null 2>&1 && [ -z "${RUSTC_WRAPPER:-}" ]; then
    export RUSTC_WRAPPER="sccache"
  fi
  cargo fmt --all -- --check > "$tmp.fmt" 2>&1 && echo "== rustfmt ok" || { fail=1; echo "== rustfmt FAILED: run cargo fmt --all and commit (the size budget is measured on formatted code)"; grep -E "^Diff in" "$tmp.fmt" | sed -E "s/ at line [0-9]+:?$//; s/:[0-9]+:?$//" | sort -u | head -12; }
  node scripts/verify-types.mjs > "$tmp.types" 2>&1 && echo "== specta types ok" || { fail=1; echo "== specta types FAILED"; tail -20 "$tmp.types"; }
  cargo clippy --workspace --all-targets -- -D warnings > "$tmp.clippy" 2>&1 && echo "== clippy ok" || { fail=1; echo "== clippy FAILED"; tail -40 "$tmp.clippy"; }
  # --no-fail-fast: one failing test file never hides the result of the files after it.
  run_cargo_tests "workspace" --workspace || fail=1
elif [ "$mode" = "fast" ] && [ "$run_rust" -eq 1 ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/wt-$(basename "$PWD")}"
  "$O/target-seed.sh" "$CARGO_TARGET_DIR" || true
  if command -v sccache >/dev/null 2>&1 && [ -z "${RUSTC_WRAPPER:-}" ]; then
    export RUSTC_WRAPPER="sccache"
  fi

  cargo fmt --all -- --check > "$tmp.fmt" 2>&1 && echo "== rustfmt ok" || { fail=1; echo "== rustfmt FAILED: run cargo fmt --all and commit (the size budget is measured on formatted code)"; grep -E "^Diff in" "$tmp.fmt" | sed -E "s/ at line [0-9]+:?$//; s/:[0-9]+:?$//" | sort -u | head -12; }

  if [ "$contracts_touched" -eq 1 ]; then
    node scripts/verify-types.mjs > "$tmp.types" 2>&1 && echo "== specta types ok" || { fail=1; echo "== specta types FAILED"; tail -20 "$tmp.types"; }
  fi

  pkg_args=""
  lib_crate_touched=0
  for cr in $rust_crates; do
    if [ -f "crates/$cr/Cargo.toml" ]; then
      pkg_args="$pkg_args -p $cr"
      case "$cr" in
        flow-contracts|flow-engine|flow-harnesses|flow-git-cas) lib_crate_touched=1 ;;
      esac
    fi
  done
  [ -z "$pkg_args" ] && pkg_args="-p flow-harnesses -p flow-daemon"

  # Fast cross-crate compile check when a shared library crate changed, without running slow unmodified test suites.
  if [ "$lib_crate_touched" -eq 1 ]; then
    cargo check --workspace --tests > "$tmp.chk" 2>&1 \
      && echo "== cargo check (workspace downstream) ok" \
      || { fail=1; echo "== cargo check (workspace downstream) FAILED"; tail -40 "$tmp.chk"; }
  fi

  # Targeted clippy + tests ONLY for touched crates.
  # shellcheck disable=SC2086
  cargo clippy $pkg_args --all-targets -- -D warnings > "$tmp.clippy" 2>&1 \
    && echo "== clippy ($pkg_args ) ok" \
    || { fail=1; echo "== clippy ($pkg_args ) FAILED"; tail -40 "$tmp.clippy"; }
  # Test selection. Library crates run their own suites whole (small). flow-daemon and flow-tauri
  # run their unit tests plus only the integration files the diff touches, the files that name a
  # changed source module, and GATE_TESTS="file1 file2"; their whole suites run in the full gate.
  # A changed migration or Cargo.toml, a fixture no integration file names, or more than 12
  # changed source files, runs it whole.
  for cr in $rust_crates; do
    [ -f "crates/$cr/Cargo.toml" ] || continue
    case "$cr" in
      flow-daemon|flow-tauri)
        whole=0; nsrc=0; sel=""
        for f in $changed_files; do
          case "$f" in
            crates/$cr/Cargo.toml|crates/$cr/migrations/*) whole=1 ;;
            tests/fixtures/*|tests/*/fixtures/*)
              # the integration files that read this fixture (by its file name or its folder)
              fx="$(basename "$f")"; fd="$(basename "$(dirname "$f")")"
              hits="$(grep -l -e "$fx" -e "fixtures/$fd" crates/$cr/tests/*.rs 2>/dev/null | head -8)"
              [ -n "$hits" ] || whole=1
              for t in $hits; do sel="$sel $(basename "$t" .rs)"; done ;;
            crates/$cr/tests/*/*.rs)
              # a helper module shared by integration files (tests/<dir>/…): the files that declare `mod <dir>`
              hd="$(basename "$(dirname "$f")")"
              hits="$(grep -l -E "^[[:space:]]*(pub[[:space:]]+)?mod[[:space:]]+$hd[[:space:]]*;" crates/$cr/tests/*.rs 2>/dev/null)"
              # no user, or most of the files use it: run the crate whole
              if [ -z "$hits" ] || [ "$(echo "$hits" | wc -l)" -gt 40 ]; then whole=1; fi
              for t in $hits; do sel="$sel $(basename "$t" .rs)"; done ;;
            crates/$cr/tests/*.rs) [ -f "$f" ] && sel="$sel $(basename "$f" .rs)" ;;
            crates/$cr/src/*.rs)
              nsrc=$((nsrc + 1)); m="$(basename "$f" .rs)"
              case "$m" in lib|main|mod|routes|db|state|error|errors|util|utils|types) continue ;; esac
              for t in $(grep -l -w "$m" crates/$cr/tests/*.rs 2>/dev/null | head -6); do sel="$sel $(basename "$t" .rs)"; done ;;
          esac
        done
        [ "$nsrc" -gt 12 ] && whole=1
        for t in ${GATE_TESTS:-}; do [ -f "crates/$cr/tests/$t.rs" ] && sel="$sel $t"; done
        if [ "$whole" -eq 1 ]; then
          run_cargo_tests "-p $cr, whole" -p "$cr" || fail=1
        else
          targs="-p $cr --lib"
          for t in $(echo "$sel" | tr ' ' '\n' | sort -u); do [ -n "$t" ] && targs="$targs --test $t"; done
          echo "== cargo test selection for $cr:$(echo "$sel" | tr ' ' '\n' | sort -u | tr '\n' ' ')"
          # shellcheck disable=SC2086
          run_cargo_tests "$targs" $targs || fail=1
        fi ;;
      *) run_cargo_tests "-p $cr" -p "$cr" || fail=1 ;;
    esac
  done
elif [ "$mode" = "fast" ]; then
  echo "== rust skipped (--fast: no crates/ changes)"
fi

# A green Rust gate adds its compiled third-party crates to the shared seed (target-seed.sh).
if [ "$fail" -eq 0 ] && [ "$mode" != "ts" ] && [ -n "${CARGO_TARGET_DIR:-}" ]; then
  "$O/target-seed.sh" --refresh-from "$CARGO_TARGET_DIR" || true
fi

exit "$fail"
