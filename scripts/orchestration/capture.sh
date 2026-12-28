#!/bin/bash
# Take screenshots of the UI of one checkout in an isolated copy of the app.
#
# usage: capture.sh <checkout dir> <out dir> <driver.mjs>
#
# Starts, on scratch ports, a daemon built from <checkout dir> (fake CLIs only, its own data
# folder, a scratch Git repository as its working directory), a Vite dev server for that
# checkout's UI and a headless Brave with the DevTools protocol; runs the driver (a Node script
# that talks to http://127.0.0.1:$CDP_PORT (default 9317) and saves PNGs into <out dir>); then stops what it
# started. Never touches ports 3000 / 5173 or /tmp/prometheon-data (the user's own instance),
# and never runs a real CLI of an AI vendor.
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$ROOT" in */.worktrees/*) ROOT="${ROOT%%/.worktrees/*}";; esac
SRC="$(cd "${1:?checkout dir}" && pwd)"
mkdir -p "${2:?out dir}"
OUT="$(cd "$2" && pwd)" # absolute: the daemon and Vite start from other folders
DRIVER="$(cd "$(dirname "${3:?driver script}")" && pwd)/$(basename "$3")"
# Line B of PARALLEL-PLAN.md sets CAPTURE_PORTS="3927 5927 9327" so both lines can capture at once.
# Several captures may run at once: each holds a port-set lock (target/capture-locks/<daemon port>).
# Without CAPTURE_PORTS the first free set from 3917/5917/9317 upward (step 10) is taken. A set held
# by a live capture is never stopped; a lock whose owner is gone is reclaimed.
LOCKS="$ROOT/target/capture-locks"; mkdir -p "$LOCKS"
take_lock() { # $1 = daemon port
  local d="$LOCKS/$1"
  if mkdir "$d" 2>/dev/null; then echo $$ > "$d/pid"; return 0; fi
  local owner; owner="$(cat "$d/pid" 2>/dev/null)"
  if [ -n "$owner" ] && kill -0 "$owner" 2>/dev/null; then return 1; fi
  rm -rf "$d"; mkdir "$d" 2>/dev/null && { echo $$ > "$d/pid"; return 0; }
  return 1
}
if [ -n "${CAPTURE_PORTS:-}" ]; then
  set -- $CAPTURE_PORTS
  take_lock "$1" || { echo "capture: ports $CAPTURE_PORTS are held by another live capture"; exit 1; }
else
  got=""
  for i in $(seq 0 19); do
    set -- $((3917 + i*10)) $((5917 + i*10)) $((9317 + i*10))
    take_lock "$1" || continue
    busy=0; for p in "$@"; do lsof -nP -iTCP:$p -sTCP:LISTEN >/dev/null 2>&1 && busy=1; done
    [ $busy = 0 ] && { got=1; break; }
    rm -rf "$LOCKS/$1"
  done
  [ -n "$got" ] || { echo "capture: no free port set"; exit 1; }
fi
DAEMON_PORT=$1; VITE_PORT=$2; CDP_PORT=$3; MYLOCK="$LOCKS/$DAEMON_PORT"
echo "capture: ports $DAEMON_PORT $VITE_PORT $CDP_PORT"
W="$OUT/work"
NODE="$(command -v node)"
mkdir -p "$W/bin" "$W/ws"
# The work folder is its own repo, so no screen ever shows an enclosing repository path.
[ -d "$W/.git" ] || git -c init.defaultBranch=main init -q "$W"

# Stop by port, and only what this script starts (matched by command line).
stop_all() {
  for p in $DAEMON_PORT $VITE_PORT $CDP_PORT; do
    for pid in $(lsof -nP -iTCP:$p -sTCP:LISTEN -t 2>/dev/null); do
      cmd="$(ps -p "$pid" -o command= 2>/dev/null)"
      case "$cmd" in
        *flow-daemon*"--port $DAEMON_PORT"*|*vite*"--port $VITE_PORT"*|*"remote-debugging-port=$CDP_PORT"*) kill "$pid" 2>/dev/null;;
      esac
    done
  done
  sleep 2
  pkill -f "user-data-dir=$W/brave" 2>/dev/null
  sleep 1
}
ports_free() {
  for p in $DAEMON_PORT $VITE_PORT $CDP_PORT; do
    lsof -nP -iTCP:$p -sTCP:LISTEN >/dev/null 2>&1 && return 1
  done
  return 0
}

ports_free || { echo "capture: a scratch port is busy; stopping leftovers of an earlier capture"; stop_all; }
ports_free || { echo "capture: ports still busy, giving up"; rm -rf "$MYLOCK"; exit 1; }
trap 'stop_all; rm -rf "$MYLOCK"' EXIT

TARGET="$ROOT/target/wt-$(basename "$SRC")"
( cd "$SRC" && CARGO_TARGET_DIR="$TARGET" "$HOME/.cargo/bin/cargo" build -p flow-daemon > "$W/build.log" 2>&1 ) \
  || { echo "capture: daemon build failed"; tail -5 "$W/build.log"; exit 1; }

for c in claude codex agy pi opencode; do
  printf '#!/bin/sh\nexport FAKE_CLI_PROVIDER="%s"\nexec %s %s/tests/fixtures/fake-cli-provider.mjs "$@"\n' "$c" "$NODE" "$SRC" > "$W/bin/$c"
  chmod +x "$W/bin/$c"
done
# Hermes has no fake: a stub whose --version fails, written before the daemon's boot-time detection.
printf '#!/bin/sh\nexit 1\n' > "$W/bin/hermes"; chmod +x "$W/bin/hermes"
( cd "$W/ws" && { [ -d .git ] || { git init -q . && git -c user.name=capture -c user.email=capture@example.com commit -q --allow-empty -m init; }; } )
rm -rf "$W/data" "$W/brave"; mkdir -p "$W/data"

printf '[user]\n\tname = Capture\n\temail = capture@example.com\n' > "$W/gitconfig"
# Captures never show the real git identity: the daemon reads a stand-in gitconfig.
( cd "$W/ws" && GIT_CONFIG_GLOBAL="$W/gitconfig" GIT_CONFIG_NOSYSTEM=1 PATH="$W/bin:$(dirname "$NODE"):/usr/bin:/bin" FLOW_ALLOWED_ORIGINS="http://127.0.0.1:$VITE_PORT" \
    exec "$TARGET/debug/flow-daemon" --data-dir "$W/data" --port $DAEMON_PORT > "$W/daemon.log" 2>&1 ) &
for _ in $(seq 1 80); do curl -s -o /dev/null "http://127.0.0.1:$DAEMON_PORT/api/harnesses" && break; sleep 0.5; done
( cd "$SRC/packages/canvas" && FLOW_DAEMON_ORIGIN="http://127.0.0.1:$DAEMON_PORT" \
    exec "$ROOT/node_modules/.bin/vite" --host 127.0.0.1 --port $VITE_PORT --strictPort > "$W/vite.log" 2>&1 ) &
for _ in $(seq 1 80); do curl -s -o /dev/null "http://127.0.0.1:$VITE_PORT/" && break; sleep 0.5; done
"/Applications/Brave Browser.app/Contents/MacOS/Brave Browser" --headless=new --remote-debugging-port=$CDP_PORT \
  --user-data-dir="$W/brave" --window-size=1440,900 --no-first-run about:blank > "$W/brave.log" 2>&1 &
sleep 3
echo "capture: app up (vite $(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$VITE_PORT/"))"

CDP_PORT=$CDP_PORT VITE_PORT=$VITE_PORT DAEMON_PORT=$DAEMON_PORT "$NODE" "$DRIVER" > "$W/drive.log" 2>&1 &
DP=$!; n=0; limit=$(( ${CAPTURE_TIMEOUT:-900} / 2 ))
while kill -0 $DP 2>/dev/null && [ $n -lt $limit ]; do sleep 2; n=$((n+1)); done
if kill -0 $DP 2>/dev/null; then kill $DP 2>/dev/null; DS=124; echo "capture: driver timed out"; else wait $DP; DS=$?; fi
tail -5 "$W/drive.log" | cut -c1-200

trap 'rm -rf "$MYLOCK"' EXIT
stop_all
ls -la "$OUT" | grep "png" | awk '{print $5, $9}'
head -6 "$OUT/console.txt" 2>/dev/null | cut -c1-200
ports_free && echo "capture: scratch ports are free" || echo "capture: WARNING a scratch port is still busy"
echo "capture: driver exit $DS"
exit $DS
