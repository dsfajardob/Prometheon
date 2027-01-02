#!/usr/bin/env node
// A fake CLI for the example sessions (crates/flow-daemon/tests/examples_run_integration.rs),
// never a real one. One script stands in for `claude` and `agy`: FAKE_CLI (set by the test's
// shim) says which, and it answers in that CLI's own output. FLOW_NODE_ID names the node that
// runs (a later conversation turn `<node>__turn<N>` counts as its node); `plan.json` in FAKE_REC
// maps node ids to roles (`roles`) and holds the test's switches. It decides from its prompt, its
// working folder and plan.json only, and logs every call to FAKE_REC/calls.jsonl as
// `{node, role, cli, cwd, prompt}`.
//
// - `notes` (release-notes): writes RELEASE_NOTES.md, one line per short hash in its prompt, and
//   leaves the last one out unless its prompt holds the person's feedback. Commits nothing (the
//   shipped writer has no shell).
// - `pm` (converter-board): answers the three converter cards of its brief as one JSON object.
// - `dev` (converter-board): writes units/<name>.py and tests/test_<name>.py for the converter
//   its card names, following units/length.py, and commits them.
// - `qa`: `approved`, with a line of evidence.
// - `writer` (plain-words, agy): rewrites README.md in plain words but keeps the word `seamless`;
//   once its prompt quotes the editor's line about it, drops it too. Commits nothing (agy cannot).
// - `editor` (plain-words): reads README.md and answers `AGREED` when no listed word is left,
//   else the list of what to change. Edits nothing.
// - `director` (picture-page): asks the person which look, through the run's `ask_user` tool,
//   and stops; once its prompt holds the answer, answers the look as one JSON object.
// - `painter` (picture-page, agy): writes the three pictures of brief.md into assets/ as tiny
//   PNGs.
// - `builder` (picture-page): writes index.html and styles.css; until its prompt holds the
//   check's `unused_count` it leaves the last picture off the page. Commits them.
// - `modeller` (blender-scene): writes scene.py, of primitives and marked with its take, without
//   a lamp, and with one once its prompt holds the critic's `add a lamp`. Commits it.
// - `critic` (blender-scene, agy): cannot see pictures, so it reads scene.py: a progress note,
//   then `rejected` and `- add a lamp` while there is no lamp (always, with plan.critic
//   "always_reject"), else a note and `approved`.
// - `namer` (pokemon-team): answers `{"names": [...]}` with plan.names (none by default), so the
//   fetch program asks the PokeAPI for nothing: a test never reaches the network.
// - `presenter` (pokemon-team): writes pokemon-team-summary.md and commits nothing (the shipped
//   writer has no shell).
// Without a role it answers `Done.`
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const cli = process.env.FAKE_CLI === 'agy' ? 'agy' : 'claude';
const rec = process.env.FAKE_REC ?? '';
const args = process.argv.slice(2);
if (args.includes('--version')) {
  process.stdout.write(`${cli} 9.9.9-fake\n`);
  process.exit(0);
}

const read = (file) => {
  try {
    return fs.readFileSync(file, 'utf8');
  } catch {
    return '';
  }
};
// `claude` takes its prompt on stdin; `agy` in `--prompt=` and its stdin is never read.
const prompt = `${args.join('\n')}\n${cli === 'claude' ? read(0) : ''}`;
const node = (process.env.FLOW_NODE_ID ?? '').replace(/__turn\d+$/, '');
const plan = JSON.parse(read(path.join(rec, 'plan.json')) || '{}');
const role = plan.roles?.[node] ?? null;

function put(rel, content) {
  fs.mkdirSync(path.dirname(rel) || '.', { recursive: true });
  fs.writeFileSync(rel, content);
  return rel;
}

function commit(message) {
  const git = (...rest) =>
    execFileSync('git', ['-c', 'user.name=Fake', '-c', 'user.email=fake@example.invalid', ...rest], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
      stdio: ['ignore', 'ignore', 'ignore'],
      timeout: 30_000,
    });
  git('add', '-A');
  git('commit', '-q', '-m', message);
}

function notes() {
  const hashes = [...new Set([...prompt.matchAll(/"hash":\s*"([0-9a-f]{4,40})"/g)].map((m) => m[1]))];
  const kept = prompt.includes('Feedback from the person') ? hashes : hashes.slice(0, -1);
  const lines = kept.map((h) => `- A change. [${h}]`);
  put('RELEASE_NOTES.md', `# Release notes\n\nThe last ${hashes.length} commits.\n\n## Other\n\n${lines.join('\n')}\n`);
  return `Wrote RELEASE_NOTES.md with ${kept.length} lines.`;
}

// The three converters of converter-board's brief: each pair and its function of `v`.
const CONVERTERS = {
  temperature: [['c', 'f', 'v * 9 / 5 + 32', 100, 212], ['f', 'c', '(v - 32) * 5 / 9', 212, 100]],
  weight: [['kg', 'lb', 'v / 0.45359237', 1, 2.2046], ['lb', 'kg', 'v * 0.45359237', 10, 4.5359]],
  volume: [['l', 'gal', 'v / 3.785411784', 10, 2.6417], ['gal', 'l', 'v * 3.785411784', 1, 3.7854]],
};

function pm() {
  const cards = Object.entries(CONVERTERS).map(([name, pairs], i) => ({
    code: `K-${i + 1}`,
    title: `${name[0].toUpperCase()}${name.slice(1)} converter`,
    brief: `Add units/${name}.py and tests/test_${name}.py for ${pairs[0][0]} and ${pairs[0][1]}, like units/length.py and tests/test_length.py.`,
    acceptance_criteria: 'Both directions convert right to two decimals; the test command passes; no other file changes.',
    size: 'S',
    tags: ['backend'],
    depends_on_codes: [],
  }));
  return JSON.stringify({ cards });
}

function dev() {
  const card = prompt.slice(Math.max(0, prompt.indexOf('## Card')));
  const name = [...card.matchAll(/units\/(\w+)\.py/g)].map((m) => m[1]).find((n) => n in CONVERTERS);
  if (!name) return 'This card names no converter I know.';
  const pairs = CONVERTERS[name];
  const rows = pairs.map(([a, b, f]) => `    ("${a}", "${b}"): lambda v: ${f},`).join('\n');
  put(`units/${name}.py`, `"""${name}: ${pairs[0][0]} and ${pairs[0][1]}."""\n\nCONVERSIONS = {\n${rows}\n}\n`);
  const tests = pairs
    .map(([a, b, , v, want]) => `    def test_${a}_to_${b}(self):\n        self.assertAlmostEqual(convert(${v}, "${a}", "${b}"), ${want}, places=2)\n`)
    .join('\n');
  put(`tests/test_${name}.py`, `import unittest\n\nfrom convert import convert\n\n\nclass ${name}Test(unittest.TestCase):\n${tests}`);
  commit(`Add the ${name} converter`);
  return `Added units/${name}.py and tests/test_${name}.py and committed them.`;
}

const PLAIN = `# Synergy Notes

A small to-do list for the terminal. It keeps your notes in a plain text file, notes.txt, in
the folder you run it in. It needs only Python 3: no account, no cloud, nothing to install.

## Try it

\`\`\`sh
python3 notes.py add "buy milk"
python3 notes.py list
python3 notes.py done 1
\`\`\`

The first command adds a note, the second lists your notes with their numbers, and the third
marks note 1 as done.`;

function writer() {
  if (/remove "seamless"/.test(prompt)) {
    put('README.md', `${PLAIN}\n`);
    return 'Removed "seamless", as the editor asked.';
  }
  put('README.md', `${PLAIN} It is a seamless way to keep track.\n`);
  return 'Rewrote README.md in plain words.';
}

function editor() {
  if (/seamless/i.test(read('README.md'))) {
    return 'Change this:\n- remove "seamless": count_words.py printed "Buzzwords left: seamless."';
  }
  return 'AGREED\ncount_words.py prints problems 0 and the text reads plainly.';
}

const LOOKS = ['Warm and cosy', 'Bold and bright', 'Quiet and minimal'];

async function director() {
  const answered = prompt.indexOf('## Answers to your questions');
  if (answered >= 0) {
    const look = LOOKS.find((l) => prompt.slice(answered).includes(l)) ?? LOOKS[0];
    const pictures = ['hero', 'drink', 'place'].map((name) => ({ name, shows: `The ${name} of Comet Café, ${look.toLowerCase()}.` }));
    return JSON.stringify({ look, palette: ['#2b1d14', '#f2c66d', '#8a5a44', '#fdf6ec'], tagline: 'Coffee for night owls', pictures });
  }
  const questions = [
    { question: 'Which look should the page have?', why: 'The pictures and the page follow it.', choices: LOOKS, default_answer: LOOKS[0] },
  ];
  const res = await fetch(process.env.PROMETHEON_TOOL_URL ?? '', {
    method: 'POST',
    headers: { 'content-type': 'application/json', authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET ?? ''}` },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'ask_user', arguments: { questions } } }),
  });
  return `I asked the person which look to take (HTTP ${res.status}).`;
}

const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

function painter() {
  const made = ['hero', 'drink', 'place'].map((name) => put(`assets/${name}.png`, PNG));
  return `Painted the three pictures and copied them into assets/:\n${made.join('\n')}`;
}

function builder() {
  const pictures = fs.readdirSync('assets').filter((f) => /\.(png|jpe?g|webp)$/.test(f)).sort();
  const shown = prompt.includes('unused_count') ? pictures : pictures.slice(0, -1);
  const imgs = shown.map((f) => `  <img src="assets/${f}" alt="${f.replace(/\..*$/, '')} of Comet Café">`).join('\n');
  put('index.html', `<!DOCTYPE html>\n<html>\n<head>\n  <link rel="stylesheet" href="styles.css">\n</head>\n<body>\n  <h1>Comet Café</h1>\n${imgs}\n</body>\n</html>\n`);
  put('styles.css', 'body { font-family: serif; }\n');
  commit('The page');
  return `Built index.html with ${shown.length} pictures.`;
}

function modeller() {
  const lamp = /add a lamp/.test(prompt);
  const take = read(path.join(rec, 'calls.jsonl')).split('\n').filter((l) => l.includes('"role":"modeller"')).length + 1;
  const lines = [
    '# Blender 9.9.9',
    `# Take ${take}`,
    'import bpy',
    'bpy.ops.mesh.primitive_plane_add(size=12)',
    'bpy.ops.mesh.primitive_cube_add(location=(0, 0, 0.75))  # Desk',
    'bpy.ops.mesh.primitive_cylinder_add(location=(0.4, 0, 1.6))  # Mug',
    'bpy.ops.mesh.primitive_cone_add(location=(-0.5, 0, 1.7))  # Plant',
  ];
  if (lamp) lines.push('bpy.ops.mesh.primitive_uv_sphere_add(location=(0, 0.4, 2.2))  # Desk lamp');
  put('scene.py', `${lines.join('\n')}\n`);
  commit(lamp ? 'Add a desk lamp' : 'A desk with a mug and a plant');
  return lamp ? 'Added a desk lamp, as the critic asked.' : 'Wrote scene.py: a desk, a mug and a plant.';
}

function critic() {
  const lamp = /lamp/i.test(read('scene.py'));
  if (lamp && plan.critic !== 'always_reject') {
    return 'Opening render.png to look at the picture.\napproved\nI see: a low-poly desk with a lamp, a mug and a plant.';
  }
  return 'Opening render.png to look at the picture.\nrejected\nI see: a desk with a mug and a plant, and no lamp.\n- add a lamp';
}

function presenter() {
  put('pokemon-team-summary.md', '# The team\n\nAs pokemon-team.md lists it.\n');
  return 'Presented the team in pokemon-team-summary.md.';
}

async function answer() {
  switch (role) {
    case 'notes':
      return notes();
    case 'pm':
      return pm();
    case 'dev':
      return dev();
    case 'qa':
      return 'approved\nThe tests pass and both directions convert.';
    case 'writer':
      return writer();
    case 'editor':
      return editor();
    case 'director':
      return director();
    case 'painter':
      return painter();
    case 'builder':
      return builder();
    case 'modeller':
      return modeller();
    case 'critic':
      return critic();
    case 'namer':
      return JSON.stringify({ names: plan.names ?? [] });
    case 'presenter':
      return presenter();
    default:
      return 'Done.';
  }
}

function emit(text) {
  const usage = { input_tokens: 100, output_tokens: 20 };
  const lines =
    cli === 'agy'
      ? [{ event: 'result', result: { conversation_id: 'fake-example', status: 'SUCCESS', response: text, usage } }]
      : [
          { type: 'system', subtype: 'init', session_id: 'fake-example', model: 'fake-model' },
          { type: 'assistant', message: { model: 'fake-model', content: [{ type: 'text', text }] } },
          { type: 'result', subtype: 'success', is_error: false, result: text, session_id: 'fake-example', usage },
        ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

let text;
try {
  text = await answer();
} catch (err) {
  // A crash is the test's to read: it lands in FAKE_REC/errors.log and the run fails.
  const detail = err instanceof Error ? (err.stack ?? err.message) : String(err);
  if (rec) fs.appendFileSync(path.join(rec, 'errors.log'), `${node} (${String(role)}): ${detail}\n`);
  process.stderr.write(`${detail}\n`);
  process.exit(1);
}
const call = { node, role, cli, cwd: process.cwd(), prompt };
if (rec) fs.appendFileSync(path.join(rec, 'calls.jsonl'), `${JSON.stringify(call)}\n`);
emit(text);
