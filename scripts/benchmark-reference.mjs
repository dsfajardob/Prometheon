#!/usr/bin/env node
// Opt-in reference benchmark (QUALITY-03). It starts a real run of the reference flow on the
// person's own CLIs, so it can cost money: it refuses to run without --authorized and is never
// run by tests or CI. The case (target flow, appetite, baseline cost, baseline screenshots) is
// read from tests/benchmarks/reference-case.json, which holds no credentials: the CLIs use the
// person's own sign-in.
//
// usage:
//   node scripts/benchmark-reference.mjs --authorized --daemon http://127.0.0.1:<port> \
//     --workspace <project folder> [--screenshots <dir>] [--case <file>] [--out <report.html>]
//
// The run passes when it succeeds, takes at most 1.5x the appetite and costs under a third of
// the baseline. The report shows the baseline screenshots beside the new ones, paired by name.
// Exit status: 0 pass, 1 fail, 2 refused or wrong arguments.
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const TIME_RATIO = 1.5;
export const COST_RATIO = 1 / 3;
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const CASE_FIELDS = new Set([
  'schema_version',
  'description',
  'target_flow',
  'appetite_minutes',
  'baseline_cost_usd',
  'baseline_screenshot_dir',
]);
const FINAL = new Set(['Succeeded', 'Failed', 'Cancelled', 'Interrupted']);
const IMAGE = /\.(png|jpe?g|webp|gif|svg)$/i;
const POLL_MS = 5000;

export function parseArgs(argv) {
  const args = { authorized: false, casePath: path.join(ROOT, 'tests/benchmarks/reference-case.json') };
  const names = { '--daemon': 'daemon', '--workspace': 'workspace', '--screenshots': 'candidateDir', '--case': 'casePath', '--out': 'out' };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === '--authorized') {
      args.authorized = true;
    } else if (flag !== undefined && flag in names && argv[i + 1] !== undefined) {
      args[names[flag]] = argv[i + 1];
      i += 1;
    } else {
      throw new Error(`unknown or incomplete argument: ${flag}`);
    }
  }
  return args;
}

/** The case file, checked; any field not listed is refused, so nothing else (a key) is kept. */
export function validateCase(value) {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error('case: not an object');
  const extra = Object.keys(value).filter((key) => !CASE_FIELDS.has(key));
  if (extra.length > 0) throw new Error(`case: unknown fields ${extra.join(', ')}`);
  if (value.schema_version !== 1) throw new Error('case: schema_version must be 1');
  if (typeof value.target_flow !== 'string' || !/^[A-Za-z0-9_-]+$/.test(value.target_flow)) {
    throw new Error('case: target_flow must be a flow id');
  }
  for (const key of ['appetite_minutes', 'baseline_cost_usd']) {
    if (typeof value[key] !== 'number' || !(value[key] > 0)) throw new Error(`case: ${key} must be above 0`);
  }
  if (typeof value.baseline_screenshot_dir !== 'string') throw new Error('case: baseline_screenshot_dir must be a path');
  return value;
}

/** The run's cost: the sum of its invocations' reported costs, or null when any is unreported. */
export function runCostUsd(invocations) {
  if (invocations.length === 0) return null;
  let total = 0;
  for (const invocation of invocations) {
    if (typeof invocation.cost_usd !== 'number') return null;
    total += invocation.cost_usd;
  }
  return total;
}

/** Pure scoring: at most 1.5x the appetite, strictly under a third of the baseline cost. */
export function scoreRun(measured, refCase) {
  const timeLimit = refCase.appetite_minutes * TIME_RATIO;
  const costLimit = refCase.baseline_cost_usd * COST_RATIO;
  const succeeded = measured.status === 'Succeeded';
  const timeOk = measured.elapsedMinutes !== null && measured.elapsedMinutes <= timeLimit;
  const costOk = measured.costUsd !== null && measured.costUsd < costLimit;
  return { succeeded, timeOk, costOk, timeLimit, costLimit, pass: succeeded && timeOk && costOk };
}

/** Every screenshot name of either side, sorted, with the sides that have it. */
export function pairScreenshots(baselineNames, candidateNames) {
  const candidates = new Set(candidateNames);
  const baselines = new Set(baselineNames);
  return [...new Set([...baselineNames, ...candidateNames])]
    .toSorted((a, b) => (a < b ? -1 : a > b ? 1 : 0))
    .map((name) => ({ name, baseline: baselines.has(name), candidate: candidates.has(name) }));
}

const esc = (text) => String(text).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const cell = (dir, name, present) =>
  present && dir ? `<td><img src="${esc(pathToFileURL(path.join(dir, name)).href)}" alt="${esc(name)}"></td>` : '<td>missing</td>';
const verdict = (ok) => (ok ? 'pass' : 'FAIL');

export function renderReport({ refCase, runId, measured, score, pairs, baselineDir, candidateDir }) {
  const cost = measured.costUsd === null ? 'not reported' : `$${measured.costUsd.toFixed(2)}`;
  const time = measured.elapsedMinutes === null ? 'unknown' : `${measured.elapsedMinutes.toFixed(1)} min`;
  const rows = pairs
    .map((pair) => `<tr><th>${esc(pair.name)}</th>${cell(baselineDir, pair.name, pair.baseline)}${cell(candidateDir, pair.name, pair.candidate)}</tr>`)
    .join('\n');
  return `<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Reference benchmark: ${esc(refCase.target_flow)}</title>
<style>body{font:14px system-ui,sans-serif;margin:24px}table{border-collapse:collapse}td,th{border:1px solid;padding:6px;vertical-align:top}img{max-width:560px}</style>
</head><body>
<h1>Reference benchmark: ${esc(refCase.target_flow)} — ${score.pass ? 'PASS' : 'FAIL'}</h1>
<table>
<tr><th>Run</th><td>${esc(runId)} (${esc(measured.status)})</td><td>${verdict(score.succeeded)}</td></tr>
<tr><th>Time</th><td>${esc(time)} (limit ${score.timeLimit.toFixed(1)} min = ${TIME_RATIO}x appetite)</td><td>${verdict(score.timeOk)}</td></tr>
<tr><th>Cost</th><td>${esc(cost)} (under $${score.costLimit.toFixed(2)} = 1/3 of baseline)</td><td>${verdict(score.costOk)}</td></tr>
</table>
<h2>Screenshots</h2>
${pairs.length === 0 ? '<p>No screenshots on either side.</p>' : `<table><tr><th>Name</th><th>Baseline</th><th>This run</th></tr>\n${rows}\n</table>`}
</body></html>
`;
}

/** One daemon call. Every request carries the daemon's own Origin: the daemon refuses a
 *  state-changing request without one, and Node's fetch sends none by itself. */
async function api(daemon, route, init) {
  const headers = { ...init?.headers, origin: new URL(daemon).origin };
  const response = await fetch(new URL(route, daemon), { ...init, headers });
  if (!response.ok) throw new Error(`${init?.method ?? 'GET'} ${route}: ${response.status} ${await response.text()}`);
  return response.json();
}

async function imageNames(dir) {
  if (!dir) return [];
  try {
    return (await readdir(dir)).filter((name) => IMAGE.test(name));
  } catch {
    return [];
  }
}

async function main(argv) {
  // Refused before anything else is read, parsed or contacted.
  if (!argv.includes('--authorized')) {
    process.stderr.write('Refused: this benchmark runs real CLIs and may cost money. Pass --authorized to run it.\n');
    return 2;
  }
  const args = parseArgs(argv);
  if (!args.daemon || !args.workspace) {
    process.stderr.write('usage: benchmark-reference.mjs --authorized --daemon <url> --workspace <dir> [--screenshots <dir>] [--case <file>] [--out <file>]\n');
    return 2;
  }
  const refCase = validateCase(JSON.parse(await readFile(args.casePath, 'utf8')));
  const workspace = path.resolve(args.workspace);
  const flow = encodeURIComponent(refCase.target_flow);
  const started = await api(args.daemon, `/api/flows/${flow}/runs`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ workspace_root: workspace }),
  });
  const runId = started.run_id;
  const deadline = Date.now() + refCase.appetite_minutes * TIME_RATIO * 60_000;
  let details = await api(args.daemon, `/api/runs/${runId}`);
  let cancelled = false;
  while (!FINAL.has(details.summary.status)) {
    if (!cancelled && Date.now() > deadline) {
      cancelled = true;
      await api(args.daemon, `/api/runs/${runId}/cancel`, { method: 'POST' });
      process.stderr.write('Past 1.5x the appetite: the run was cancelled.\n');
    }
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
    details = await api(args.daemon, `/api/runs/${runId}`);
  }
  const { summary } = details;
  const invocations = await api(args.daemon, `/api/runs/${runId}/invocations`);
  const measured = {
    status: summary.status,
    elapsedMinutes: summary.finished_at_ms ? (summary.finished_at_ms - summary.started_at_ms) / 60_000 : null,
    costUsd: runCostUsd(invocations),
  };
  const score = scoreRun(measured, refCase);
  const baselineDir = path.resolve(ROOT, refCase.baseline_screenshot_dir);
  const candidateDir = args.candidateDir ? path.resolve(args.candidateDir) : undefined;
  const pairs = pairScreenshots(await imageNames(baselineDir), await imageNames(candidateDir));
  const out = path.resolve(args.out ?? path.join(workspace, '.prometheon', 'benchmark', `report-${runId}.html`));
  await mkdir(path.dirname(out), { recursive: true });
  await writeFile(out, renderReport({ refCase, runId, measured, score, pairs, baselineDir, candidateDir }));
  process.stdout.write(`${score.pass ? 'PASS' : 'FAIL'}: report at ${out}\n`);
  return score.pass ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
      process.exit(2);
    },
  );
}
