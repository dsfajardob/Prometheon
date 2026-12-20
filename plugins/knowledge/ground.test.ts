import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { DEFAULT_GROUND_BUDGET_TOKENS, groundKnowledge } from './ground.mjs';
import { estimateTokens } from './ranking.mjs';
import { createMcpDispatcher } from './server.mjs';

const PLUGIN_DIR = path.dirname(fileURLToPath(import.meta.url));
const tempDirs: string[] = [];
const makeDir = (): string => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-ground-'))); tempDirs.push(d); return d; };
const write = (root: string, rel: string, text: string, mtimeMs?: number): void => {
  const full = path.join(root, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, text, 'utf8');
  if (mtimeMs != null) fs.utimesSync(full, mtimeMs / 1000, mtimeMs / 1000);
};

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

function seedWorkspace(): { root: string; data: string } {
  const [root, data, oldTime, newTime] = [makeDir(), makeDir(), Date.now() - 120_000, Date.now() - 5_000];
  write(root, 'src/retry.ts', 'export const MAX_RETRIES = 5;\n', newTime);
  write(root, 'guides/Checkout FAQ.md', [
    '# Checkout Refund FAQ',
    'Refund window is 30 days for standard checkout orders.',
    'For retry behavior see [[architecture/Billing Gateway#Retries|Billing Retries]] and [[policies/Ledger Settlement]].',
  ].join('\n'), oldTime);
  write(root, 'architecture/Billing Gateway.md', [
    '# Billing Gateway',
    'Handles charge capture via `src/retry.ts`.',
    '## Retries',
    'Retry failed captures 3 times with exponential backoff.',
    '## Metrics',
    'Exports latency histograms and error counters.',
  ].join('\n'), oldTime);
  write(root, 'policies/Ledger Settlement.md', [
    '# Ledger Settlement',
    'Settlement batches close every 72 hours with idempotency key rotation.',
    '## Exceptions',
    'Manual overrides require dual approval from finance.',
  ].join('\n'), oldTime);
  write(root, 'unrelated/Garden.md', '# Garden Notes\nWater tomatoes twice a week in summer.\n', oldTime);
  return { root, data };
}

describe('knowledge_ground context provider (pinned knowledge)', () => {
  it('declares pinned_knowledge context provider (default 2,000 tokens), exposes tool in MCP, and documents both modes in SKILL.md', () => {
    const manifest: unknown = JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8'));
    expect(manifest).toMatchObject({
      contributes: {
        context_providers: [{ id: 'pinned_knowledge', label: 'Pinned knowledge', tool: 'knowledge_ground', max_tokens: DEFAULT_GROUND_BUDGET_TOKENS }],
      },
    });
    const [root, data] = [makeDir(), makeDir()];
    const dispatch = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'list-run' });
    expect(JSON.stringify(dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })?.result)).toContain('knowledge_ground');

    const skill = fs.readFileSync(path.join(PLUGIN_DIR, 'SKILL.md'), 'utf8');
    expect(skill).toMatch(/pinned context/i);
    expect(skill).toMatch(/tools mode/i);
    expect(skill).toContain('knowledge_ground');
  });

  it('builds a ranked pack with entry points + 1-hop sections, cites every line, marks [stale], and writes reasons to the run trace', () => {
    const { root, data } = seedWorkspace();
    const dispatch = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'ground-main' });
    const reply = dispatch({
      jsonrpc: '2.0', id: 2, method: 'tools/call',
      params: { name: 'knowledge_ground', arguments: { query: 'checkout refund', token_budget: 2000, workspace: root } },
    });
    const text = reply?.result?.content?.[0]?.text ?? '';
    const structured = reply?.result?.structuredContent;

    expect(reply?.result?.isError).toBe(false);
    expect(text).toBe(structured.pack);
    expect(structured).toMatchObject({ empty: false, budget_tokens: 2000, tokens_estimated: true });
    expect(structured.tokens_used).toBeLessThanOrEqual(2000);

    const lines = text.split('\n');
    expect(lines.length).toBeGreaterThanOrEqual(3);
    for (const line of lines) expect(line).toMatch(/^\[[^\]]+\.md(?:#[^\]]+)?\] /);
    expect(lines[0]).toContain('[guides/Checkout FAQ.md]');
    expect(text).toContain('[architecture/Billing Gateway.md#Retries] [stale]');
    expect(text).not.toContain('Exports latency histograms');
    expect(text).toContain('[policies/Ledger Settlement.md]');
    expect(text).not.toContain('unrelated/Garden.md');

    const trace = JSON.parse(fs.readFileSync(path.join(data, 'paths', 'ground-main.json'), 'utf8'));
    expect(trace.pinned_context.pack).toBe(text);
    expect(trace.pinned_context.parts[0]).toMatchObject({ path: 'guides/Checkout FAQ.md', hop: 0, stale: false, reason: expect.stringMatching(/entry point/i) });
    expect(trace.pinned_context.parts).toContainEqual(
      expect.objectContaining({ path: 'architecture/Billing Gateway.md', section: 'Retries', hop: 1, stale: true, reason: expect.stringMatching(/1-hop.*Retries/i) }),
    );
  });

  it('cuts deterministically to budget_tokens and returns identical packs across repeated runs', () => {
    const { root, data } = seedWorkspace();
    const tight = groundKnowledge({ workspaceRoot: root, pluginDataDir: data, runId: 'det-a', query: 'checkout refund', budgetTokens: 45 });
    const repeat = groundKnowledge({ workspaceRoot: root, pluginDataDir: data, runId: 'det-b', query: 'checkout refund', budgetTokens: 45 });

    expect(tight.truncated).toBe(true);
    expect(tight.tokens_used).toBeLessThanOrEqual(45);
    expect(estimateTokens(tight.pack)).toBeLessThanOrEqual(45);
    expect(tight.omitted_count).toBeGreaterThan(0);
    for (const line of tight.pack.split('\n')) expect(line).toMatch(/^\[[^\]]+\.md(?:#[^\]]+)?\] /);
    expect(repeat.pack).toBe(tight.pack);
    expect(repeat.parts).toEqual(tight.parts);
  });

  it('returns a single plain line when nothing relevant matches and records the empty ground in the trace', () => {
    const { root, data } = seedWorkspace();
    const res = groundKnowledge({ workspaceRoot: root, pluginDataDir: data, runId: 'empty-run', query: 'quantum_banana_nonexistent' });

    expect(res.empty).toBe(true);
    expect(res.parts).toEqual([]);
    expect(res.pack.split('\n')).toHaveLength(1);
    expect(res.pack).toMatch(/no relevant knowledge/i);

    const trace = JSON.parse(fs.readFileSync(path.join(data, 'paths', 'empty-run.json'), 'utf8'));
    expect(trace.pinned_context).toMatchObject({ empty: true, pack: res.pack });
    expect(trace.fallbacks).toContainEqual(expect.objectContaining({ kind: 'empty_ground' }));

    const multiline = groundKnowledge({ workspaceRoot: root, pluginDataDir: data, runId: 'empty-ml', query: 'alpha\nbeta\ngamma_missing' });
    expect(multiline.pack.split('\n')).toHaveLength(1);
  });

  it('preserves pinned_context and fallbacks across subsequent tools-mode trace writes on the same run_id', () => {
    const { root, data } = seedWorkspace();
    const env = { PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'shared-run' };
    const dispatch = createMcpDispatcher(env);
    dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'checkout' } } });
    dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'knowledge_ground', arguments: { query: 'quantum_missing', budget_tokens: 400 } } });
    dispatch({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'brain_open', arguments: { note: 'guides/Checkout FAQ.md' } } });

    const fresh = createMcpDispatcher(env);
    fresh({ jsonrpc: '2.0', id: 4, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'refund' } } });

    const trace = JSON.parse(fs.readFileSync(path.join(data, 'paths', 'shared-run.json'), 'utf8'));
    expect(trace.pinned_context).toMatchObject({ empty: true });
    expect(trace.pinned_contexts).toHaveLength(1);
    expect(trace.steps.map((s: { path: string }) => s.path)).toEqual(['guides/Checkout FAQ.md']);
    expect(trace.fallbacks).toContainEqual(expect.objectContaining({ kind: 'empty_ground' }));
  });
});
