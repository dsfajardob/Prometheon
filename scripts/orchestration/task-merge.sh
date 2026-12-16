#!/bin/sh
# Merge a finished task branch into its feature branch (--no-ff) and remove its worktree, branch
# and build folder. Refuses when the worktree has uncommitted changes.
# usage: task-merge.sh <task id> "<what the task did, for the merge message>"
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
task="${1:?task id}"; body="${2:?merge message body}"
wt="$ROOT/.worktrees/$task"
feature="$(python3 "$ROOT/scripts/orchestration/brief.py" "$task" --field branch)"
[ -z "$(git -C "$wt" status --short | grep -v '^??' || true)" ] || { echo "$task: uncommitted changes" >&2; exit 3; }
git -C "$wt" checkout -q "$feature"
git -C "$wt" merge -q --no-ff "task/$task" -m "Merge task/$task into $feature

$body

Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
tip="$(git -C "$wt" log --oneline -1 | cut -c1-60)"
git -C "$ROOT" worktree remove --force "$wt"
git -C "$ROOT" branch -q -D "task/$task"
rm -rf "$ROOT/target/wt-$task"
echo "$task merged into $feature: $tip"
