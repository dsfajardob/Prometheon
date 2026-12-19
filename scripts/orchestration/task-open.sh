#!/bin/sh
# Prepare one task for an Opus sub-agent: feature branch (from the current epic branch if it is
# missing), worktree .worktrees/<task> on task/<task>, and the brief file. Prints the brief path.
# usage: task-open.sh <task id> [--note "extra instruction"]...
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
task="${1:?task id}"; shift
O="$ROOT/scripts/orchestration"
feature="$(python3 "$O/brief.py" "$task" --field branch)"
[ -n "$feature" ] || { echo "no feature branch for $task in the plan" >&2; exit 2; }
# Line B (docs/plan/PARALLEL-PLAN.md) sets LANE_BASE=lane-b: a new feature branch is cut from it.
epic="${LANE_BASE:-$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)}"
git -C "$ROOT" show-ref --verify --quiet "refs/heads/$feature" || git -C "$ROOT" branch "$feature" "$epic"
"$O/wt-new.sh" "$task" "task/$task" "$feature" > /dev/null
brief="$ROOT/.worktrees/_orchestration/briefs/$task.md"
mkdir -p "$(dirname "$brief")"
python3 "$O/brief.py" "$task" "$@" > "$brief"
echo "$task | $feature | $(git -C "$ROOT/.worktrees/$task" log --oneline -1 | cut -c1-40) | $brief ($(wc -c < "$brief" | tr -d ' ') bytes)"
