import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { CHECK_MODE, keepAsCheck, runChecks } from './checks.mjs';
import { createKnowledgeSession } from './graphCore.mjs';
import { createMcpDispatcher } from './server.mjs';

const PLUGIN_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(PLUGIN_DIR, '..', '..');
const tempDirs: string[] = [];
const makeDir = (): string => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-checks-'))); tempDirs.push(d); return d; };
const writeFile = (root: string, rel: string, text: string): void => { const f = path.join(root, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, text, 'utf8'); };
const asRecord = (v: unknown): Record<string, unknown> => { expect(typeof v === 'object' && v !== null && !Array.isArray(v)).toBe(true); return Object.assign({}, v); };

function assertValidPluginTable(raw: unknown): { columns: string[]; rows: unknown[][] } {
  const obj = asRecord(raw);
  expect(Object.keys(obj).sort()).toEqual(['columns', 'kind', 'rows']);
  expect(obj['kind']).toBe('table');
  const [rawCols, rawRows] = [obj['columns'], obj['rows']];
  expect(Array.isArray(rawCols) && Array.isArray(rawRows)).toBe(true);
  const columns = (Array.isArray(rawCols) ? rawCols : []).map((c) => { expect(typeof c).toBe('string'); return String(c); });
  const rows = (Array.isArray(rawRows) ? rawRows : []).map((r) => {
    expect(Array.isArray(r)).toBe(true);
    const cells = Array.isArray(r) ? r : [];
    expect(cells.length).toBe(columns.length);
    return cells;
  });
  return { columns, rows };
}

function seedWorkspace(): { root: string; data: string } {
  const [root, data] = [makeDir(), makeDir()];
  writeFile(root, 'guides/Checkout FAQ.md', '# Checkout Refund FAQ\nWhen a checkout refund stalls, check [[architecture/Billing Gateway#Retries|Billing Retries]].\n');
  writeFile(root, 'architecture/Billing Gateway.md', '# Billing Gateway\n## Retries\nRetry failed charge captures 3 times with exponential backoff.\n');
  writeFile(root, 'policies/Ledger Settlement.md', '# Ledger Settlement\nSettlement batches close every 72 hours with idempotency key rotation.\n');
  writeFile(root, 'ops/Deploy Runbook.md', '# Deploy Runbook\nRun smoke migrations before promoting canary traffic.\n');
  return { root, data };
}

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

describe('model-free knowledge checks as a declared surface', () => {
  it('declares checks data_globs, actions, and project_section table surfaces with no compiled UI components', () => {
    const manifest = asRecord(JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8')));
    const contributes = asRecord(manifest['contributes']);
    expect(contributes['data_globs']).toContain('checks/*.json');
    expect(contributes['actions']).toEqual(expect.arrayContaining([
      expect.objectContaining({ id: 'keep_as_check', tool: 'keep_as_check' }),
      expect.objectContaining({ id: 'run_checks', tool: 'run_checks', arguments: [] }),
    ]));
    expect(contributes['surfaces']).toEqual(expect.arrayContaining([
      expect.objectContaining({ id: 'knowledge_checks', slot: 'project_section', view: 'table', data_file: 'checks/latest.json', actions: ['run_checks'] }),
      expect.objectContaining({ id: 'knowledge_checks_compare', slot: 'project_section', view: 'table', data_file: 'checks/compare.json', actions: ['run_checks'] }),
    ]));
    expect(fs.readFileSync(path.join(REPO_ROOT, 'packages/canvas/src/plugins/knowledge/index.ts'), 'utf8')).not.toContain('knowledge_checks');
  });

  it('builds a check from a run Knowledge path via keep_as_check and evaluates passing + failing checks without model or CLI', () => {
    const { root, data } = seedWorkspace();
    const session = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'run-alpha', settings: { note_limit: 5 } });
    session.search({ query: 'checkout refund' });
    session.open({ note: 'guides/Checkout FAQ.md' });
    session.open({ note: 'architecture/Billing Gateway.md' });

    const dispatch = createMcpDispatcher({
      PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'run-alpha',
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ note_limit: 5, token_budget: 1500 }),
    });
    const toolsText = JSON.stringify(dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })?.result);
    expect(toolsText).toContain('keep_as_check');
    expect(toolsText).toContain('run_checks');

    const kept = dispatch({
      jsonrpc: '2.0', id: 2, method: 'tools/call',
      params: { name: 'keep_as_check', arguments: { run_id: 'run-alpha', remark: 'Guards refund -> gateway hop' } },
    })?.result?.structuredContent;
    expect(kept).toMatchObject({
      ok: true,
      check: { id: 'chk_001', question: 'checkout refund', expected_notes: ['guides/Checkout FAQ.md', 'architecture/Billing Gateway.md'], remark: 'Guards refund -> gateway hop' },
    });

    expect(keepAsCheck({
      workspaceRoot: root, pluginDataDir: data,
      args: { question: 'checkout refund', expected_notes: 'guides/Checkout FAQ.md, policies/Ledger Settlement.md', remark: 'Needs settlement link' },
    }).ok).toBe(true);

    const savedChecks = asRecord(JSON.parse(fs.readFileSync(path.join(data, 'checks', 'checks.json'), 'utf8')));
    expect(savedChecks['schema_version']).toBe(1);
    expect(Array.isArray(savedChecks['checks']) ? savedChecks['checks'].length : -1).toBe(2);

    const runRes = asRecord(dispatch({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'run_checks', arguments: {} } })?.result?.structuredContent);
    expect(runRes['ok']).toBe(true);
    expect(runRes['mode']).toBe(CHECK_MODE);
    expect(runRes['summary']).toEqual({ total: 2, passed: 1, failed: 1 });
    const resList = Array.isArray(runRes['results']) ? runRes['results'].map((r) => asRecord(r)) : [];
    expect(resList[0]).toMatchObject({
      id: 'chk_001', question: 'checkout refund', found: true, missing_notes: [], mode: CHECK_MODE,
      settings: expect.objectContaining({ note_limit: 5, token_budget: 1500, ground_budget_tokens: 1500, notes_subdir: '.' }),
    });
    expect(Number(resList[0]?.['notes_used'])).toBeGreaterThanOrEqual(2);
    expect(Number(resList[0]?.['tokens_used'])).toBeGreaterThan(0);
    expect(Number(resList[0]?.['path_length'])).toBeGreaterThanOrEqual(2);
    expect(resList[1]).toMatchObject({ id: 'chk_002', found: false, missing_notes: ['policies/Ledger Settlement.md'], mode: CHECK_MODE });

    const latestTable = assertValidPluginTable(JSON.parse(fs.readFileSync(path.join(data, 'checks', 'latest.json'), 'utf8')));
    expect(latestTable.rows.map((r) => [r[0], r[2], r[3]])).toEqual([['chk_001', 'Yes', '—'], ['chk_002', 'No', 'policies/Ledger Settlement.md']]);
    const compareTable = assertValidPluginTable(JSON.parse(fs.readFileSync(path.join(data, 'checks', 'compare.json'), 'utf8')));
    expect(compareTable.rows.map((r) => [r[0], r[4]])).toEqual([['chk_001', 'baseline'], ['chk_002', 'baseline']]);
  });

  it('compares the last two runs (regression, improvement, unchanged) and is deterministic across repeated runs', () => {
    const { root, data } = seedWorkspace();
    keepAsCheck({ workspaceRoot: root, pluginDataDir: data, args: { id: 'reg', question: 'checkout refund', expected_notes: ['guides/Checkout FAQ.md', 'architecture/Billing Gateway.md'] } });
    keepAsCheck({ workspaceRoot: root, pluginDataDir: data, args: { id: 'imp', question: 'checkout refund', expected_notes: ['guides/Checkout FAQ.md', 'policies/Ledger Settlement.md'] } });
    keepAsCheck({ workspaceRoot: root, pluginDataDir: data, args: { id: 'same', question: 'canary migrations', expected_notes: ['ops/Deploy Runbook.md'] } });

    const run1 = runChecks({ workspaceRoot: root, pluginDataDir: data, settings: { note_limit: 8 } });
    expect(run1.results.map((r) => [r.id, r.found])).toEqual([['reg', true], ['imp', false], ['same', true]]);

    writeFile(root, 'guides/Checkout FAQ.md', '# Checkout Refund FAQ\nWhen a checkout refund stalls, check [[policies/Ledger Settlement]].\n');
    const run2 = runChecks({ workspaceRoot: root, pluginDataDir: data, settings: { note_limit: 8 } });
    expect(run2.results.map((r) => [r.id, r.found])).toEqual([['reg', false], ['imp', true], ['same', true]]);
    expect(run2.comparison.summary).toMatchObject({ regressions: 1, improvements: 1, unchanged: 1 });

    const compare2 = assertValidPluginTable(JSON.parse(fs.readFileSync(path.join(data, 'checks', 'compare.json'), 'utf8')));
    expect(compare2.rows.map((r) => [r[0], r[2], r[3], r[4]])).toEqual([
      ['reg', 'Found', 'Missing', 'regression'],
      ['imp', 'Missing', 'Found', 'improvement'],
      ['same', 'Found', 'Found', 'unchanged'],
    ]);

    const latestBefore = fs.readFileSync(path.join(data, 'checks', 'latest.json'), 'utf8');
    const run3 = runChecks({ workspaceRoot: root, pluginDataDir: data, settings: { note_limit: 8 } });
    expect(run3.results).toEqual(run2.results);
    expect(fs.readFileSync(path.join(data, 'checks', 'latest.json'), 'utf8')).toBe(latestBefore);

    const compare3 = assertValidPluginTable(JSON.parse(fs.readFileSync(path.join(data, 'checks', 'compare.json'), 'utf8')));
    expect(compare3.rows.map((r) => [r[0], r[4], r[5], r[6], r[7]])).toEqual([
      ['reg', 'unchanged', '0', '0', '0'],
      ['imp', 'unchanged', '0', '0', '0'],
      ['same', 'unchanged', '0', '0', '0'],
    ]);
  });

  it('refuses to overwrite corrupt checks.json or runs.json', () => {
    const { root, data } = seedWorkspace();
    const checksFile = path.join(data, 'checks', 'checks.json');
    const runsFile = path.join(data, 'checks', 'runs.json');
    writeFile(data, 'checks/checks.json', '{not-json');

    const keepRes = keepAsCheck({ workspaceRoot: root, pluginDataDir: data, args: { question: 'q', expected_notes: ['ops/Deploy Runbook.md'] } });
    expect(keepRes).toMatchObject({ ok: false, error: 'corrupt_checks' });
    expect(fs.readFileSync(checksFile, 'utf8')).toBe('{not-json');

    const runBadChecks = runChecks({ workspaceRoot: root, pluginDataDir: data });
    expect(runBadChecks).toMatchObject({ ok: false, error: 'corrupt_checks_data' });
    expect(fs.readFileSync(checksFile, 'utf8')).toBe('{not-json');

    keepAsCheck({ workspaceRoot: root, pluginDataDir: data, args: { id: 'ok', question: 'canary', expected_notes: ['ops/Deploy Runbook.md'] } });
    fs.writeFileSync(checksFile, JSON.stringify({ schema_version: 1, checks: [{ id: 'ok', question: 'canary', expected_notes: ['ops/Deploy Runbook.md'] }] }), 'utf8');
    writeFile(data, 'checks/runs.json', '{broken-runs');
    const runBadRuns = runChecks({ workspaceRoot: root, pluginDataDir: data });
    expect(runBadRuns).toMatchObject({ ok: false, error: 'corrupt_checks_data' });
    expect(fs.readFileSync(runsFile, 'utf8')).toBe('{broken-runs');
  });
});
