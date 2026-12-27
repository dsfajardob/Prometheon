// Offline checks of the reference benchmark: its refusal and its scoring, on made-up numbers.
// It never runs a CLI or contacts a daemon. Run: node --test scripts/benchmark-reference.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { pairScreenshots, renderReport, runCostUsd, scoreRun, validateCase } from './benchmark-reference.mjs';

const script = fileURLToPath(new URL('./benchmark-reference.mjs', import.meta.url));
const shippedCase = JSON.parse(readFileSync(new URL('../tests/benchmarks/reference-case.json', import.meta.url), 'utf8'));
const refCase = { ...shippedCase, appetite_minutes: 60, baseline_cost_usd: 3 };

test('refuses to run without --authorized, before reading or contacting anything', () => {
  for (const args of [[], ['--daemon', 'http://127.0.0.1:9', '--workspace', '/nonexistent'], ['--bogus']]) {
    const result = spawnSync(process.execPath, [script, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 10_000 });
    assert.equal(result.status, 2, `args ${args.join(' ')}`);
    assert.match(result.stderr, /--authorized/);
    assert.equal(result.stdout, '');
  }
});

test('scores at most 1.5x appetite and strictly under a third of the baseline cost', () => {
  const cases = [
    // [status, elapsed minutes, cost, timeOk, costOk, pass]
    ['Succeeded', 60, 0.5, true, true, true],
    ['Succeeded', 90, 0.99, true, true, true],
    ['Succeeded', 90.1, 0.5, false, true, false],
    ['Succeeded', 30, 1, true, false, false],
    ['Succeeded', 30, null, true, false, false],
    ['Succeeded', null, 0.5, false, true, false],
    ['Failed', 30, 0.5, true, true, false],
  ];
  for (const [status, elapsedMinutes, costUsd, timeOk, costOk, pass] of cases) {
    const score = scoreRun({ status, elapsedMinutes, costUsd }, refCase);
    assert.deepEqual([score.timeOk, score.costOk, score.pass], [timeOk, costOk, pass], `${status} ${elapsedMinutes} ${costUsd}`);
  }
});

test('a run costs the sum of its invocations, unknown when any is unreported', () => {
  assert.equal(runCostUsd([{ cost_usd: 0.25 }, { cost_usd: 0.5 }]), 0.75);
  assert.equal(runCostUsd([{ cost_usd: 0.25 }, {}]), null);
  assert.equal(runCostUsd([]), null);
});

test('the case file holds only the known fields', () => {
  assert.equal(validateCase(shippedCase).target_flow, shippedCase.target_flow);
  assert.throws(() => validateCase({ ...shippedCase, api_key: 'x' }), /unknown fields api_key/);
  assert.throws(() => validateCase({ ...shippedCase, baseline_cost_usd: 0 }), /baseline_cost_usd/);
});

test('the report puts each baseline screenshot beside the new one of the same name', () => {
  const pairs = pairScreenshots(['home.png', 'board.png'], ['home.png', 'new.png']);
  assert.deepEqual(pairs.map((p) => [p.name, p.baseline, p.candidate]), [
    ['board.png', true, false],
    ['home.png', true, true],
    ['new.png', false, true],
  ]);
  const measured = { status: 'Succeeded', elapsedMinutes: 45, costUsd: 0.5 };
  const html = renderReport({ refCase, runId: 'r1', measured, score: scoreRun(measured, refCase), pairs, baselineDir: '/b', candidateDir: '/c' });
  assert.match(html, /PASS/);
  assert.match(html, /<tr><th>home\.png<\/th><td><img src="file:\/\/\/b\/home\.png"[^>]*><\/td><td><img src="file:\/\/\/c\/home\.png"/);
  assert.match(html, /<tr><th>board\.png<\/th><td><img[^>]*><\/td><td>missing<\/td>/);
});
