#!/usr/bin/env node
// A fake CLI for the test of a mixed flow (crates/flow-daemon/tests/mixed_flows_integration.rs),
// never a real one. It speaks the output protocol of `claude --print --output-format stream-json`
// and decides what to answer ONLY from its prompt and the run key the daemon hands every node it
// runs (`PROMETHEON_RUN_KEY`: its session `s=` and round `r=`). No counter file, no environment
// switch. Without a run key (a call outside a session's step) it answers `ok`.
//
// - `MIXED_ROLE <role>` names the part it plays, `CARD <code>` the card of a per-card run.
// - `LOG_CALLS <path>`: it appends `{role, session, round, card, prompt}` to <path> as it starts,
//   one JSON line a call.
// - `HOLD_IN_ROUND <n> WHILE <path>`: in round n it writes `<path>.held` (its run key) and waits
//   while <path> exists, at most 60 seconds.
// - research answers RESEARCH-FINDING; spec answers SPEC-TEXT; plan answers the cards K-1
//   "Card A" and K-2 "Card B", whose brief holds SEND_BACK_IN_ROUND_1.
// - build writes card-<code>.txt (its session and round) in its working folder and commits it
//   (placeholder identity, no global or system Git configuration).
// - qa rejects in round 1 a card whose prompt holds SEND_BACK_IN_ROUND_1 and approves the rest.
// - notes answers NOTES-OF-ROUND-<round>; with COMMIT_NOTES in its prompt it first writes
//   notes-r<round>.txt in its working folder and commits it. wrap answers WRAPPED.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';

const SEND_BACK = 'SEND_BACK_IN_ROUND_1';

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
}

function emitClaude(text) {
  const session = 'fake-mixed-team';
  const usage = { input_tokens: 10, output_tokens: 5 };
  const lines = [
    { type: 'system', subtype: 'init', session_id: session, model: 'fake-model' },
    { type: 'assistant', message: { model: 'fake-model', content: [{ type: 'text', text }] } },
    { type: 'result', subtype: 'success', is_error: false, result: text, session_id: session, usage },
  ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function commit(file, text, message) {
  fs.writeFileSync(file, text, 'utf8');
  const git = (...args) =>
    execFileSync('git', ['-c', 'user.name=Fake', '-c', 'user.email=fake@x.invalid', ...args], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
      stdio: ['ignore', 'ignore', 'ignore'],
      timeout: 30_000,
    });
  git('add', '-A');
  git('commit', '-q', '-m', message);
}

function build(card, session, round) {
  const file = `card-${card}.txt`;
  commit(file, `${session} ${round}\n`, `Build ${card}`);
  return `built ${file}`;
}

function answer(role, prompt, card, session, round) {
  switch (role) {
    case 'research':
      return 'RESEARCH-FINDING: people keep short notes.';
    case 'spec':
      return 'SPEC-TEXT: a note can be saved and found again.';
    case 'plan':
      return JSON.stringify([
        { code: 'K-1', title: 'Card A', brief: 'Save a note.', size: 'S' },
        { code: 'K-2', title: 'Card B', brief: `List the notes. ${SEND_BACK}`, size: 'S' },
      ]);
    case 'build':
      return build(card, session, round);
    case 'qa':
      return round === 1 && prompt.includes(SEND_BACK)
        ? `rejected\n${card} needs another round`
        : `approved\n${card} passes QA`;
    case 'notes':
      if (prompt.includes('COMMIT_NOTES')) commit(`notes-r${round}.txt`, `${session} ${round}\n`, `Notes of round ${round}`);
      return `NOTES-OF-ROUND-${round}`;
    case 'wrap':
      return 'WRAPPED';
    default:
      throw new Error(`no such role: ${role}`);
  }
}

async function main() {
  const args = process.argv.slice(2);
  if (args.includes('--version')) {
    process.stdout.write('fake-mixed-team 1.0.0\n');
    return;
  }
  const at = args.indexOf('--system-prompt');
  const prompt = `${at >= 0 ? (args[at + 1] ?? '') : ''}\n${readStdin()}`;
  const key = process.env.PROMETHEON_RUN_KEY ?? '';
  const role = prompt.match(/MIXED_ROLE (\w+)/)?.[1];
  const session = key.match(/(?:^|\/)s=([^/]+)/)?.[1];
  const round = Number(key.match(/\/r=(\d+)/)?.[1] ?? 0);
  if (!role || !session || !round) {
    emitClaude('ok');
    return;
  }
  const card = prompt.match(/CARD ([A-Z]+-\d+)/)?.[1] ?? null;
  const log = prompt.match(/LOG_CALLS (\S+)/)?.[1];
  if (log) fs.appendFileSync(log, `${JSON.stringify({ role, session, round, card, prompt })}\n`);
  const hold = prompt.match(/HOLD_IN_ROUND (\d+) WHILE (\S+)/);
  if (hold && Number(hold[1]) === round) {
    fs.writeFileSync(`${hold[2]}.held`, key);
    for (let i = 0; i < 600 && fs.existsSync(hold[2]); i += 1) await sleep(100);
  }
  emitClaude(answer(role, prompt, card, session, round));
}

main().catch((err) => {
  process.stderr.write(`[fake-mixed-team] ${err instanceof Error ? err.message : String(err)}\n`);
  process.exitCode = 1;
});
