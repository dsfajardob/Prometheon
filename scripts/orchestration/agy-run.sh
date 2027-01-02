#!/bin/sh
# Run one Antigravity sub-agent non-interactively with quota guards, per-round archiving,
# conversation resume support, and full token/cache/thinking telemetry.
#
# usage: agy-run.sh <name> <model> <cwd> <brief-file> [options / extra agy args...]
#   model tiers:
#     flash-lite | gemini-3-flash-lite          -> fast mechanical / exploration
#     flash      | gemini-3-flash[:effort]      -> config JSON, screenshot drivers, simple tests
#     neon-medium | gemini-4-neon:medium        -> fix rounds, localized edits
#     neon | neon-high | gemini-4-neon[:high]   -> default implementation (replaces xhigh bloat)
#     carbon-high | gemini-4-carbon[:high]      -> Round-1 heavy cross-crate work only
#   script options (stripped before calling agy):
#     --resume-last       Resume conversation_id from prior <name>.out.json if available
#     --no-quota-check    Bypass pre-flight `agy usage` circuit breaker
#     --timeout <secs>    Override print timeout in seconds (default: AGY_TIMEOUT_SECS=1500)
#   env overrides:
#     AGY_TIMEOUT_SECS=1500             Max seconds per sub-agent turn (was 5000s)
#     AGY_MIN_5H_PCT=10                 Pause/wait when 5h window remaining < 10% (90% used)
#     AGY_MIN_WEEKLY_PCT=5              Pause when weekly window remaining < 5% (95% used; hard stop if dry)
#     AGY_MAX_DAILY_WEEKLY_BURN_PCT=100 Disabled daily slice throttle per user directive (100%)
#     AGY_SKIP_QUOTA_CHECK=1            Skip pre-flight `agy usage` check
#     AGY_FALLBACK_BRIEF=<path>         Full brief to use if --resume-last fails with 0 tokens
set -u

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}" ;; esac
LOGDIR="${AGY_LOGDIR:-$ROOT/.worktrees/_orchestration/logs}"
mkdir -p "$LOGDIR"

if [ "$#" -lt 4 ]; then
  echo "usage: agy-run.sh <name> <model> <cwd> <brief-file> [--resume-last] [--no-quota-check] [--timeout SECS] [agy args...]" >&2
  exit 2
fi

name="$1"; raw_model="$2"; cwd="$3"; brief="$4"; shift 4

resume_last=0
skip_quota="${AGY_SKIP_QUOTA_CHECK:-0}"
timeout_secs="${AGY_TIMEOUT_SECS:-1500}"

# Parse wrapper-specific flags while preserving arbitrary extra `agy` flags in order.
set -- "$@" --__END_ARGS__
while [ "$1" != "--__END_ARGS__" ]; do
  arg="$1"; shift
  case "$arg" in
    --resume-last) resume_last=1 ;;
    --no-quota-check) skip_quota=1 ;;
    --timeout) timeout_secs="${1:?missing value for --timeout}"; shift ;;
    *) set -- "$@" "$arg" ;;
  esac
done
shift # pop --__END_ARGS__

# Resolve model + effort tier cleanly.
agy_model="$raw_model"
agy_effort=""
model_label="$raw_model"
case "$raw_model" in
  *:*)
    agy_model="${raw_model%%:*}"
    agy_effort="${raw_model#*:}"
    model_label="${agy_model}:${agy_effort}"
    ;;
  flash-lite)
    agy_model="gemini-3-flash-lite"
    model_label="gemini-3-flash-lite"
    ;;
  flash)
    agy_model="gemini-3-flash"
    agy_effort="high"
    model_label="gemini-3-flash:high"
    ;;
  neon-low)
    agy_model="gemini-4-neon"
    agy_effort="low"
    model_label="gemini-4-neon:low"
    ;;
  neon-medium)
    agy_model="gemini-4-neon"
    agy_effort="medium"
    model_label="gemini-4-neon:medium"
    ;;
  neon|neon-high)
    agy_model="gemini-4-neon"
    agy_effort="high"
    model_label="gemini-4-neon:high"
    ;;
  neon-xhigh)
    agy_model="gemini-4-neon-xhigh"
    model_label="gemini-4-neon-xhigh"
    ;;
  carbon|carbon-high)
    agy_model="gemini-4-carbon"
    agy_effort="high"
    model_label="gemini-4-carbon:high"
    ;;
esac

# The installed agy (1.5.31, `agy models`) offers no gemini-3-flash model: a run on it fails at once
# ("not recognized as a known model"). Until one exists, the flash tiers run on Neon at low effort.
case "$agy_model" in
  gemini-3-flash*)
    agy_model="gemini-4-neon"
    agy_effort="low"
    model_label="gemini-4-neon:low"
    ;;
esac

# Pre-flight quota & daily weekly-slice circuit breaker.
if [ "$skip_quota" != "1" ]; then
  usage_out="$(timeout 15 agy usage < /dev/null 2>/dev/null || true)"
  if [ -n "$usage_out" ]; then
    quota_check="$(
      AGY_USAGE_RAW="$usage_out" \
      AGY_QUOTA_STATE="$LOGDIR/_quota_state.json" \
      AGY_MODEL_CHECK="$agy_model" \
      AGY_MIN_5H="${AGY_MIN_5H_PCT:-10}" \
      AGY_MIN_WEEKLY="${AGY_MIN_WEEKLY_PCT:-5}" \
      AGY_MAX_DAILY_BURN="${AGY_MAX_DAILY_WEEKLY_BURN_PCT:-100}" \
      python3 - <<'PY'
import datetime, json, os, re, sys

raw = os.environ["AGY_USAGE_RAW"]
state_path = os.environ["AGY_QUOTA_STATE"]
model = os.environ["AGY_MODEL_CHECK"].lower()
min_5h = int(os.environ["AGY_MIN_5H"])
min_weekly = int(os.environ["AGY_MIN_WEEKLY"])
max_daily = int(os.environ["AGY_MAX_DAILY_BURN"])

target_family = "gemini" if "gemini" in model else "claude"
weekly_rem = None
five_h_rem = None

for line in raw.splitlines():
    clean = re.sub(r"^.*\r", "", line).strip()
    cols = [c.strip() for c in re.split(r"\t+|\s{2,}", clean) if c.strip()]
    if len(cols) < 3 or not cols[2].endswith("%"):
        continue
    fam, win, pct_s = cols[0].lower(), cols[1].lower(), cols[2][:-1].strip()
    if target_family not in fam:
        continue
    if not pct_s.isdigit():
        continue
    pct = int(pct_s)
    rem = pct if "remaining" in win else max(0, 100 - pct)
    if "week" in win:
        weekly_rem = rem
    elif "five" in win or "5" in win or "hour" in win:
        five_h_rem = rem

if weekly_rem is None and five_h_rem is None:
    sys.exit(0)

today = datetime.date.today().isoformat()
try:
    state = json.load(open(state_path)) if os.path.exists(state_path) else {}
except Exception:
    state = {}

day_rec = state.get(today, {})
if weekly_rem is not None:
    start_w = day_rec.get("start_weekly_remaining", weekly_rem)
    # Handle weekly quota reset mid-day where remaining jumps upward.
    if weekly_rem > start_w:
        start_w = weekly_rem
    day_rec["start_weekly_remaining"] = start_w
    day_rec["last_weekly_remaining"] = weekly_rem
if five_h_rem is not None:
    day_rec["last_5h_remaining"] = five_h_rem
day_rec["updated_at"] = datetime.datetime.now().isoformat(timespec="seconds")
state[today] = day_rec
try:
    tmp_p = state_path + ".tmp"
    with open(tmp_p, "w") as f:
        json.dump(state, f, indent=2, sort_keys=True)
    os.replace(tmp_p, state_path)
except Exception:
    pass

reasons = []
if five_h_rem is not None and five_h_rem < min_5h:
    reasons.append(f"5h_remaining={five_h_rem}% < {min_5h}% floor")
if weekly_rem is not None and weekly_rem < min_weekly:
    reasons.append(f"weekly_remaining={weekly_rem}% < {min_weekly}% floor")
if weekly_rem is not None:
    burned = max(0, day_rec["start_weekly_remaining"] - weekly_rem)
    if burned >= max_daily:
        reasons.append(f"daily_weekly_burn={burned}% >= {max_daily}% daily slice cap (started today at {day_rec['start_weekly_remaining']}%)")

if reasons:
    print("BLOCK|" + "; ".join(reasons) + f" [weekly={weekly_rem}%, 5h={five_h_rem}%]")
else:
    print(f"OK|weekly={weekly_rem}% 5h={five_h_rem}%")
PY
    )"
    case "$quota_check" in
      BLOCK\|*)
        reason="${quota_check#BLOCK|}"
        echo "agy-run.sh: QUOTA CIRCUIT BREAKER refused dispatch for $name: $reason" >&2
        echo "  Override with --no-quota-check, AGY_SKIP_QUOTA_CHECK=1, or adjust AGY_MAX_DAILY_WEEKLY_BURN_PCT / AGY_MIN_5H_PCT." >&2
        echo "$(date +%Y-%m-%dT%H:%M:%S) $name model=$model_label exit=75 elapsed=0s status=QUOTA_PAUSED tokens=0 | $reason" >> "$LOGDIR/_runs.log"
        exit 75
        ;;
    esac
  elif [ "${AGY_STRICT_QUOTA:-0}" = "1" ]; then
    echo "agy-run.sh: failed to read 'agy usage' under AGY_STRICT_QUOTA=1" >&2
    exit 75
  fi
fi

# Preserve existing un-numbered Round-1 output before determining the next round index.
if [ -s "$LOGDIR/$name.out.json" ] && [ ! -e "$LOGDIR/${name}.r1.out.json" ]; then
  cp -p "$LOGDIR/$name.out.json" "$LOGDIR/${name}.r1.out.json" 2>/dev/null || true
  [ -e "$LOGDIR/$name.err.log" ] && cp -p "$LOGDIR/$name.err.log" "$LOGDIR/${name}.r1.err.log" 2>/dev/null || true
fi

round=1
while [ -e "$LOGDIR/${name}.r${round}.out.json" ]; do
  round=$((round + 1))
done
round_out="$LOGDIR/${name}.r${round}.out.json"
round_err="$LOGDIR/${name}.r${round}.err.log"

# Resolve conversation_id if --resume-last was requested.
resume_conv=""
if [ "$resume_last" = "1" ] && [ -s "$LOGDIR/$name.out.json" ]; then
  resume_conv="$(python3 - "$LOGDIR/$name.out.json" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    cid = (d.get("conversation_id") or "").strip()
    if cid and d.get("status") == "SUCCESS":
        print(cid)
except Exception:
    pass
PY
  )"
fi

cd "$cwd" || exit 2
hard_timeout=$((timeout_secs + 120))

# Shared machine (docs/plan/RULES.md): everything an Antigravity run starts inherits these.
# Its builds use a quarter of the cores, run niced so that a gate keeps the priority, and
# start from a target folder seeded with compiled third-party crates (target-seed.sh).
ncpu="$(sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 8)"
agy_jobs=$((ncpu / 4)); [ "$agy_jobs" -ge 2 ] || agy_jobs=2
agy_jobs="${AGY_BUILD_JOBS:-$agy_jobs}"
agy_nice="${AGY_NICE:-10}"
export CARGO_BUILD_JOBS="$agy_jobs" GOMAXPROCS="$agy_jobs"
export RUST_TEST_THREADS="${RUST_TEST_THREADS:-2}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/wt-$(basename "$cwd")}"
# Tests of the worktree read the worktree's own plugins, not the main checkout's (see gate.sh).
if [ -d "$cwd/plugins" ]; then export FLOW_PLUGINS_DIR="$(cd "$cwd" && pwd)/plugins"; fi
"$ROOT/scripts/orchestration/target-seed.sh" "$CARGO_TARGET_DIR" > /dev/null 2>&1 || true
if command -v sccache >/dev/null 2>&1 && [ -z "${RUSTC_WRAPPER:-}" ]; then
  export RUSTC_WRAPPER="sccache"
fi

run_once() {
  use_conv="$1"
  use_brief="$2"
  shift 2 # what is left in "$@" are the caller's extra agy arguments
  prompt_body="$(cat "$use_brief")"
  if [ -n "$agy_effort" ] && [ -n "$use_conv" ]; then
    timeout "$hard_timeout" nice -n "$agy_nice" agy --prompt="$prompt_body" --model "$agy_model" --effort "$agy_effort" --conversation "$use_conv" --mode auto --output-format json --print-timeout "${timeout_secs}s" "$@" < /dev/null > "$round_out" 2> "$round_err"
  elif [ -n "$agy_effort" ]; then
    timeout "$hard_timeout" nice -n "$agy_nice" agy --prompt="$prompt_body" --model "$agy_model" --effort "$agy_effort" --mode auto --output-format json --print-timeout "${timeout_secs}s" "$@" < /dev/null > "$round_out" 2> "$round_err"
  elif [ -n "$use_conv" ]; then
    timeout "$hard_timeout" nice -n "$agy_nice" agy --prompt="$prompt_body" --model "$agy_model" --conversation "$use_conv" --mode auto --output-format json --print-timeout "${timeout_secs}s" "$@" < /dev/null > "$round_out" 2> "$round_err"
  else
    timeout "$hard_timeout" nice -n "$agy_nice" agy --prompt="$prompt_body" --model "$agy_model" --mode auto --output-format json --print-timeout "${timeout_secs}s" "$@" < /dev/null > "$round_out" 2> "$round_err"
  fi
}

start=$(date +%s)
resumed_flag="no"
if [ -n "$resume_conv" ]; then
  resumed_flag="yes"
  run_once "$resume_conv" "$brief" "$@"
  code=$?
  # If resuming failed immediately without spending tokens (e.g. expired local session), fall back cleanly once.
  if [ "$code" -ne 0 ]; then
    zero_tok="$(python3 - "$round_out" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    print("0" if int((d.get("usage") or {}).get("total_tokens") or 0) == 0 else "1")
except Exception:
    print("0")
PY
    )"
    if [ "$zero_tok" = "0" ]; then
      resumed_flag="fallback"
      fb_brief="${AGY_FALLBACK_BRIEF:-$brief}"
      [ -f "$fb_brief" ] || fb_brief="$brief"
      run_once "" "$fb_brief" "$@"
      code=$?
    fi
  fi
else
  run_once "" "$brief" "$@"
  code=$?
fi

cp -f "$round_out" "$LOGDIR/$name.out.json" 2>/dev/null || true
cp -f "$round_err" "$LOGDIR/$name.err.log" 2>/dev/null || true

summary="$(python3 - "$round_out" "r${round}" "$resumed_flag" <<'PY'
import json, sys
path, rnd, resumed = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    d = json.load(open(path))
    u = d.get("usage") or {}
    tot = u.get("total_tokens", 0)
    inp = u.get("input_tokens", 0)
    out = u.get("output_tokens", 0)
    thk = u.get("thinking_tokens", 0)
    crd = u.get("cache_read_tokens", 0)
    cid = (d.get("conversation_id") or "-")[:8]
    denied = len(d.get("denied_actions") or [])
    resp = (d.get("response") or "").strip().replace("\n", " ")[:300]
    extra = f" denied={denied}" if denied else ""
    print(
        f"status={d.get('status')} tokens={tot} round={rnd} "
        f"in={inp} out={out} think={thk} cache={crd} conv={cid} resumed={resumed}{extra} | {resp}"
    )
except Exception as e:
    print(f"status=UNPARSED tokens=0 round={rnd} resumed={resumed} | unparsed-output {e}")
PY
)"

elapsed=$(( $(date +%s) - start ))
echo "$(date +%Y-%m-%dT%H:%M:%S) $name model=$model_label exit=$code elapsed=${elapsed}s $summary" >> "$LOGDIR/_runs.log"
exit "$code"
