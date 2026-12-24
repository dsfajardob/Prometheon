#!/usr/bin/env node
// A fake CLI for the tests of repeating rounds (crates/flow-daemon/tests/
// repeating_rounds_integration.rs), never a real one. It speaks the output protocol of
// `claude --print --output-format stream-json` and decides what to answer ONLY from what it was
// handed: its prompt (the agent's main prompt with the values handed to the node) and the run
// key the daemon hands every node it runs (`PROMETHEON_RUN_KEY`: its node `n=` and round `r=`).
// No counter file, no environment switch, no state of its own.
//
// - It answers every `<node>@<round>` word it was handed, in order and once, then its own
//   `<node>@<round>`, ending in `+in` when its prompt holds the session's input (ROUNDS_INPUT).
// - `FAIL_IN_ROUND <n>` in its prompt: in round n it fails (exit code 1, a reason on stderr).
// - `HOLD_IN_ROUND <n> WHILE <path>`: in round n it writes `<path>.held` (its run key) and waits
//   while <path> exists, at most 60 seconds.
// - `LOG_CALLS <path>`: it appends its run key to <path>, one line a call.
// - `ANSWER_IN_ROUND <n> <text>`: in round n it answers <text>, the rest of that line, with
//   KEY_SHAPED replaced by a key-shaped text it builds (no test file holds one).
// Without a run key (a call outside a session's step) it answers `ok`.
import fs from 'node:fs';

const INPUT = 'ROUNDS_INPUT';

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
}

function emitClaude(text) {
  const session = 'fake-rounds-team';
  const usage = { input_tokens: 10, output_tokens: 5 };
  const lines = [
    { type: 'system', subtype: 'init', session_id: session, model: 'fake-model' },
    { type: 'assistant', message: { model: 'fake-model', content: [{ type: 'text', text }] } },
    { type: 'result', subtype: 'success', is_error: false, result: text, session_id: session, usage },
  ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function main() {
  const args = process.argv.slice(2);
  if (args.includes('--version')) {
    process.stdout.write('fake-rounds-team 1.0.0\n');
    return;
  }
  const at = args.indexOf('--system-prompt');
  const prompt = `${at >= 0 ? (args[at + 1] ?? '') : ''}\n${readStdin()}`;
  const key = process.env.PROMETHEON_RUN_KEY ?? '';
  const log = prompt.match(/LOG_CALLS (\S+)/)?.[1];
  if (log) fs.appendFileSync(log, `${key || 'none'}\n`);
  const node = key.match(/\/n=([^/]+)/)?.[1];
  const round = Number(key.match(/\/r=(\d+)/)?.[1] ?? 0);
  if (!node || !round) {
    emitClaude('ok');
    return;
  }
  const hold = prompt.match(/HOLD_IN_ROUND (\d+) WHILE (\S+)/);
  if (hold && Number(hold[1]) === round) {
    fs.writeFileSync(`${hold[2]}.held`, key);
    for (let i = 0; i < 600 && fs.existsSync(hold[2]); i += 1) await sleep(100);
  }
  const fail = prompt.match(/FAIL_IN_ROUND (\d+)/);
  if (fail && Number(fail[1]) === round) {
    process.stderr.write(`[fake-rounds-team] ${node} fails in round ${round}\n`);
    process.exitCode = 1;
    return;
  }
  const answer = [...prompt.matchAll(/ANSWER_IN_ROUND (\d+) (.+)/g)].find((m) => Number(m[1]) === round);
  if (answer) {
    emitClaude(answer[2].replaceAll('KEY_SHAPED', ['sk', 'ant', 'api03', 'a1'.repeat(16)].join('-')));
    return;
  }
  const handed = [...new Set(prompt.match(/\b[a-z_]+@\d+(?:\+in)?/g) ?? [])];
  const own = `${node}@${round}${prompt.includes(INPUT) ? '+in' : ''}`;
  emitClaude([...handed, own].join(' '));
}

main().catch((err) => {
  process.stderr.write(`[fake-rounds-team] ${err instanceof Error ? err.message : String(err)}\n`);
  process.exitCode = 1;
});
