#!/bin/sh
# Hand one task of IMPLEMENTATION_PLAN.md to an Antigravity sub-agent with:
#   - 4-tier model routing (config -> flash, test -> neon:medium, standard -> neon:high, heavy -> carbon:high)
#   - Automatic fix-round detection: resumes prior conversation_id, sends a compact delta brief,
#     and downgrades carbon-high/xhigh to neon:medium (never burns Carbon on review fix rounds)
#   - Strict worktree isolation (omits --add-dir "$ROOT" so agents don't scan the 770 KB root plan)
#
# usage: dispatch.sh <task id> [--note "extra instruction"]... [options]
#   options:
#     --model <tier>        Explicitly override model tier (e.g. flash, neon-medium, neon-high, carbon-high)
#     --fresh               Force a fresh conversation on a fix round (embeds git diff in brief)
#     --full-gate           Instruct sub-agent to run full `gate.sh --rust` instead of `--fast`
#     --allow-root-dir      Pass `--add-dir $ROOT` (off by default to prevent root-plan context bloat)
#     --no-quota-check      Forward `--no-quota-check` to agy-run.sh
#     --timeout <secs>      Forward `--timeout <secs>` to agy-run.sh
set -eu

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac

if [ "$#" -lt 1 ]; then
  echo "usage: dispatch.sh <task id> [--note \"extra instruction\"]... [--model TIER] [--fresh] [--full-gate]" >&2
  exit 2
fi

task="$1"; shift
O="$ROOT/scripts/orchestration"
LOGDIR="$ROOT/.worktrees/_orchestration/logs"
BRIEFDIR="$ROOT/.worktrees/_orchestration/briefs"
mkdir -p "$LOGDIR" "$BRIEFDIR"

model_override=""
force_fresh=0
full_gate=0
allow_root=0
no_quota=0
timeout_override=""
notes_total_bytes=0
note_count=0

# Separate dispatch options from brief.py `--note` arguments using a sentinel loop.
set -- "$@" --__END_DISPATCH_ARGS__
while [ "$1" != "--__END_DISPATCH_ARGS__" ]; do
  arg="$1"; shift
  case "$arg" in
    --note)
      val="${1:?missing value for --note}"; shift
      note_count=$((note_count + 1))
      notes_total_bytes=$((notes_total_bytes + ${#val}))
      set -- "$@" --note "$val"
      ;;
    --model)
      model_override="${1:?missing value for --model}"; shift
      ;;
    --fresh)
      force_fresh=1
      ;;
    --full-gate)
      full_gate=1
      ;;
    --allow-root-dir)
      allow_root=1
      ;;
    --no-quota-check)
      no_quota=1
      ;;
    --timeout)
      timeout_override="${1:?missing value for --timeout}"; shift
      ;;
    *)
      echo "dispatch.sh: unknown option '$arg'" >&2
      exit 2
      ;;
  esac
done
shift # pop --__END_DISPATCH_ARGS__

feature="$(python3 "$O/brief.py" "$task" --field branch)"
plan_model="$(python3 "$O/brief.py" "$task" --field model)"
[ -n "$feature" ] || { echo "no feature branch for $task in the plan" >&2; exit 2; }
[ "$plan_model" != "orchestrator" ] || { echo "$task is an orchestrator task, not dispatched" >&2; exit 2; }

# Line B (docs/plan/PARALLEL-PLAN.md) sets LANE_BASE=lane-b: a new feature branch is cut from it.
epic="${LANE_BASE:-$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)}"
git -C "$ROOT" show-ref --verify --quiet "refs/heads/$feature" || git -C "$ROOT" branch "$feature" "$epic"
wt="$ROOT/.worktrees/$task"
"$O/wt-new.sh" "$task" "task/$task" "$feature" > /dev/null

# Detect whether this is a fix/follow-up round on an already-started task branch.
commits_ahead="$(git -C "$wt" rev-list --count "${feature}..HEAD" 2>/dev/null || echo 0)"
has_prev_conv=0
if [ -s "$LOGDIR/$task.out.json" ]; then
  if python3 -c "import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if d.get('conversation_id') and d.get('status')=='SUCCESS' else 1)" "$LOGDIR/$task.out.json" 2>/dev/null; then
    has_prev_conv=1
  fi
fi

is_fix_round=0
if [ "$commits_ahead" -gt 0 ] && [ "$note_count" -gt 0 ]; then
  is_fix_round=1
elif [ "$has_prev_conv" -eq 1 ] && [ "$note_count" -gt 0 ]; then
  is_fix_round=1
fi

# Guardrail against burning 220k+ sub-agent tokens on tiny <25-line polish trims.
if [ "$is_fix_round" -eq 1 ] && [ "$notes_total_bytes" -gt 0 ] && [ "$notes_total_bytes" -lt 600 ]; then
  if [ "${AGY_REFUSE_MICRO_FIX:-0}" = "1" ]; then
    echo "dispatch.sh: refused micro-fix (<600B note) on $task under AGY_REFUSE_MICRO_FIX=1; apply <25-line edits directly." >&2
    exit 3
  fi
  echo "dispatch.sh: NOTE — small fix brief (${notes_total_bytes}B) on $task. For <25-line mechanical trims, editing directly in $wt costs 0 sub-agent tokens." >&2
fi

# Select model tier: never spend Carbon or xhigh on fix rounds unless explicitly overridden via --model.
if [ -n "$model_override" ]; then
  model="$model_override"
elif [ "$is_fix_round" -eq 1 ]; then
  case "$plan_model" in
    gemini-3-flash*) model="$plan_model" ;;
    *) model="gemini-4-neon:medium" ;;
  esac
else
  model="$plan_model"
fi

gate_flag=""
[ "$full_gate" -eq 1 ] && gate_flag="--full-gate"

# Every brief carries the shared-machine rules (docs/plan/RULES.md): the shared build settings,
# narrow verification only, niced builds. Added after the micro-fix check: it is no fix note.
if [ -f "$O/agy-shared-machine.md" ]; then
  set -- "$@" --note "$(sed -e "s|{ROOT}|$ROOT|g" -e "s|{TASK}|$task|g" "$O/agy-shared-machine.md")"
fi

brief="$BRIEFDIR/$task.md"
fallback_brief=""

if [ "$is_fix_round" -eq 1 ]; then
  if [ "$has_prev_conv" -eq 1 ] && [ "$force_fresh" -eq 0 ]; then
    # Compact resume brief (~1.5-3 KB) + full diff fallback brief in case session expired.
    if [ -n "$gate_flag" ]; then
      python3 "$O/brief.py" "$task" --fix-round --base-ref "$feature" --worktree "$wt" "$gate_flag" "$@" > "$brief"
      fallback_brief="$BRIEFDIR/${task}.fix-fallback.md"
      python3 "$O/brief.py" "$task" --fix-round --include-diff --base-ref "$feature" --worktree "$wt" "$gate_flag" "$@" > "$fallback_brief"
    else
      python3 "$O/brief.py" "$task" --fix-round --base-ref "$feature" --worktree "$wt" "$@" > "$brief"
      fallback_brief="$BRIEFDIR/${task}.fix-fallback.md"
      python3 "$O/brief.py" "$task" --fix-round --include-diff --base-ref "$feature" --worktree "$wt" "$@" > "$fallback_brief"
    fi
  else
    # Fresh fix round: embed git diff directly so the new session doesn't re-scan the repository.
    if [ -n "$gate_flag" ]; then
      python3 "$O/brief.py" "$task" --fix-round --include-diff --base-ref "$feature" --worktree "$wt" "$gate_flag" "$@" > "$brief"
    else
      python3 "$O/brief.py" "$task" --fix-round --include-diff --base-ref "$feature" --worktree "$wt" "$@" > "$brief"
    fi
  fi
else
  if [ -n "$gate_flag" ]; then
    python3 "$O/brief.py" "$task" "$gate_flag" "$@" > "$brief"
  else
    python3 "$O/brief.py" "$task" "$@" > "$brief"
  fi
fi

# Build agy-run.sh arguments cleanly without `--add-dir $ROOT` unless explicitly requested.
set --
[ "$is_fix_round" -eq 1 ] && [ "$has_prev_conv" -eq 1 ] && [ "$force_fresh" -eq 0 ] && set -- "$@" --resume-last
[ "$no_quota" -eq 1 ] && set -- "$@" --no-quota-check
if [ -n "$timeout_override" ]; then
  set -- "$@" --timeout "$timeout_override"
elif [ "$is_fix_round" -eq 1 ]; then
  # Shorter timeout cap (15 min) for scoped review fix rounds.
  set -- "$@" --timeout "${AGY_FIX_TIMEOUT_SECS:-900}"
fi
[ "$allow_root" -eq 1 ] && set -- "$@" --add-dir "$ROOT"

export AGY_FALLBACK_BRIEF="$fallback_brief"
exec "$O/agy-run.sh" "$task" "$model" "$wt" "$brief" "$@"
