#!/usr/bin/env node
// A fake CLI for the test of the template "Calculator: add division test-first"
// (crates/flow-daemon/tests/code_templates_integration.rs), never a real one. It speaks the
// output protocol of `claude --print --output-format stream-json` and decides what to do ONLY
// from its arguments and prompt and the files of its working folder. No state of its own.
//
// - `CALC_ROLE tests`: writes test_division.py (8 / 2 is 4; dividing by zero raises a ValueError
//   saying it cannot divide by zero) and commits it.
// - `CALC_ROLE implement`: when calc.py has no division, adds a naive one (which still fails the
//   division-by-zero test); when it has one and its prompt names the failing
//   test_divide_by_zero, adds the check. Commits calc.py.
// - `LOG_CALLS <path>`: appends `{role, prompt}` to <path>, one JSON line a call.
// Without a role it answers `ok`.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';

function readStdin() {
  try {
    return fs.readFileSync(0, 'utf8');
  } catch {
    return '';
  }
}

function emitClaude(text) {
  const session = 'fake-calculator-team';
  const usage = { input_tokens: 10, output_tokens: 5 };
  const lines = [
    { type: 'system', subtype: 'init', session_id: session, model: 'fake-model' },
    { type: 'assistant', message: { model: 'fake-model', content: [{ type: 'text', text }] } },
    { type: 'result', subtype: 'success', is_error: false, result: text, session_id: session, usage },
  ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

function commit(message) {
  const git = (...args) =>
    execFileSync('git', ['-c', 'user.name=Fake', '-c', 'user.email=fake@x.invalid', ...args], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
      stdio: ['ignore', 'ignore', 'ignore'],
      timeout: 30_000,
    });
  git('add', '-A');
  git('commit', '-q', '-m', message);
}

const TESTS = `import unittest

from calc import calculate


class DivisionTest(unittest.TestCase):
    def test_divide(self):
        self.assertEqual(calculate(8, "/", 2), 4)

    def test_divide_by_zero(self):
        with self.assertRaisesRegex(ValueError, "cannot divide by zero"):
            calculate(1, "/", 0)
`;

const RAISE = '    raise ValueError(f"unknown operator: {op}")';
const DIVIDE = '    if op == "/":\n';

function implement(prompt) {
  const calc = fs.readFileSync('calc.py', 'utf8');
  if (!calc.includes(DIVIDE)) {
    fs.writeFileSync('calc.py', calc.replace(RAISE, `${DIVIDE}        return a / b\n${RAISE}`));
    commit('Divide');
    return 'Added division to calc.py.';
  }
  if (prompt.includes('test_divide_by_zero') && !calc.includes('cannot divide by zero')) {
    const check = '        if b == 0:\n            raise ValueError("cannot divide by zero")\n';
    fs.writeFileSync('calc.py', calc.replace(DIVIDE, `${DIVIDE}${check}`));
    commit('Refuse dividing by zero');
    return 'calc.py refuses to divide by zero.';
  }
  return 'Nothing left to change.';
}

function main() {
  const args = process.argv.slice(2);
  if (args.includes('--version')) {
    process.stdout.write('fake-calculator-team 1.0.0\n');
    return;
  }
  const prompt = `${args.join('\n')}\n${readStdin()}`;
  const role = prompt.match(/CALC_ROLE (\w+)/)?.[1];
  const log = prompt.match(/LOG_CALLS (\S+)/)?.[1];
  if (log) fs.appendFileSync(log, `${JSON.stringify({ role: role ?? null, prompt })}\n`);
  if (role === 'tests') {
    fs.writeFileSync('test_division.py', TESTS);
    commit('Division tests');
    emitClaude('Wrote test_division.py.');
  } else if (role === 'implement') {
    emitClaude(implement(prompt));
  } else {
    emitClaude('ok');
  }
}

main();
