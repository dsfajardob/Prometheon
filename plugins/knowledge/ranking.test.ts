import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createKnowledgeSession } from './graphCore.mjs';
import { estimateTokens, tokenize } from './ranking.mjs';
import { createMcpDispatcher } from './server.mjs';

const tempDirs: string[] = [];
const makeDir = (): string => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-rank-'))); tempDirs.push(d); return d; };
const write = (root: string, rel: string, text: string): void => { const f = path.join(root, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, text, 'utf8'); };

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

describe('knowledge ranking, section reads, dual budgets, overlap neighbors, trace, and run traces', () => {
  it('ranks purely by title/alias/tag, rare-word IDF, identifier splitting, and small hub/index boost in common shape (max 8)', () => {
    expect(tokenize('refund_days camelCase kebab-case HTTPServer')).toEqual(['refund', 'days', 'camel', 'case', 'kebab', 'case', 'http', 'server']);

    const [root, data] = [makeDir(), makeDir()];
    write(root, 'Home.md', '---\ntitle: Home Index\ntags: [index]\n---\nShared topic [[HubA]] and [[Rare]].\ncommonword appears here.');
    write(root, 'HubA.md', '# Hub A\ncommonword appears here. Links [[Leaf1]] [[Leaf2]] [[Leaf3]].');
    for (const n of ['Leaf1', 'Leaf2', 'Leaf3']) write(root, `${n}.md`, `# ${n}\ncommonword and [[HubA]].`);
    write(root, 'Rare.md', '# Policy Notes\nSet refund_days to 30 for commonword cases with quartz_window enabled.');
    write(root, 'AliasNote.md', '---\ntitle: Payments\naliases: [chargeback-window]\ntags: [billing_ops]\n---\nBody text #refund_policy.');
    for (let i = 1; i <= 10; i++) write(root, `batch/Item-${String(i).padStart(2, '0')}.md`, `# Item ${i}\ncommonword bulk-entry`);

    const session = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'rank-1' });
    const rareHit = session.search({ query: 'commonword quartz_window' });
    expect(rareHit.results[0]).toMatchObject({ source: 'note', location: 'Rare.md', id: 'Rare', path: 'Rare.md', how_reached: expect.stringContaining('keyword'), score: expect.any(Number) });
    expect(rareHit.results.length).toBeLessThanOrEqual(8);
    for (const r of rareHit.results) {
      expect(r).toMatchObject({ source: expect.any(String), location: expect.any(String), excerpt: expect.any(String), how_reached: expect.any(String), score: expect.any(Number) });
      expect('content' in r || 'body' in r).toBe(false);
    }

    expect(session.search({ query: 'refund_days' }).results[0]?.id).toBe('Rare');
    expect(session.search({ query: 'chargebackWindow' }).results[0]?.id).toBe('AliasNote');
    expect(session.search({ query: 'billing_ops' }).results[0]?.id).toBe('AliasNote');

    const commonOnly = session.search({ query: 'commonword' }).results;
    expect(commonOnly.findIndex((r: { id: string }) => r.id === 'Home')).toBeLessThan(commonOnly.findIndex((r: { id: string }) => r.id === 'batch/Item-01'));
    expect(commonOnly.findIndex((r: { id: string }) => r.id === 'HubA')).toBeLessThan(commonOnly.findIndex((r: { id: string }) => r.id === 'batch/Item-01'));
  });

  it('reads a single section by section arg or Note#Heading with an outline of remaining headings', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'Guide.md', '# Main Guide\nIntro.\n## Overview\nOverview text.\n## Retry Policy\nRetry 3x.\n```md\n## Fake Heading\n```\n### Backoff\nExponential.\n## Closing\nDone.');
    const session = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'sec-1' });

    const viaHash = session.open({ note: 'Guide#Retry Policy' });
    expect(viaHash).toMatchObject({ section: 'Retry Policy', content: expect.stringContaining('### Backoff') });
    expect(viaHash.content).not.toContain('Overview text.');
    expect(viaHash.content).not.toContain('Done.');
    expect(viaHash.outline.map((h: { heading: string }) => h.heading)).toEqual(['Main Guide', 'Overview', 'Closing']);

    expect(session.open({ note: 'Guide', section: 'closing' })).toMatchObject({ reopened: true, section: 'Closing', content: expect.stringContaining('Done.') });
    const missing = session.open({ note: 'Guide#Nonexistent' });
    expect(missing).toMatchObject({ error: 'section_not_found', notes_left: 14 });
    expect(missing.available_sections.map((h: { heading: string }) => h.heading)).toContain('Retry Policy');
  });

  it('enforces dual budgets (notes + estimated tokens), charges 0 on reopen, and tells agent to answer at zero', () => {
    const [root, data] = [makeDir(), makeDir()];
    const bigBody = `# Big Note\n${'a'.repeat(2100)}`;
    write(root, 'Big.md', bigBody);
    write(root, 'Second.md', '# Second\nShort note.');

    const defaults = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'def-budget' });
    for (const reply of [defaults.overview(), defaults.search({ query: 'Second' }), defaults.neighbors({ note: 'Second' }), defaults.trace({ from: 'Big', to: 'Second' })]) {
      expect(reply).toMatchObject({ notes_left: 15, tokens_left: 12000, tokens_estimated: true });
    }

    const tight = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'tok-budget', settings: { note_limit: 10, token_budget: 500 } });
    expect(tight.open({ note: 'Big' })).toMatchObject({ tokens_cost: estimateTokens(bigBody), notes_left: 9, tokens_left: 0, tokens_estimated: true, budget_notice: expect.stringMatching(/answer/i) });
    expect(tight.open({ note: 'Big' })).toMatchObject({ reopened: true, tokens_cost: 0, notes_left: 9, tokens_left: 0 });
    expect(tight.open({ note: 'Second' })).toMatchObject({ error: 'token_budget_exhausted', budget_exhausted: true, exhausted_budget: 'tokens', tokens_left: 0, tokens_estimated: true, message: expect.stringMatching(/answer/i) });
  });

  it('orders brain_neighbors by already-read overlap with reasons and returns at most 3 shortest paths via brain_trace', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'Start.md', '# Start\nLinks [[M1]] [[M2]] [[M3]] [[M4]] [[Long1]] and [[ReadPeer]].');
    write(root, 'ReadPeer.md', '# Read Peer\nAlso links [[M3]] and [[M2]].');
    for (const m of ['M1', 'M2', 'M3', 'M4']) write(root, `${m}.md`, `# ${m}\nLinks [[Goal]].`);
    write(root, 'Long1.md', '# Long 1\nLinks [[Long2]].');
    write(root, 'Long2.md', '# Long 2\nLinks [[Goal]].');
    write(root, 'Goal.md', '# Goal\nDestination.');
    write(root, 'Island.md', '# Island\nDisconnected.');

    const session = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'graph-1' });
    session.open({ note: 'Start' });
    session.open({ note: 'ReadPeer' });

    const hood = session.neighbors({ note: 'Start' });
    expect(hood.hop_1.slice(0, 2).map((n: { id: string }) => n.id)).toEqual(['M2', 'M3']);
    expect(hood.hop_1[0]).toMatchObject({ overlap_count: 2, reason: expect.stringContaining('2 already-read notes') });
    expect(hood.hop_1[2].overlap_count).toBe(1);

    const dispatch = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'mcp-trace' });
    expect(JSON.stringify(dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })?.result)).toContain('brain_trace');
    const traced = dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'brain_trace', arguments: { from: 'Start', to: 'Goal' } } })?.result?.structuredContent;
    expect(traced.shortest_hops).toBe(2);
    expect(traced.paths.map((p: Array<{ id: string }>) => p.map((s) => s.id))).toEqual([['Start', 'M1', 'Goal'], ['Start', 'M2', 'Goal'], ['Start', 'M3', 'Goal']]);
    expect(session.trace({ from: 'Start', to: 'Island' })).toMatchObject({ shortest_hops: null, paths: [] });
  });

  it('records full run trace (queries, entry points, opened order, unfollowed links, budget, fallbacks) and is deterministic', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'A.md', '# Alpha\nLinks [[B]] and [[C]].');
    write(root, 'B.md', '# Beta\nDetails about refund_days.');
    write(root, 'C.md', '# Gamma\nUnvisited branch.');

    const s1 = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'trace-det', settings: { note_limit: 2 } });
    const q1 = s1.search({ query: 'refund_days' });
    s1.search({ query: 'no_such_term_xyz' });
    s1.open({ note: 'A' });
    s1.open({ note: 'B' });
    s1.open({ note: 'C' });

    const saved = JSON.parse(fs.readFileSync(path.join(data, 'paths', 'trace-det.json'), 'utf8'));
    expect(saved.queries.map((q: { query: string }) => q.query)).toEqual(['refund_days', 'no_such_term_xyz']);
    expect(saved.entry_points_offered[0]).toMatchObject({ query: 'refund_days', id: 'B' });
    expect(saved.steps.map((s: { note_id: string; via_note: string | null }) => [s.note_id, s.via_note])).toEqual([['A', null], ['B', 'A']]);
    expect(saved.links_offered_not_followed).toEqual([expect.objectContaining({ from_note: 'A', to_note: 'C' })]);
    expect(saved.budget_used).toMatchObject({ notes_used: 2, note_limit: 2, notes_left: 0, tokens_estimated: true });
    expect(saved.fallbacks.map((f: { kind: string }) => f.kind)).toEqual(['empty_search', 'note_budget_exhausted']);

    const s2 = createKnowledgeSession({ workspaceRoot: root, pluginDataDir: data, runId: 'trace-det-2' });
    expect(s2.search({ query: 'refund_days' }).results).toEqual(q1.results);
    expect(s2.trace({ from: 'B', to: 'C' }).paths).toEqual(s1.trace({ from: 'B', to: 'C' }).paths);
  });
});
