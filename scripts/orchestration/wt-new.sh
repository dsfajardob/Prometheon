#!/bin/sh
# Create an isolated git worktree on a new branch and link its dependencies offline
# (AGENTS.md forbids pnpm inside .worktrees): third-party packages point at the main
# checkout's installed copies, @prometheon/* packages point at the worktree's OWN packages.
# usage: wt-new.sh <slug> <new-branch> <base-ref>
set -e
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
slug="$1"; branch="$2"; base="$3"
wt="$ROOT/.worktrees/$slug"
if [ ! -d "$wt" ]; then
  if git -C "$ROOT" show-ref --verify --quiet "refs/heads/$branch"; then
    git -C "$ROOT" worktree add -q "$wt" "$branch"
  else
    git -C "$ROOT" worktree add -q "$wt" -b "$branch" "$base"
  fi
fi
for pkg in canvas contracts domain inspectors nodes ui; do
  src="$ROOT/packages/$pkg/node_modules"; dst="$wt/packages/$pkg/node_modules"
  [ -d "$src" ] || continue
  mkdir -p "$dst"
  for entry in "$src"/*; do
    name=$(basename "$entry")
    case "$name" in
      @prometheon)
        mkdir -p "$dst/@prometheon"
        for ws in "$entry"/*; do ln -sfn "../../../$(basename "$ws")" "$dst/@prometheon/$(basename "$ws")"; done ;;
      @*)
        mkdir -p "$dst/$name"
        for scoped in "$entry"/*; do ln -sfn "$(cd "$scoped" && pwd -P)" "$dst/$name/$(basename "$scoped")"; done ;;
      *) ln -sfn "$(cd "$entry" && pwd -P)" "$dst/$name" ;;
    esac
  done
done
echo "$wt"
