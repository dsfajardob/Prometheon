// Offline checks of the reference benchmark: its refusal, its scoring on made-up numbers, and
// its run path against a stub daemon on 127.0.0.1:0 that answers canned JSON. It never runs a
// CLI or a real daemon. Run: node --test scripts/benchmark-reference.test.mjs
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { pairScreenshots, renderReport, runCostUsd, scoreRun, validateCase } from './benchmark-reference.mjs';

const script = fileURLToPath(new URL('./benchmark-reference.mjs', import.meta.url));
const shippedCase = JSON.parse(readFileSync(new URL('../tests/benchmarks/reference-case.json', import.meta.url), 'utf8'));
const refCase = { ...shippedCase, appetite_minutes: 60, baseline_cost_usd: 3 };
const reEscape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

void test('refuses to run without --authorized, before reading or contacting anything', () => {
  for (const args of [[], ['--daemon', 'http://127.0.0.1:9', '--workspace', '/nonexistent'], ['--bogus']]) {
    const result = spawnSync(process.execPath, [script, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 10_000 });
    assert.equal(result.status, 2, `args ${args.join(' ')}`);
    assert.match(result.stderr, /--authorized/);
    assert.equal(result.stdout, '');
  }
});

void test('scores at most 1.5x appetite and strictly under a third of the baseline cost', () => {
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

void test('a run costs the sum of its invocations, unknown when any is unreported', () => {
  assert.equal(runCostUsd([{ cost_usd: 0.25 }, { cost_usd: 0.5 }]), 0.75);
  assert.equal(runCostUsd([{ cost_usd: 0.25 }, {}]), null);
  assert.equal(runCostUsd([]), null);
});

void test('the case file holds only the known fields', () => {
  assert.equal(validateCase(shippedCase).target_flow, shippedCase.target_flow);
  assert.throws(() => validateCase({ ...shippedCase, api_key: 'x' }), /unknown fields api_key/);
  assert.throws(() => validateCase({ ...shippedCase, baseline_cost_usd: 0 }), /baseline_cost_usd/);
});

void test('the report puts each baseline screenshot beside the new one of the same name', () => {
  const pairs = pairScreenshots(['home.png', 'board.png'], ['home.png', 'new.png']);
  assert.deepEqual(pairs.map((p) => [p.name, p.baseline, p.candidate]), [
    ['board.png', true, false],
    ['home.png', true, true],
    ['new.png', false, true],
  ]);
  const measured = { status: 'Succeeded', elapsedMinutes: 45, costUsd: 0.5 };
  const html = renderReport({ refCase, runId: 'r1', measured, score: scoreRun(measured, refCase), pairs, baselineDir: '/b', candidateDir: '/c' });
  assert.match(html, /PASS/);
  // Built as the script builds them, so the expected links hold on Windows drives too.
  const href = (dir) => reEscape(pathToFileURL(path.join(dir, 'home.png')).href);
  assert.match(html, new RegExp(`<tr><th>home\\.png</th><td><img src="${href('/b')}"[^>]*></td><td><img src="${href('/c')}"`));
  assert.match(html, /<tr><th>board\.png<\/th><td><img[^>]*><\/td><td>missing<\/td>/);
});

/** A stub daemon: like the real one, it refuses a POST without the daemon's own Origin (403);
 *  otherwise it starts run r1, reports it finished and lists one costed invocation. */
function stubDaemon(seen) {
  return createServer((req, res) => {
    const origin = req.headers.origin;
    seen.push(`${req.method} ${req.url} ${origin ?? '-'}`);
    const own = `http://127.0.0.1:${req.socket.localPort}`;
    const reply = (status, body) => {
      res.writeHead(status, { 'content-type': 'application/json' });
      res.end(JSON.stringify(body));
    };
    if ((req.method !== 'GET' && origin === undefined) || (origin !== undefined && origin !== own)) {
      return reply(403, { code: 'ORIGIN_FORBIDDEN', message: 'State-changing requests require an allowed Origin header' });
    }
    if (req.method === 'POST' && req.url === `/api/flows/${refCase.target_flow}/runs`) return reply(202, { run_id: 'r1' });
    if (req.url === '/api/runs/r1') return reply(200, { summary: { status: 'Succeeded', started_at_ms: 0, finished_at_ms: 600_000 } });
    if (req.url === '/api/runs/r1/invocations') return reply(200, [{ cost_usd: 0.25 }]);
    return reply(404, {});
  });
}

void test('an authorized run sends the daemon its own Origin and reports the scored run', async () => {
  const seen = [];
  const server = stubDaemon(seen);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const dir = mkdtempSync(path.join(tmpdir(), 'benchmark-test-'));
  try {
    const daemon = `http://127.0.0.1:${server.address().port}`;
    const casePath = path.join(dir, 'case.json');
    writeFileSync(casePath, JSON.stringify(refCase));
    const out = path.join(dir, 'report.html');
    const args = [script, '--authorized', '--daemon', daemon, '--workspace', dir, '--case', casePath, '--out', out];
    const child = spawn(process.execPath, args, { stdio: ['ignore', 'pipe', 'pipe'], timeout: 20_000 });
    let output = '';
    child.stdout.on('data', (chunk) => (output += chunk));
    child.stderr.on('data', (chunk) => (output += chunk));
    const code = await new Promise((resolve) => child.on('close', resolve));
    assert.equal(code, 0, output);
    assert.match(output, /^PASS: report at /);
    assert.ok(seen.length >= 3, seen.join('\n'));
    assert.ok(seen.every((line) => line.endsWith(` ${daemon}`)), seen.join('\n'));
    assert.match(readFileSync(out, 'utf8'), /r1 \(Succeeded\)/);
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
