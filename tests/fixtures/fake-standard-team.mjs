#!/usr/bin/env node
// A fake CLI that plays every role of the shipped "Standard product team" flow
// (definitions/flows/tpl_software_factory.json) and of its earlier, larger shape kept for tests
// (tests/fixtures/flows/standard-team-v8.json: Architect, spec checker, review adviser and round
// Integration), for tests and screenshots only. It speaks the output protocol of the CLI it stands
// in for (`claude --print --output-format stream-json`, or
// `codex exec --json`) and decides what to answer ONLY from its prompt and its working folder:
// no counter file, no environment switch, no state anywhere else.
//
// - The product manager in Spec writes docs/product-spec.md beginning with a `Size:` line and
//   answers the same text. The architect writes docs/architecture.md (no `Size:` line) and, when
//   its run may consult, asks the same question of the PM (a talk line within Spec) and of the
//   backend developer (a talk line to a node of a later step); it reports both outcomes in its
//   answer.
// - The Spec checker rejects with one finding until both documents hold MARKER; a writer whose
//   prompt carries that finding adds MARKER (the revision without a person).
// - The product manager in Planning answers a chain of three cards (backend M, frontend M, backend
//   L) too large for a Small appetite; when its prompt carries the plan check's refusal it answers
//   the same cards with those the refusal names marked for later. The first card's brief quotes
//   the prose of the brief the PM was given (what it plans from).
// - A developer writes one file named after its prompt and commits it in its working folder
//   (placeholder identity, no global or system Git configuration); QA approves.
// - A developer whose card's acceptance criteria hold ASK_ARCHITECT or ASK_PM asks that agent
//   (agent-architect, agent-pm) QUESTION along its talk line and reports the outcome.
// - QA sends back once a card whose acceptance criteria hold REJECT_ONCE: it rejects with
//   QA_FINDING and leaves a marker in the run's folder, next to its checkout (never in the work);
//   finding the marker on its next round, it approves. It rejects a card whose acceptance
//   criteria hold REJECT_ALWAYS with QA_FINDING every round.
// - A developer fails (exit code 1, CANNOT_BUILD on stderr) on a card whose acceptance criteria
//   hold CANNOT_BUILD.
// - A developer changes and commits nothing on a card whose acceptance criteria hold ALREADY_DONE
//   (an earlier card already did its work); QA approves it as it stands. On one that holds
//   NO_VERDICT the developer does the same and QA answers with no verdict word at all.
// - A developer whose prompt holds `Write shared.txt with: <line>` also writes `<line>` to
//   shared.txt; when asked to bring a session branch into its branch, it merges that branch and
//   resolves shared.txt unless its prompt holds KEEP_CONFLICT. One told that its check fails
//   together with the work that landed while it was built (RETEST_FAILED) also writes ok.txt.
//   One whose prompt holds `Also write <name>.txt.` writes that file too, and one whose prompt
//   holds `Build once <path> exists.` waits (up to a minute) for that file before it builds.
// - A planner asked for docs ends K-1's acceptance criteria with DOCS_CRITERION and the other
//   cards' with FEATURE_DOCS; a developer whose card holds DOCS_CRITERION writes the section
//   "How to run" into README.md (creating it when missing) unless README.md already has one.
// - In Integration, the fixers leave the repository untouched unless QA reported
//   INTEGRATION_FINDING or a person sent the Integration card back with feedback; Integration QA
//   approves at once by default, asks for a fix once when the prompt holds INTEGRATION_ASK_FIX,
//   rejects every round when it holds INTEGRATION_REJECT_ALWAYS, and emits a JSON verdict with
//   `follow_ups` when the prompt holds `INTEGRATION_FOLLOW_UP: <title> | <brief>[ | <folder_id>]`.
// - The Breaker (the adversarial tester, off in the template) commits a failing test,
//   BREAKER_TEST, that names the criterion it attacks, the first time in a run for a card whose
//   acceptance criteria hold BREAKER_ONCE (a marker in the run's folder, as QA's), and answers
//   with its report: `FAILED <BREAKER_TEST>: <BREAKER_FINDING>`, else that every test passed.
//   QA rejects with the finding when its prompt carries that FAILED line and the test is in its
//   folder.
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const FINDING = 'The specification does not say what the user sees when saving fails.';
const MARKER = 'When saving fails, the user sees why and can try again.';
const QUESTION = 'Which screen shows the saved note first?';
const ANSWER = 'The note list shows the saved note first.';
const REFUSAL_KEY = 'too big for the appetite';
const REJECT_ONCE = 'QA sends this card back once.';
const REJECT_ALWAYS = 'QA rejects this card every round.';
const QA_FINDING = 'The saved note is not shown after a reload.';
const CANNOT_BUILD = 'The developer cannot build this card.';
const ALREADY_DONE = 'An earlier card already did this work.';
const NO_VERDICT = 'QA answers this card with no verdict.';
const KEEP_CONFLICT = 'Never resolve a merge conflict.';
const RETEST_FAILED = 'not together with the work that landed while it was built';
const ASK_ARCHITECT = 'Ask the architect before building.';
const ASK_PM = 'Ask the PM before building.';
const ADVISER_VERDICT = 'ADVISER_VERDICT:';
const INTEGRATION_ASK_FIX = 'Integration QA asks for a fix once.';
const INTEGRATION_REJECT_ALWAYS = 'Integration QA rejects every round.';
const INTEGRATION_REJECT_ROUND_ONE = 'Integration QA rejects round 1.';
const INTEGRATION_SECRET_FINDING = 'Integration QA leaks a secret finding.';
const INTEGRATION_FINDING = 'The note list and the store disagree on the note id.';
const INTEGRATION_FOLLOW_UP = 'INTEGRATION_FOLLOW_UP:';
const INTEGRATION_TEXT_FOLLOW_UPS = 'Integration QA answers in text with follow-ups.';
const BREAKER_ONCE = 'The Breaker finds a failing test once.';
const BREAKER_FINDING = 'BREAKER-FAIL: saving an empty note is accepted.';
const BREAKER_TEST = 'tests/adversarial/empty-note.test.mjs';
const BREAKER_FAILED = `FAILED ${BREAKER_TEST}`;
const DOCS_CRITERION = 'Docs: creates README.md with "How to run" (install, run, test).';
const FEATURE_DOCS = 'Docs: describes the feature in its own file under docs/.';
const HOW_TO_RUN = [
  '## How to run',
  '',
  '- Install: `npm install` (installs the dependencies).',
  '- Run: `npm start` (serves the app on http://localhost:3000).',
  '- Test: `npm test` (every test passes).',
  '',
].join('\n');

const card = (code, title, tag, size, depends, later, quote = '', docs = '') => ({
  code,
  title,
  brief: quote ? `${title}, end to end. From the brief: ${quote}` : `${title}, end to end.`,
  acceptance_criteria: `${title} works and is covered by a test.${docs ? `\n${docs}` : ''}`,
  size,
  depends_on_codes: depends,
  tags: [tag],
  ...(later ? { later: true } : {}),
});

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
}

function read(file) {
  try {
    return fs.readFileSync(path.join(process.cwd(), file), 'utf8');
  } catch {
    return '';
  }
}

function write(file, text) {
  const at = path.join(process.cwd(), file);
  fs.mkdirSync(path.dirname(at), { recursive: true });
  fs.writeFileSync(at, text, 'utf8');
}

/** One `ask_agent` call through the run's tool endpoint: `[answered, text]`. */
async function ask(agentId) {
  const { PROMETHEON_RUN_TICKET: ticket, PROMETHEON_TOOL_URL: url } = process.env;
  const body = {
    jsonrpc: '2.0',
    id: 1,
    method: 'tools/call',
    params: { name: 'ask_agent', arguments: { agent_id: agentId, question: QUESTION } },
  };
  try {
    const reply = await fetch(url, {
      method: 'POST',
      headers: { authorization: `Bearer ${ticket}`, 'content-type': 'application/json' },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(60_000),
    });
    const result = (await reply.json())?.result ?? {};
    const content = result.structuredContent ?? {};
    const text = result.isError ? content.reason : content.text;
    return [result.isError !== true, String(text ?? JSON.stringify(result))];
  } catch (err) {
    return [false, `the question could not be sent: ${String(err)}`];
  }
}

/** The prose lines of the brief that follows the planner's `from this brief:`, on one line. */
function briefProse(prompt) {
  const key = 'from this brief:';
  const at = prompt.indexOf(key);
  if (at < 0) return '';
  const rest = prompt.slice(at + key.length);
  const end = rest.search(/\n## /);
  const lines = (end < 0 ? rest : rest.slice(0, end)).split('\n').map((l) => l.trim());
  return lines.filter((l) => l && !l.startsWith('#') && !l.startsWith('Size:')).join(' ');
}

/** The card codes the plan check's refusal in the prompt asks to mark as later (none if none). */
function refusedCodes(prompt) {
  const at = prompt.indexOf(REFUSAL_KEY);
  if (at < 0) return [];
  const listed = prompt.slice(at).match(/: ([A-Z]+-\d+(?:, [A-Z]+-\d+)*)\./);
  return listed ? listed[1].split(', ') : [];
}

/** Writes one file named after the prompt and commits it, when the folder is a Git checkout. */
function commitWork(prompt) {
  const git = (...args) =>
    execFileSync('git', ['-c', 'user.name=Fake', '-c', 'user.email=fake@x.invalid', ...args], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
      stdio: ['ignore', 'ignore', 'ignore'],
      timeout: 30_000,
    });
  const bring = prompt.match(/Bring (prometheon\/session-\S+) into your branch/);
  if (bring && !prompt.includes(KEEP_CONFLICT)) {
    try {
      git('merge', '--no-commit', '--no-ff', bring[1]);
    } catch {
      // Expected when the session branch conflicts with this card; resolve below.
    }
    write('shared.txt', 'resolved\n');
  } else {
    const intShared =
      prompt.includes('Integrate the approved cards of ') &&
      prompt.match(/Integration writes shared\.txt with: ([^\n]+)/);
    const shared = intShared || prompt.match(/Write shared\.txt with: ([^\n]+)/);
    if (shared) {
      write('shared.txt', `${shared[1].trim()}\n`);
    }
    if (prompt.includes(RETEST_FAILED)) {
      write('ok.txt', 'ok\n');
    }
    for (const also of prompt.matchAll(/Also write ([a-z]+\.txt)\./g)) {
      write(also[1], `${also[1]}\n`);
    }
    const name = crypto.createHash('sha1').update(prompt).digest('hex').slice(0, 12);
    write(`work/${name}.md`, 'The card is implemented.\n');
    const readme = read('README.md');
    if (prompt.includes(DOCS_CRITERION) && !readme.includes('## How to run')) {
      write('README.md', `${readme ? `${readme.trimEnd()}\n\n` : '# Notes\n\n'}${HOW_TO_RUN}`);
    }
  }
  try {
    git('add', '-A');
    git('commit', '-q', '-m', 'Implement the card');
  } catch {
    // Not a Git checkout, or nothing to commit: the answer says what was done either way.
  }
}

/**
 * Whether QA already sent back the card of this run: the marker is in the run's own folder
 * (`.prometheon/worktrees/runs/<run>/`, the parent of every node checkout of the run, which a
 * new round's checkout does not replace); it is left there when not. Outside a run's folder QA
 * never sends back.
 */
function sentBackBefore(name = 'fake-qa-sent-back') {
  const runFolder = path.dirname(process.cwd());
  if (path.basename(path.dirname(runFolder)) !== 'runs') return true;
  const marker = path.join(runFolder, name);
  if (fs.existsSync(marker)) return true;
  fs.writeFileSync(marker, QA_FINDING, 'utf8');
  return false;
}

function isIntegrationCardPrompt(prompt) {
  return (
    prompt.includes('Verify and integrate the approved work of round ') &&
    !prompt.includes('Integration did not pass.') &&
    !prompt.includes('Integration ended without approval.')
  );
}

function integrationFollowUps(prompt) {
  return prompt
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l.startsWith(INTEGRATION_FOLLOW_UP))
    .map((l) => {
      const [title = '', brief = '', folderId = ''] = l
        .slice(INTEGRATION_FOLLOW_UP.length)
        .split('|')
        .map((p) => p.trim());
      return {
        title,
        brief,
        ...(folderId ? { folder_id: folderId } : {}),
      };
    })
    .filter((item) => item.title.length > 0);
}

function specification(revised) {
  return [
    'Size: Small',
    '# Product specification',
    '',
    'People who keep short notes can write a note, save it and find it again in their list.',
    '',
    '## Behavior',
    '- Saving a note keeps it and shows it at the top of the list.',
    ...(revised ? [`- ${MARKER}`] : []),
    '',
    '## Look and feel',
    'A calm single screen: the note being written above, the saved notes below.',
    '',
    '## Later',
    '- Sharing notes.',
    '',
  ].join('\n');
}

async function play(prompt) {
  const revised = prompt.includes(FINDING);
  if (prompt.includes(QUESTION)) {
    return ANSWER;
  }
  const adviserAt = prompt.indexOf(ADVISER_VERDICT);
  if (adviserAt >= 0) {
    const line = prompt.slice(adviserAt + ADVISER_VERDICT.length).split('\n')[0].trim();
    const [word, ...rest] = line.split('|');
    const note = rest.join('|').trim();
    return note ? `${word.trim()}\n${note}` : word.trim();
  }
  if (prompt.includes('Check the product specification (docs/product-spec.md)')) {
    const docs = [read('docs/product-spec.md'), read('docs/architecture.md')];
    return docs.every((d) => d.includes(MARKER))
      ? 'approved\nBoth documents say what the user sees when saving fails.'
      : `rejected\n${FINDING}`;
  }
  if (prompt.includes('into a plan of cards')) {
    const quote = briefProse(prompt);
    const later = refusedCodes(prompt);
    // Asked for docs, the first card adds README.md's "How to run" and the others document their
    // feature under docs/ (which this fake leaves to the criteria); here each card depends on the
    // one before it for its files.
    const docs = prompt.includes('the first card adds a section');
    const cards = [
      card('K-1', 'Save a note', 'backend', 'M', [], later.includes('K-1'), quote, docs ? DOCS_CRITERION : ''),
      card('K-2', 'Show the saved note', 'frontend', 'M', ['K-1'], later.includes('K-2'), '', docs ? FEATURE_DOCS : ''),
      card('K-3', 'Search the notes', 'backend', 'L', ['K-2'], later.includes('K-3'), '', docs ? FEATURE_DOCS : ''),
    ];
    return JSON.stringify({ cards });
  }
  if (prompt.includes('Write the product specification')) {
    const spec = specification(revised);
    write('docs/product-spec.md', spec);
    return spec;
  }
  if (prompt.includes('Design the smallest architecture')) {
    write(
      'docs/architecture.md',
      [
        '# Architecture',
        '',
        '- Notes store: keeps each note with its text and time; saving returns the note or why it failed.',
        '- Notes screen: writes a note and lists the saved ones.',
        ...(revised ? ['', MARKER] : []),
        '',
      ].join('\n'),
    );
    const lines = ['The architecture is recorded in docs/architecture.md.'];
    if (process.env.PROMETHEON_RUN_TICKET && process.env.PROMETHEON_TOOL_URL) {
      for (const peer of ['agent-pm-spec', 'agent-backend-dev']) {
        const [answered, text] = await ask(peer);
        lines.push(`${answered ? 'Answered by' : 'Refused for'} ${peer}: ${text}`);
      }
    }
    return lines.join('\n');
  }
  if (prompt.includes('You are the adversarial tester')) {
    const failed = prompt.includes(BREAKER_ONCE) && !sentBackBefore('fake-breaker-failed');
    if (failed) {
      write(BREAKER_TEST, '// Attacks the criterion: a note is saved only with text.\nthrow new Error("an empty note was saved");\n');
      commitWork(prompt);
    }
    const found = failed ? `${BREAKER_FAILED}: ${BREAKER_FINDING}` : 'Every adversarial test passed.';
    return `The adversarial tester's report\n${found}`;
  }
  if (prompt.includes('You are the QA reviewer')) {
    if (prompt.includes('Present verified card diffs')) {
      return 'approved\nReady for human review.';
    }
    if (isIntegrationCardPrompt(prompt)) {
      const followUps = integrationFollowUps(prompt);
      const rejectRoundOne =
        prompt.includes(INTEGRATION_REJECT_ROUND_ONE) &&
        prompt.includes('Verify and integrate the approved work of round 1.');
      const reject =
        prompt.includes(INTEGRATION_REJECT_ALWAYS) ||
        rejectRoundOne ||
        (prompt.includes(INTEGRATION_ASK_FIX) &&
          !prompt.includes('## Feedback from the person') &&
          !sentBackBefore());
      const finding = prompt.includes(INTEGRATION_SECRET_FINDING)
        ? `Leaked key ${['sk-', 'ant-api03-'].join('')}${'a1'.repeat(12)}`
        : INTEGRATION_FINDING;
      if (followUps.length > 0) {
        if (prompt.includes(INTEGRATION_TEXT_FOLLOW_UPS)) {
          const tail = JSON.stringify({ follow_ups: followUps });
          return reject
            ? `rejected\n${finding}\n\n${tail}`
            : `approved\nEvery integrated check holds.\n\n${tail}`;
        }
        return JSON.stringify(
          reject
            ? { approved: false, finding, follow_ups: followUps }
            : { approved: true, summary: 'Every integrated check holds.', follow_ups: followUps },
        );
      }
      return reject
        ? `rejected\n${finding}`
        : 'approved\nEvery integrated check holds.\n\nFollow-ups\n- None.';
    }
    if (prompt.includes(BREAKER_FAILED) && read(BREAKER_TEST) !== '') {
      return `rejected\n${BREAKER_FINDING}`;
    }
    if (prompt.includes(REJECT_ALWAYS) || (prompt.includes(REJECT_ONCE) && !sentBackBefore())) {
      return `rejected\n${QA_FINDING}`;
    }
    if (prompt.includes(NO_VERDICT)) {
      return 'I looked at the branch as it stands.';
    }
    return 'approved\nEvery acceptance criterion holds.\n\nFollow-ups\n- None.';
  }
  if (prompt.includes(CANNOT_BUILD)) {
    throw new Error(CANNOT_BUILD);
  }
  if (prompt.includes('Integrate the approved cards of ')) {
    if (
      prompt.includes(INTEGRATION_FINDING) ||
      prompt.includes('## Feedback from the person') ||
      prompt.includes('Bring prometheon/session-')
    ) {
      commitWork(prompt);
      return 'Fixed what broke where the approved cards meet, and the project checks pass.';
    }
    return 'All integration checks pass; nothing needed fixing.';
  }
  if (prompt.includes(ALREADY_DONE) || prompt.includes(NO_VERDICT)) {
    return "Nothing to change: an earlier card already did this card's work, so I committed nothing.";
  }
  const waitFor = prompt.match(/Build once (\S+) exists\./)?.[1];
  if (waitFor !== undefined) {
    for (let waited = 0; !fs.existsSync(waitFor) && waited < 600; waited += 1) {
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 100);
    }
  }
  commitWork(prompt);
  const reply = ['Done: the card is implemented and the project checks pass.'];
  const peer = prompt.includes(ASK_ARCHITECT) ? 'agent-architect' : prompt.includes(ASK_PM) ? 'agent-pm' : null;
  if (peer) {
    if (process.env.PROMETHEON_RUN_TICKET && process.env.PROMETHEON_TOOL_URL) {
      const [answered, text] = await ask(peer);
      reply.push(`${answered ? 'Answered by' : 'Refused for'} ${peer}: ${text}`);
    } else {
      reply.push('No consult tool granted.');
    }
  }
  return reply.join('\n');
}

function emitClaude(text) {
  const session = 'fake-standard-team';
  const usage = { input_tokens: 1200, output_tokens: 300 };
  const lines = [
    { type: 'system', subtype: 'init', session_id: session, model: 'fake-model' },
    { type: 'assistant', message: { model: 'fake-model', content: [{ type: 'text', text }] } },
    { type: 'result', subtype: 'success', is_error: false, result: text, session_id: session, usage },
  ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

function emitCodex(text) {
  const lines = [
    { type: 'thread.started', thread_id: 'fake-standard-team' },
    { type: 'turn.started' },
    { type: 'item.completed', item: { id: 'item_0', type: 'agent_message', text } },
    { type: 'turn.completed', usage: { input_tokens: 1200, output_tokens: 300 } },
  ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

async function main() {
  const args = process.argv.slice(2);
  if (args.includes('--version')) {
    process.stdout.write('fake-standard-team 1.0.0\n');
    return;
  }
  if (args[0] === 'auth' && args[1] === 'status') {
    process.stdout.write('{"loggedIn":true}\n');
    return;
  }
  if (args[0] === 'login' && args[1] === 'status') {
    process.stdout.write('Logged in\n');
    return;
  }
  if (args[0] === 'exec') {
    const at = args.indexOf('--');
    emitCodex(await play(at >= 0 ? args.slice(at + 1).join('\n') : ''));
    return;
  }
  const at = args.indexOf('--system-prompt');
  const system = at >= 0 ? (args[at + 1] ?? '') : '';
  emitClaude(await play(`${system}\n${readStdin()}`));
}

main().catch((err) => {
  process.stderr.write(`[fake-standard-team] ${err instanceof Error ? err.message : String(err)}\n`);
  process.exitCode = 1;
});
