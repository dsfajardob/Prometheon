#!/bin/sh
# Hand one task of IMPLEMENTATION_PLAN.md to an Antigravity sub-agent.
# usage: dispatch.sh <task id> [--note "extra instruction"]...
#   - the feature branch comes from the plan; it is created from the current epic branch if missing
#   - the task gets its own worktree .worktrees/<task id> on branch task/<task id>
#   - the brief is built from the plan by brief.py and kept in .worktrees/_orchestration/briefs/
#   - the result line lands in .worktrees/_orchestration/logs/_runs.log
# Run it in the background; one call per task. Review and merge are the orchestrator's next steps.
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
task="$1"; shift
O="$ROOT/scripts/orchestration"
feature="$(python3 "$O/brief.py" "$task" --field branch)"
model="$(python3 "$O/brief.py" "$task" --field model)"
[ -n "$feature" ] || { echo "no feature branch for $task in the plan" >&2; exit 2; }
[ "$model" != "orchestrator" ] || { echo "$task is an orchestrator task, not dispatched" >&2; exit 2; }
epic="$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
git -C "$ROOT" show-ref --verify --quiet "refs/heads/$feature" || git -C "$ROOT" branch "$feature" "$epic"
"$O/wt-new.sh" "$task" "task/$task" "$feature" > /dev/null
mkdir -p "$ROOT/.worktrees/_orchestration/briefs"
brief="$ROOT/.worktrees/_orchestration/briefs/$task.md"
python3 "$O/brief.py" "$task" "$@" > "$brief"
exec "$O/agy-run.sh" "$task" "$model" "$ROOT/.worktrees/$task" "$brief" --add-dir "$ROOT"
