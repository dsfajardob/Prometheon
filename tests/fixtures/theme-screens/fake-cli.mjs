#!/usr/bin/env node
// The CLI every fake harness of the ten-screen capture runs (claude, codex, agy, pi, opencode).
// It wraps tests/fixtures/fake-cli-provider.mjs and picks, per run, what the run does from the
// plan the seed wrote (THEME_SCREENS_PLAN): finish at once, hold (stream a few lines, then wait),
// ask the person one question, or fail. `agy usage` prints the plan's quota windows.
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

// The daemon names the node of every flow run; detection, commands and chat replies pass through.
const isRun = (process.env.FLOW_NODE_ID ?? '') !== '';
if (provider === 'agy' && argv[0] === 'usage') {
  process.stdout.write(plan.agy_usage);
} else if (!isRun) {
  run({}, null);
} else {
  let stdin = '';
  if (!process.stdin.isTTY) { try { stdin = fs.readFileSync(0, 'utf8'); } catch { stdin = ''; } }
  const text = `${stdin}\n${argv.join(' ')}`;
  const node = process.env.FLOW_NODE_ID ?? '';
  const rule = plan.rules.find((r) => (r.node === undefined || r.node === node) && text.includes(r.match)) ?? { does: 'finish' };
  const env = {};
  if (rule.does === 'hold') {
    const lines = [
      JSON.stringify({ type: 'rate_limit_event', rate_limit_info: { status: 'allowed', unifiedWindows: plan.plan_windows } }),
      ...plan.live_log.map((line) => JSON.stringify(line)),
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
  fs.appendFileSync(path.join(path.dirname(process.env.THEME_SCREENS_PLAN ?? ''), 'fake-cli.log'),
    `${JSON.stringify({ provider, node, does: rule.does, match: rule.match ?? null })}\n`);
  run(env, stdin);
}
