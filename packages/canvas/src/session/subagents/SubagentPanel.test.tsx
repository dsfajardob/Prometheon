import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowConfigFile, HarnessOverview, InsideChangedEvent, InvocationDetailResponse, InvocationRecord, SessionLaunchSnapshot, SubRunId, SubRunRecord,
} from '@prometheon/contracts';
import { useAgentRosterStore, useRunTelemetryStore, useSessionStore } from '@prometheon/domain';
import type { InsideReadState, InvocationInsideRead, SubRunDetailRead } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { TurnView } from '../TurnView';
import { SubagentPanel } from './SubagentPanel';
import { promptAskedForSeveral, snapshotAsksForSeveral, useAskedForSeveral } from './askedForSeveral';

// The sub-agents panel (UIFIX-SUBAGENTS) and its badge on a Turn view row, at 1440x900.

const SESSION = 'ses_sub', INV = 'inv_sub', NOW = Date.now();
const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;

const subRun = (id: string, over: Partial<SubRunRecord> = {}): SubRunRecord => ({
  id, invocation_id: INV, depth: 1, state: 'done', mode: 'sync', started_at_utc_ms: NOW - 20_000, ended_at_utc_ms: NOW - 12_000, tokens_incomplete: false, ...over,
});
const inside = (subRuns: SubRunRecord[], over: Partial<InvocationInsideRead> = {}): InvocationInsideRead => ({
  invocation_id: INV, recorded: true, cli_reports_sub_agents: true, started_while_off: false, sub_runs: subRuns, processes_more: 0, ...over,
});
const THREE = [
  subRun('sr_map', { kind: 'Explore', task: 'Map the level files', tool_calls: 3 }),
  subRun('sr_art', { kind: 'general-purpose', task: 'Check the sprite sizes', state: 'failed', tool_calls: 3 }),
  subRun('sr_snd', { kind: 'Explore', task: 'List the sound cues', state: 'working', mode: 'background', ended_at_utc_ms: null, started_at_utc_ms: NOW - 9_000 }),
];
const LIVE: InsideChangedEvent = {
  active_subagents: 1, total_subagents: 3, failed_subagents: 1,
  working: [{ sub_run_id: 'sr_snd', state: { kind: 'tool_call', tool_name: 'Read' }, last_action: 'Read {"file_path":"src/level.rs"}', tool_calls: 4 }],
};
const DETAIL: SubRunDetailRead = {
  sub_run: { ...subRun('sr_art', { kind: 'general-purpose', state: 'failed', model: 'claude-haiku-4-5' }), prompt: 'Check that every sprite is 32 by 32.', result: 'Could not finish: slime.png is missing.' },
  tool_calls: [
    { seq: 1, name: 'Glob', summary: '{"pattern":"assets/sprites/*.png"}', ok: true },
    { seq: 2, name: 'Read', summary: 'assets/sprites/hero.png', ok: true },
    { seq: 3, name: 'Read', summary: '{"file_path":"assets/sprites/slime.png"}', ok: false },
  ],
};

let watchInside = vi.fn((): (() => void) => vi.fn());
let watchLive = vi.fn((): (() => void) => vi.fn());
const real = useRunTelemetryStore.getState();

function setStore(read: InsideReadState | null, live: InsideChangedEvent | null = null): void {
  act(() => {
    useRunTelemetryStore.setState({
      insideByInvocationId: read === null ? {} : { [INV]: read }, liveInsideByInvocationId: live === null ? {} : { [INV]: live },
    });
  });
}

describe('the sub-agents panel (UIFIX-SUBAGENTS, 1440x900)', () => {
  beforeEach(() => {
    watchInside = vi.fn((): (() => void) => vi.fn());
    watchLive = vi.fn((): (() => void) => vi.fn());
    useRunTelemetryStore.setState({ watchInvocationInside: watchInside, watchLiveInvocation: watchLive, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });
  afterEach(() => {
    cleanup();
    useRunTelemetryStore.setState({
      watchInvocationInside: real.watchInvocationInside, watchLiveInvocation: real.watchLiveInvocation, insideByInvocationId: {}, liveInsideByInvocationId: {},
    });
  });

  it('shows one lane per sub-agent: who, its task, what it does now, its tools and time, with only the one at work pulsing', () => {
    setStore({ status: 'ready', inside: inside(THREE) }, LIVE);
    render(<div style={{ width: 1440, height: 900 }}><SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" loadSubRun={vi.fn()} /></div>);
    expect(watchInside).toHaveBeenCalledWith(SESSION, INV);
    // One at work: its live frames are followed while the panel is open.
    expect(watchLive).toHaveBeenCalledWith(SESSION, INV);
    expect(screen.getByRole('heading').textContent).toBe('Sub-agents of Coder');
    expect(screen.getByTestId('subagents-counts').textContent).toBe('3 sub-agents · 1 running · 1 failed');
    const lanes = ['sr_map', 'sr_art', 'sr_snd'].map((id) => screen.getByTestId(`subagents-row-${id}`));
    expect(lanes.map((lane) => within(lane).getAllByText(/Explore|general-purpose/)[0]?.textContent)).toEqual(['Explore', 'general-purpose', 'Explore']);
    expect(within(lanes[2] ?? document.body).getByText('List the sound cues')).toBeTruthy();
    // A task may wrap to two lines before it is clamped (mono themes cut it at one); it is whole in its title.
    const task = screen.getByTestId('subagents-task-sr_map');
    expect([task.getAttribute('title'), task.className.includes('line-clamp-2'), task.className.includes('truncate')]).toEqual(['Map the level files', true, false]);
    expect(['sr_map', 'sr_art', 'sr_snd'].map((id) => screen.getByTestId(`subagents-line-${id}`).textContent)).toEqual(['Done', 'Failed', 'Read src/level.rs']);
    expect(screen.getByTestId('subagents-line-sr_art').className).toContain('text-status-error');
    expect(screen.getByTestId('subagents-meta-sr_map').textContent).toBe('3 tool calls · 8 s');
    expect(screen.getByTestId('subagents-meta-sr_snd').textContent).toMatch(/^4 tool calls · (9|10) s$/);
    expect(screen.getByTestId('subagents-meta-sr_snd').className).toContain('tabular-nums');
    expect(['sr_map', 'sr_art', 'sr_snd'].map((id) => screen.getByTestId(`subagents-dot-${id}`).className.includes('animate-pulse'))).toEqual([false, false, true]);
    // The bars share the time from the first start to now: the one in the background runs to the end.
    expect(screen.getByTestId('subagents-bar-sr_map').style.left).toBe('0%');
    expect(Number.parseFloat(screen.getByTestId('subagents-bar-sr_snd').style.left)).toBeCloseTo(55, 0);
    expect(TOKEN_VIOLATION.test(document.body.innerHTML)).toBe(false);
  });

  it('opens a lane to its tool calls, what it was asked and its answer, and reads it again when it calls another tool', async () => {
    setStore({ status: 'ready', inside: inside(THREE) });
    let calls = 0;
    const loadSubRun = vi.fn((id: SubRunId): Promise<SubRunDetailRead> => {
      calls += 1;
      return Promise.resolve(calls === 1 ? { ...DETAIL, sub_run: { ...DETAIL.sub_run, id } } : { ...DETAIL, tool_calls: [...(DETAIL.tool_calls ?? []), { seq: 4, name: 'Bash', summary: 'ls', ok: true }] });
    });
    render(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" loadSubRun={loadSubRun} />);
    expect(watchLive).toHaveBeenCalledTimes(1);
    const toggle = screen.getByTestId('subagents-toggle-sr_art');
    expect([toggle.tagName, toggle.getAttribute('aria-expanded'), toggle.getAttribute('aria-label')]).toEqual(['BUTTON', 'false', 'Show what general-purpose did']);
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(loadSubRun).toHaveBeenCalledWith('sr_art');
    const list = await screen.findByTestId('subagents-calls-sr_art');
    expect([...list.children].map((li) => li.textContent)).toEqual(['Glob"assets/sprites/*.png"', 'Readassets/sprites/hero.png', 'Readassets/sprites/slime.pngfailed']);
    expect([...list.children].map((li) => li.getAttribute('data-ok'))).toEqual(['true', 'true', 'false']);
    const detail = screen.getByTestId('subagents-detail-sr_art');
    expect(detail.textContent).toContain('Check that every sprite is 32 by 32.');
    expect(screen.getByTestId('subagents-answer-sr_art').textContent).toBe('Could not finish: slime.png is missing.');
    expect(screen.getByTestId('subagents-answer-sr_art').className).toContain('text-status-error');
    expect(screen.getByTestId('subagents-facts-sr_art').textContent).toBe('claude-haiku-4-5 · Tokens not reported');
    // It called another tool: read again, the first answer shown meanwhile.
    setStore({ status: 'ready', inside: inside(THREE.map((r) => (r.id === 'sr_art' ? { ...r, tool_calls: 4 } : r))) });
    expect(screen.getByTestId('subagents-calls-sr_art').children).toHaveLength(3);
    await waitFor(() => { expect(screen.getByTestId('subagents-calls-sr_art').children).toHaveLength(4); });
    fireEvent.click(toggle);
    expect(screen.queryByTestId('subagents-detail-sr_art')).toBeNull();
  });

  it.each([
    ['a CLI that does not report', inside([], { cli_reports_sub_agents: false }), 'This CLI does not report its sub-agents'],
    ['a run from before tracing', inside([], { recorded: false }), 'Not recorded for this run'],
    ['a run that started none', inside([]), 'It started no sub-agents'],
  ])('says it in one quiet sentence for %s, following nothing live', (_case, value, sentence) => {
    setStore({ status: 'ready', inside: value });
    render(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" />);
    expect(screen.getAllByTestId('subagents-notice').map((el) => el.textContent)).toEqual([sentence]);
    expect(screen.queryByTestId('subagents-counts')).toBeNull();
    expect(watchLive).not.toHaveBeenCalled();
  });

  it('shows a lane without a way to open it when nothing can read one sub-agent', () => {
    setStore({ status: 'ready', inside: inside([subRun('sr_1', { name: 'reader' })]) });
    act(() => { useSessionStore.setState({ client: null }); });
    render(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" heading={false} />);
    expect(screen.queryByRole('heading')).toBeNull();
    expect(screen.getByTestId('subagents-row-sr_1').querySelector('button')).toBeNull();
  });
});

describe('the sub-agents of an agent in the Turn view (UIFIX-SUBAGENTS, 1440x900)', () => {
  const RECORD: InvocationRecord = {
    id: INV, run_id: 'run_sub', node_id: 'agt_coder', agent_id: 'agt_coder', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: NOW - 30_000,
    duration_ms: 20_000, input_tokens: 900, output_tokens: 40, incomplete_metrics: false, turn_id: 'trn_sub', sub_agent_count: 3, sub_agents_failed: 1,
  };
  beforeEach(() => {
    watchInside = vi.fn((): (() => void) => vi.fn());
    useRunTelemetryStore.setState({ watchInvocationInside: watchInside, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });
  afterEach(() => {
    cleanup();
    useRunTelemetryStore.setState({ watchInvocationInside: real.watchInvocationInside, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });

  it('puts a badge on the agent row from its record, and opens the lanes under the row', () => {
    const turn = makeTurn({ id: 'trn_sub', session_id: SESSION, order_index: 0, title: '1 Survey', status: 'Done', agents: [makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', status: 'Done' })] });
    const session = makeSession({ id: SESSION, turns: [turn], active_turn_id: 'trn_sub' });
    act(() => { useSessionStore.setState({ sessions: [session] }); });
    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_sub" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} invocations={[RECORD]} />);
    const badge = screen.getByTestId('turn-agent-subagents-agt_coder-badge');
    expect(screen.getByTestId('turn-agent-subagents-agt_coder-badge-count').textContent).toBe('3 sub-agents · 1 failed');
    expect(watchInside).not.toHaveBeenCalled();
    fireEvent.click(badge);
    expect(watchInside).toHaveBeenCalledWith(SESSION, INV);
    setStore({ status: 'ready', inside: inside(THREE.slice(0, 2)) });
    expect(screen.getByTestId('turn-agent-subagents-agt_coder-row-sr_map')).toBeTruthy();
    expect(screen.getByTestId('turn-agent-subagents-agt_coder-row-sr_art')).toBeTruthy();
    // The row says who they belong to: the panel under it has no heading of its own.
    expect(within(screen.getByTestId('turn-agent-subagents-agt_coder')).queryByRole('heading')).toBeNull();
    fireEvent.click(badge);
    expect(screen.queryByTestId('turn-agent-subagents-agt_coder')).toBeNull();
  });
});

describe('a run asked to use several agents (UIFIX-NODES R28, 1440x900)', () => {
  const LINE = 'Split this task between several sub-agents that work in parallel.';
  const cli = (id: string, line?: string): HarnessOverview => ({
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: id, binary_name: id.toLowerCase(), capabilities: {}, commands: [], models: [],
      ...(line !== undefined ? { multi_agent: { prompt_line: line } } : {}),
    },
    detection: { harness_id: id, installed: true, login: 'unknown' },
  });
  const SERVED = [cli('ClaudeCode', LINE), cli('Pi')];
  const FLOW: FlowConfigFile = {
    schema_version: 1, flow_id: 'flw_m', name: 'M', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
    turns: [], inputs: [], loops: [], connections: [],
    agents: [{ node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', position: { x: 0, y: 0 }, overrides: { provider: 'ClaudeCode', multi_agent: true } }],
  };
  const SNAPSHOT: SessionLaunchSnapshot = { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 };
  const detail = (content: string): InvocationDetailResponse => ({
    id: INV, run_id: 'run_m', node_id: 'n_dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: NOW,
    duration_ms: 1, input_tokens: 1, output_tokens: 1, incomplete_metrics: false, harness_id: 'ClaudeCode',
    prompt_parts: [{ section: 'system', origin: 'AgentSystem', content: LINE }, { section: 'main', origin: 'MainTemplate', content }],
  });
  const roster = useAgentRosterStore.getState();
  beforeEach(() => {
    useAgentRosterStore.setState({ harnesses: SERVED });
    useRunTelemetryStore.setState({ watchInvocationInside: vi.fn((): (() => void) => vi.fn()), watchLiveInvocation: vi.fn((): (() => void) => vi.fn()), insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });
  afterEach(() => {
    cleanup();
    useAgentRosterStore.setState({ harnesses: roster.harnesses });
    useRunTelemetryStore.setState({ watchInvocationInside: real.watchInvocationInside, watchLiveInvocation: real.watchLiveInvocation, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });

  it('is read from the recorded main prompt: the CLI line there, not elsewhere', () => {
    expect(promptAskedForSeveral([{ section: 'main', content: `Build it.\n\n${LINE}` }], SERVED, 'ClaudeCode')).toBe(true);
    expect(promptAskedForSeveral([{ section: 'system', content: LINE }, { section: 'main', content: 'Build it.' }], SERVED, 'ClaudeCode')).toBe(false);
    // No CLI on the record: any served line counts; no CLI serves one (today): never.
    expect(promptAskedForSeveral([{ section: 'main', content: LINE }], SERVED, null)).toBe(true);
    expect(promptAskedForSeveral([{ section: 'main', content: LINE }], [cli('ClaudeCode')], 'ClaudeCode')).toBe(false);
  });

  it('while a run goes on, the launch snapshot answers with the daemon rule', () => {
    expect(snapshotAsksForSeveral(SNAPSHOT, 'n_dev', 'work', true)).toBe(true);
    expect(snapshotAsksForSeveral(SNAPSHOT, 'n_dev', 'consult', true)).toBe(false);
    expect(snapshotAsksForSeveral(SNAPSHOT, 'n_dev', 'work', false)).toBe(false);
    const off: SessionLaunchSnapshot = { ...SNAPSHOT, node_overrides: [{ node_id: 'n_dev', changes: { sub_agents: false } }] };
    expect(snapshotAsksForSeveral(off, 'n_dev', 'work', true)).toBe(false);
    const sessionOff: SessionLaunchSnapshot = { ...SNAPSHOT, node_overrides: [{ node_id: 'n_dev', changes: { multi_agent: false } }] };
    expect(snapshotAsksForSeveral(sessionOff, 'n_dev', null, true)).toBe(false);
    // Workers only (decision U3): a checker or a gate is never asked.
    const as = (change: Partial<SessionLaunchSnapshot['flow']['agents'][number]>): SessionLaunchSnapshot => ({
      ...SNAPSHOT, flow: { ...SNAPSHOT.flow, agents: SNAPSHOT.flow.agents.map((a) => (a.node_id === 'n_dev' ? { ...a, ...change } : a)) },
    });
    expect(snapshotAsksForSeveral(as({ output_kind: 'Verdict' }), 'n_dev', 'work', true)).toBe(false);
    expect(snapshotAsksForSeveral(as({ gate_role: 'HumanReview' }), 'n_dev', 'work', true)).toBe(false);
    expect(snapshotAsksForSeveral(as({ output_kind: 'Code' }), 'n_dev', 'work', true)).toBe(true);
  });

  it('the hook reads the ended run once and names its CLI; a running one reads the snapshot', async () => {
    const loadDetail = vi.fn((): Promise<InvocationDetailResponse> => Promise.resolve(detail(`Build it.\n\n${LINE}`)));
    const { result, rerender } = renderHook(
      ({ running }: { running: boolean }) => useAskedForSeveral({ invocationId: INV, running, nodeId: 'n_dev', kind: 'work', snapshot: SNAPSHOT, loadDetail }),
      { initialProps: { running: true } },
    );
    expect(result.current).toEqual({ asked: true, harnessId: 'ClaudeCode' });
    expect(loadDetail).not.toHaveBeenCalled();
    rerender({ running: false });
    await waitFor(() => { expect(loadDetail).toHaveBeenCalledWith(INV); });
    await waitFor(() => { expect(result.current).toEqual({ asked: true, harnessId: 'ClaudeCode' }); });
    loadDetail.mockImplementation(() => Promise.resolve(detail('Build it.')));
    const plain = renderHook(() => useAskedForSeveral({ invocationId: 'inv_plain', running: false, nodeId: 'n_dev', kind: 'work', snapshot: SNAPSHOT, loadDetail }));
    await waitFor(() => { expect(loadDetail).toHaveBeenCalledWith('inv_plain'); });
    expect(plain.result.current.asked).toBe(false);
  });

  it.each([
    [true, 'Asked to use several agents; none started yet.'],
    [false, 'Asked to use several agents; it started none.'],
  ])('with none seen it says it was asked (running: %s)', (running, sentence) => {
    setStore({ status: 'ready', inside: inside([]) });
    render(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" running={running} askedForSeveral harnessId="ClaudeCode" />);
    expect(screen.getAllByTestId('subagents-notice').map((el) => el.textContent)).toEqual([sentence]);
    expect(screen.queryByTestId('subagents-limit')).toBeNull();
  });

  it('says a CLI\'s limit once, under its lanes, and nothing for a CLI without one', () => {
    setStore({ status: 'ready', inside: inside(THREE.slice(0, 1)) });
    const { rerender } = render(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" harnessId="Antigravity" />);
    expect(screen.getByTestId('subagents-limit').textContent).toBe('Antigravity says when a sub-agent starts, never when it ends or what it did.');
    expect(screen.getByTestId('subagents-limit').className).toContain('text-muted-foreground');
    rerender(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" harnessId="ClaudeCode" />);
    expect(screen.queryByTestId('subagents-limit')).toBeNull();
    rerender(<SubagentPanel sessionId={SESSION} invocationId={INV} agentName="Coder" harnessId="OpenCode" />);
    expect(screen.getByTestId('subagents-limit').textContent).toBe('OpenCode’s sub-agents are read from its own records once the run ends.');
  });
});
