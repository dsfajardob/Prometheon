import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InvocationInsideResponse, SubRunDetailResponse, SubRunLive, SubRunRecord, SubRunTokens } from '@prometheon/contracts';
import { parseEphemeralPayload } from './eventStreamClient';
import {
  applyInsideChange, buildSubRunTree, insideNotices, moreProcessesLabel, processKindLabel, processLeftRunningLabel, runTokensWithSubAgents,
  startedSubAgentsLabel, subAgentTokensPart, subRunModeLabel, subRunStartedBy, subRunStatusWords, subRunTitle, subRunTokensTotal,
} from './insideRun';
import type { InvocationInsideRead, RunProcessRead, SubAgentUsageRead, SubRunRead, SubRunTreeNode } from './insideRun';
import { createSpec003ApiClient, parseInvocationInsideResponse, parseSubRunDetailResponse } from './spec003ApiClient';

const subRun = (id: string, parent: string | null, extra: Partial<SubRunRecord> = {}): SubRunRecord => ({
  id, invocation_id: 'inv_1', depth: 1, state: 'working', mode: 'sync', started_at_utc_ms: 10, tokens_incomplete: false,
  ...(parent === null ? {} : { parent_sub_run_id: parent }), ...extra,
});
const TOKENS: SubRunTokens = {
  input_tokens: 100, output_tokens: 20, cached_input_tokens: 5, cache_write_tokens: 1, reasoning_tokens: 3, total_tokens: 120, cost_usd: 0.01,
};
const FULL_SUB_RUN: SubRunRecord = {
  id: 'sr_1', invocation_id: 'inv_1', parent_sub_run_id: null, depth: 1, cli_ref: 'call_1', kind: 'explore', name: 'reader',
  library_item_id: 'lib_1', task: 'Read the layout', prompt: 'Read every file', result: 'Two files', state: 'done', mode: 'background',
  started_at_utc_ms: 10, ended_at_utc_ms: 90, tokens: TOKENS, tokens_incomplete: true, model: 'model-a', tool_calls: 4,
};
const FULL_INSIDE: InvocationInsideResponse = {
  invocation_id: 'inv_1', recorded: true, cli_reports_sub_agents: true, started_while_off: true,
  sub_runs: [FULL_SUB_RUN, subRun('sr_2', 'sr_1', { depth: 2, tokens: null })],
  usage: { sub_agents: 2, reported: 1, accounting: 'included_in_parent', tokens: TOKENS },
  consult_invocation_ids: ['inv_q'],
  processes: [{ pid: 42, parent_pid: 41, start_token: 'st_1', kind: 'tests', command: 'vitest', first_seen_utc_ms: 1, last_seen_utc_ms: 9, left_running: true, ended_by: 'orphan_cleanup' }],
  processes_more: 12,
};
const BLOB = { blake3_hash: 'ab12', size_bytes: 70_000, mime: 'text/plain', truncated: true, download_url: '/api/assets/ab12' };
const FULL_DETAIL: SubRunDetailResponse = {
  sub_run: FULL_SUB_RUN, prompt_blob: BLOB, result_blob: null, tool_calls: [{ seq: 1, name: 'Read', summary: 'Read a.ts', ok: true }],
  transcript: 'I read a.ts', transcript_blob: null,
};

describe('the inside of a run: client and parsers', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('reads both routes in full, an answer with recorded: false and every optional field missing, and refuses a wrong shape', async () => {
    const urls: string[] = [];
    const answers: unknown[] = [FULL_INSIDE, FULL_DETAIL];
    vi.stubGlobal('fetch', vi.fn((url: string) => { urls.push(url); return Promise.resolve(new Response(JSON.stringify(answers.shift()))); }));
    const client = createSpec003ApiClient('http://127.0.0.1:1');
    expect(await client.getInvocationInside?.('inv 1')).toEqual(FULL_INSIDE);
    expect(await client.getSubRun?.('sr_1')).toEqual(FULL_DETAIL);
    expect(urls).toEqual(['http://127.0.0.1:1/api/invocations/inv%201/inside', 'http://127.0.0.1:1/api/sub-runs/sr_1']);

    const bare = { invocation_id: 'inv_old', recorded: false, cli_reports_sub_agents: false, started_while_off: false, processes_more: 0 };
    const parsedBare = parseInvocationInsideResponse(bare);
    expect(parsedBare).toEqual(bare);
    expect(insideNotices(parsedBare)).toEqual(['Not recorded for this run']);
    const minimal = subRun('sr_9', null);
    const parsedMinimal = parseSubRunDetailResponse({ sub_run: minimal }).sub_run;
    expect(parsedMinimal).toEqual(minimal);
    expect(['tokens', 'ended_at_utc_ms', 'tool_calls'].filter((key) => key in parsedMinimal)).toEqual([]);
    expect(parseInvocationInsideResponse({ ...bare, usage: { sub_agents: 1, reported: 0, accounting: 'not_reported' } }).usage)
      .toEqual({ sub_agents: 1, reported: 0, accounting: 'not_reported' });

    const wrong: ReadonlyArray<readonly [unknown, RegExp]> = [
      [{ ...bare, recorded: 'yes' }, /InvocationInsideResponse\.recorded/],
      [{ ...bare, sub_runs: [{ ...minimal, id: undefined }] }, /sub_runs\[0\]\.id/],
      [{ ...bare, sub_runs: [{ ...minimal, state: 7 }] }, /sub_runs\[0\]\.state/],
      [{ ...bare, processes: { pid: 1 } }, /InvocationInsideResponse\.processes/],
      [{ ...bare, usage: { sub_agents: 1, reported: 0, accounting: 'added_separately', tokens: { input_tokens: '9' } } }, /usage\.tokens\.input_tokens/],
    ];
    for (const [raw, message] of wrong) expect(() => parseInvocationInsideResponse(raw)).toThrow(message);
    expect(() => parseSubRunDetailResponse({ tool_calls: [] })).toThrow(/SubRunDetailResponse\.sub_run/);
  });

  it('reads a word a newer daemon added as not known, never as an error', () => {
    const parsed = parseInvocationInsideResponse({
      ...FULL_INSIDE,
      sub_runs: [{ ...FULL_SUB_RUN, state: 'paused', mode: 'later' }],
      usage: { sub_agents: 1, reported: 1, accounting: 'split' },
      processes: [{ pid: 7, kind: 'daemon', command: 'x', first_seen_utc_ms: 1, last_seen_utc_ms: 2, left_running: false, ended_by: 'reaper' }],
    });
    expect([parsed.sub_runs?.[0]?.state, parsed.sub_runs?.[0]?.mode, parsed.usage?.accounting]).toEqual([null, null, null]);
    expect([parsed.processes?.[0]?.kind, parsed.processes?.[0]?.ended_by]).toEqual([null, null]);
    const first = parsed.sub_runs?.[0];
    expect(first === undefined ? null : subRunStatusWords(first, null)).toEqual({ state: null, doing: null });
    expect(subAgentTokensPart(parsed.usage)).toEqual({ label: 'sub-agents not reported', tokens: null });
  });

  it('reads the working list of inside_changed, and a payload without it', () => {
    expect(parseEphemeralPayload({
      type: 'inside_changed', active_subagents: 3,
      working: [
        { sub_run_id: 'sr_1', state: { kind: 'thinking' } },
        { sub_run_id: 'sr_2', state: { kind: 'tool_call', tool_name: 'Bash' }, last_action: 'Bash ls' },
        { sub_run_id: 'sr_3', state: { kind: 'compacting' } },
      ],
    })).toEqual({
      type: 'inside_changed', active_subagents: 3,
      working: [{ sub_run_id: 'sr_1', state: { kind: 'thinking' } }, { sub_run_id: 'sr_2', state: { kind: 'tool_call', tool_name: 'Bash' }, last_action: 'Bash ls' }],
    });
    expect(parseEphemeralPayload({ type: 'inside_changed', active_subagents: 2 })).toEqual({ type: 'inside_changed', active_subagents: 2 });
    expect(() => parseEphemeralPayload({ type: 'inside_changed', active_subagents: 1, working: [{ state: { kind: 'thinking' } }] })).toThrow(/working\[0\]\.sub_run_id/);
  });
});

describe('the inside of a run: tree, words and tokens', () => {
  const shape = (node: SubRunTreeNode): unknown => [node.subRun.id, node.parentMissing, node.hiddenBelow, node.children.map(shape)];
  const shown = (nodes: readonly SubRunTreeNode[]): number => nodes.reduce((sum, n) => sum + 1 + n.hiddenBelow + shown(n.children), 0);

  it('nests the flat list, keeps a sub-agent whose starter is missing at the top, and bounds the depth', () => {
    const list: SubRunRead[] = [
      subRun('a', null), subRun('b', 'a'), subRun('c', 'b'), subRun('d', 'c'), subRun('e', 'gone'), subRun('x', 'y'), subRun('y', 'x'),
    ];
    const full = buildSubRunTree(list);
    expect(full.map(shape)).toEqual([
      ['a', false, 0, [['b', false, 0, [['c', false, 0, [['d', false, 0, []]]]]]]],
      ['e', true, 0, []],
      ['x', true, 0, [['y', false, 0, []]]],
    ]);
    const twoLevels = buildSubRunTree(list, [], 2);
    expect(twoLevels.map(shape)[0]).toEqual(['a', false, 0, [['b', false, 2, []]]]);
    expect([shown(full), shown(twoLevels)]).toEqual([list.length, list.length]);

    const working: SubRunLive[] = [{ sub_run_id: 'b', state: { kind: 'thinking' } }, { sub_run_id: 'e', state: { kind: 'writing' } }];
    const lived = buildSubRunTree([subRun('a', null, { state: 'done' }), subRun('b', 'a'), subRun('e', null, { state: 'done' })], working);
    expect([lived[0]?.live, lived[0]?.children[0]?.live, lived[1]?.live]).toEqual([null, working[0], null]);
  });

  it('says where a sub-agent stands in the words of the screen, never in engine words', () => {
    const live = (state: SubRunLive['state']): SubRunLive => ({ sub_run_id: 'a', state });
    const words = [
      subRunStatusWords(subRun('a', null), live({ kind: 'thinking' })),
      subRunStatusWords(subRun('a', null), live({ kind: 'tool_call', tool_name: 'Bash' })),
      subRunStatusWords(subRun('a', null, { state: 'starting' }), live({ kind: 'starting' })),
      subRunStatusWords(subRun('a', null, { state: 'done' }), live({ kind: 'thinking' })),
      subRunStatusWords(subRun('a', null, { state: 'stopped_with_run' }), null),
      subRunStatusWords(subRun('a', null, { state: 'end_not_reported' }), null),
    ];
    expect(words).toEqual([
      { state: 'Working', doing: 'thinking' }, { state: 'Working', doing: 'calling Bash' }, { state: 'Starting', doing: null },
      { state: 'Done', doing: null }, { state: 'Stopped with its run', doing: null }, { state: 'End not reported', doing: null },
    ]);
    const list = [subRun('a', null, { name: 'reader' }), subRun('b', 'a', { kind: 'checker' }), subRun('c', 'gone')];
    const process: RunProcessRead = { pid: 1, kind: 'package_manager', command: 'npm', first_seen_utc_ms: 1, last_seen_utc_ms: 2, left_running: true };
    const labels = [
      subRunModeLabel('sync'), subRunModeLabel('background'), subRunModeLabel(null), processKindLabel('cli'), processKindLabel(process.kind),
      processLeftRunningLabel(process), moreProcessesLabel(12), moreProcessesLabel(0), startedSubAgentsLabel(3), startedSubAgentsLabel(1),
      startedSubAgentsLabel(0), ...list.map(subRunTitle), ...list.map((r) => subRunStartedBy(list, r, 'Agent')),
      ...insideNotices({ ...FULL_INSIDE, sub_runs: [], usage: null, cli_reports_sub_agents: false, started_while_off: false }),
      ...insideNotices({ ...FULL_INSIDE, cli_reports_sub_agents: false }),
    ];
    expect(labels).toEqual([
      'Waited for', 'Ran beside', null, 'the CLI itself', 'package manager', 'Left running', '12 more not listed', null, 'started 3 sub-agents',
      'started 1 sub-agent', null, 'reader', 'checker', 'Sub-agent', 'Started by Agent', 'Started by reader', null,
      'This CLI does not report its sub-agents', 'Sub-agents are turned off for this agent, and it started 2',
    ]);
    const all = [...words.flatMap((w) => [w.state, w.doing]), ...labels].filter((w): w is string => w !== null);
    expect(all.filter((w) => /sub-run|invocation|accounting|depth|\bpid\b/i.test(w))).toEqual([]);
  });

  it('gives the sub-agents their part beside the run figure by the run accounting, and never adds it to any total', () => {
    const totals: ReadonlyArray<readonly [SubRunTokens | null | undefined, number | null]> = [
      [null, null], [undefined, null], [{}, null], [{ input_tokens: null, output_tokens: null }, null], [{ total_tokens: 50 }, 50],
      [{ input_tokens: 10 }, 10], [{ output_tokens: 7 }, 7], [{ input_tokens: 10, output_tokens: 5, total_tokens: 99 }, 15],
    ];
    for (const [tokens, total] of totals) expect(subRunTokensTotal(tokens), JSON.stringify(tokens)).toBe(total);

    const usage = (accounting: SubAgentUsageRead['accounting'], tokens: SubRunTokens | null): SubAgentUsageRead =>
      ({ sub_agents: 2, reported: tokens === null ? 0 : 2, accounting, tokens });
    const parts: ReadonlyArray<readonly [SubAgentUsageRead | null | undefined, ReturnType<typeof subAgentTokensPart>]> = [
      [usage('included_in_parent', { input_tokens: 30, output_tokens: 10 }), { label: 'of which sub-agents', tokens: 40 }],
      [usage('included_in_parent', null), { label: 'of which sub-agents', tokens: null }],
      [usage('added_separately', { input_tokens: 30, output_tokens: 10 }), { label: 'with its sub-agents', tokens: 40 }],
      [usage('added_separately', null), { label: 'with its sub-agents', tokens: null }],
      [usage('not_reported', { input_tokens: 30, output_tokens: 10 }), { label: 'sub-agents not reported', tokens: null }],
      [usage(null, { total_tokens: 40 }), { label: 'sub-agents not reported', tokens: null }],
      [{ sub_agents: 0, reported: 0, accounting: 'included_in_parent' }, null], [null, null], [undefined, null],
    ];
    for (const [given, part] of parts) expect(subAgentTokensPart(given)).toEqual(part);

    // A session total sums the runs' own figures; the sub-agents' part never joins it, and "not reported" stays null.
    const runs: ReadonlyArray<readonly [number | null, SubAgentUsageRead | null]> = parts.slice(0, 6).map(([u], i) => [1_000 * (i + 1), u ?? null]);
    const lines = runs.map(([own, u]) => runTokensWithSubAgents(own, u));
    expect(lines.reduce((sum, line) => sum + (line.total ?? 0), 0)).toBe(21_000);
    expect(lines.map((line) => line.total)).toEqual(runs.map(([own]) => own));
    expect(runTokensWithSubAgents(null, usage('added_separately', { total_tokens: 40 })).total).toBeNull();
  });

  it('lays a change over the read: adds or replaces, and never brings an ended sub-agent back to work', () => {
    const base: InvocationInsideRead = { ...FULL_INSIDE, sub_runs: [subRun('a', null, { state: 'done' })], processes: [] };
    const process: RunProcessRead = { pid: 5, kind: 'shell', command: 'sh', first_seen_utc_ms: 1, last_seen_utc_ms: 2, left_running: false };
    const steps = [
      applyInsideChange(base, { subRun: subRun('a', null, { state: 'working' }) }),
      applyInsideChange(base, { subRun: subRun('b', 'a') }),
      applyInsideChange(base, { subRun: subRun('a', null, { state: 'failed' }) }),
      applyInsideChange(applyInsideChange(base, { process }), { process: { ...process, left_running: true } }),
    ];
    expect(steps.map((s) => s.sub_runs?.map((r) => `${r.id}:${String(r.state)}`))).toEqual([['a:done'], ['a:done', 'b:working'], ['a:failed'], ['a:done']]);
    expect(steps[3]?.processes).toEqual([{ ...process, left_running: true }]);
  });
});
