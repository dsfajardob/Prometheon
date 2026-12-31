#!/usr/bin/env node
// The CLI every fake harness of the ten-screen capture runs (claude, codex, agy, pi, opencode;
// hermes is a stand-in that is not installed). It wraps tests/fixtures/fake-cli-provider.mjs and
// picks, per run, what the run does from the plan the seed wrote (THEME_SCREENS_PLAN): finish at
// once, hold (stream the rule's log, then wait), ask the person one question, or fail; a chat
// reply answers with its rule's text. `agy usage` prints the plan's quota windows.
// A rule with `stream` (a file under tests/fixtures, e.g. streams/claude-sub-agents.script.jsonl)
// plays that CLI output instead: `hold` plays it up to its `{"fake_cli":{"hold_here":true}}`
// line and then waits, `finish` plays it whole (its own last line is the result).
// Nothing here calls a real CLI or the network beyond the daemon's own tool address.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PROVIDER_SCRIPT = path.join(HERE, '..', 'fake-cli-provider.mjs');
const provider = process.env.FAKE_CLI_PROVIDER ?? 'claude';
const argv = process.argv.slice(2);
const plan = JSON.parse(fs.readFileSync(process.env.THEME_SCREENS_PLAN ?? '', 'utf8'));

function run(extraEnv, stdinText) {
  const child = spawn(process.execPath, [PROVIDER_SCRIPT, ...argv], {
    stdio: [stdinText === null ? 'inherit' : 'pipe', 'inherit', 'inherit'],
    env: { ...process.env, FAKE_CLI_PROVIDER: provider, ...extraEnv },
  });
  if (stdinText !== null) child.stdin.end(stdinText);
  // A held run sleeps for minutes: end it with the daemon that started it, so no capture leaves
  // a process behind.
  const parent = process.ppid;
  const watch = setInterval(() => {
    try { process.kill(parent, 0); } catch { child.kill('SIGTERM'); process.exit(0); }
  }, 1000);
  process.on('SIGTERM', () => { child.kill('SIGTERM'); process.exit(143); });
  child.on('exit', (code, signal) => { clearInterval(watch); process.exit(signal ? 130 : (code ?? 0)); });
}

const note = (entry) => fs.appendFileSync(path.join(path.dirname(process.env.THEME_SCREENS_PLAN ?? ''), 'fake-cli.log'), `${JSON.stringify({ provider, ...entry })}\n`);
// The daemon names the node of every flow run; detection and commands pass through, and a chat
// reply that names no node is told by the person's message in its arguments.
const isRun = (process.env.FLOW_NODE_ID ?? '') !== '';
const chat = isRun ? undefined : plan.rules.find((r) => r.chat && argv.join(' ').includes(r.match));
if (provider === 'agy' && argv[0] === 'usage') {
  process.stdout.write(plan.agy_usage);
} else if (chat !== undefined) {
  note({ node: null, does: 'chat', match: chat.match });
  run({ FAKE_CLI_RESULT_TEXT: chat.result }, null);
} else if (!isRun) {
  note({ node: null, does: 'pass', args: argv.slice(0, 3) });
  run({}, null);
} else {
  let stdin = '';
  if (!process.stdin.isTTY) { try { stdin = fs.readFileSync(0, 'utf8'); } catch { stdin = ''; } }
  const text = `${stdin}\n${argv.join(' ')}`;
  const node = process.env.FLOW_NODE_ID ?? '';
  const rule = plan.rules.find((r) => (r.node === undefined || r.node === node) && text.includes(r.match)) ?? { does: 'finish' };
  const log = plan.logs[rule.log ?? 'live_log'];
  const env = {};
  const stream = rule.stream === undefined ? null : fs.readFileSync(path.join(HERE, '..', rule.stream), 'utf8').split('\n').filter((l) => l.trim() !== '');
  if (stream !== null && rule.does === 'hold') {
    const at = stream.findIndex((l) => l.includes('"hold_here"'));
    env.FAKE_CLI_STREAM_SCRIPT = [...(at < 0 ? stream : stream.slice(0, at)), JSON.stringify({ fake_cli: { sleep_ms: plan.hold_ms } })].join('\n');
  } else if (stream !== null) {
    env.FAKE_CLI_STREAM_SCRIPT = stream.join('\n');
  } else if (rule.does === 'hold') {
    // The quota line carries times of this run: left out where the terminal shows the raw lines.
    const lines = [
      ...(rule.quota === false ? [] : [JSON.stringify({ type: 'rate_limit_event', rate_limit_info: { status: 'allowed', unifiedWindows: plan.plan_windows } })]),
      // One line at a time, as a CLI streams, so the app shows each as its own log line.
      ...log.flatMap((line) => [JSON.stringify({ fake_cli: { sleep_ms: 120 } }), JSON.stringify(line)]),
      JSON.stringify({ fake_cli: { sleep_ms: plan.hold_ms } }),
    ];
    env.FAKE_CLI_STREAM_SCRIPT = lines.join('\n');
  } else if (rule.does === 'ask') {
    env.FAKE_CLI_NO_DELIVERABLE = '1';
    env.FAKE_CLI_ASK_USER_JSON = JSON.stringify({ questions: [plan.question] });
  } else if (rule.does === 'fail') {
    env.FAKE_CLI_EXIT_CODE = '1';
    env.FAKE_CLI_RESULT_TEXT = rule.result ?? 'The build failed.';
  } else {
    env.FAKE_CLI_RESULT_TEXT = rule.result ?? 'Done.';
  }
  note({ node, does: rule.does, match: rule.match ?? null });
  run(env, stdin);
}
