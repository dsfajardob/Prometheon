#!/bin/sh
# Run one Antigravity sub-agent non-interactively and log a one-line result.
# usage: agy-run.sh <name> <model> <cwd> <brief-file> [extra agy args...]
#   model: gemini-4-neon-xhigh (default work) | gemini-4-carbon-high (heavy work)
# Output: .worktrees/_orchestration/logs/<name>.out.json (+ .err.log) and a line in _runs.log
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
LOGDIR="$ROOT/.worktrees/_orchestration/logs"
mkdir -p "$LOGDIR"
name="$1"; model="$2"; cwd="$3"; brief="$4"; shift 4
start=$(date +%s)
cd "$cwd" || exit 2
timeout 5400 agy --print "$(cat "$brief")" --model "$model" --mode auto --output-format json --print-timeout 5000s "$@" < /dev/null > "$LOGDIR/$name.out.json" 2> "$LOGDIR/$name.err.log"
code=$?
summary=$(python3 - "$LOGDIR/$name.out.json" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1])); u = d.get('usage', {})
    print('status=' + str(d.get('status')), 'tokens=' + str(u.get('total_tokens')), '|', (d.get('response') or '').strip().replace('\n', ' ')[:300])
except Exception as e:
    print('unparsed-output', e)
PY
)
echo "$(date +%Y-%m-%dT%H:%M:%S) $name model=$model exit=$code elapsed=$(( $(date +%s) - start ))s $summary" >> "$LOGDIR/_runs.log"
exit $code
