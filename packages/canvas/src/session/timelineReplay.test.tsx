import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ReactElement } from 'react';
import type { FlowConfigFile, ReplayFrame, SessionTimelineResponse, SessionViewProps, SubRunRecord } from '@prometheon/contracts';
import { COORDINATOR_NODE_ID, createSpec003ApiClient, replayStateAt, useSessionStore } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ReplayView, replayOutputWords } from './ReplayView';
import {
  formatClockTime, formatLeftRunning, formatMoreProcesses, formatProcessKind, formatStartedSubAgents, formatSubAgentTokens, formatSubRunMode, formatSubRunStartedBy,
  formatSubRunTitle, setDateTimeFormat, timeAxisTicks,
} from './sessionFormatters';
import { SessionInvocationContext } from './SessionWorkspace';
import { TimelineView } from './TimelineView';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const T0 = 1_760_000_000_000;
/** The flow a session launched: a node is named by its label, in its step. */
const flowOf = (agents: FlowConfigFile['agents']): FlowConfigFile => ({
  schema_version: 1, flow_id: 'flw_one', name: 'One', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'node-end', label: 'End', position: { x: 1, y: 0 } },
  turns: [{ id: 'step_1', order_index: 1, title: 'Build', description: '' }],
  inputs: [], loops: [], connections: [], agents,
});
const session = makeSession({
  id: 'ses_tl', created_at_utc_ms: T0, updated_at_utc_ms: T0 + 10_000, cards: [makeCard({ id: 'crd_1', code: 'C-1', session_id: 'ses_tl' })],
  launch_snapshot: { flow: flowOf([{ node_id: 'node_dev', label: 'Developer', turn_id: 'step_1', position: { x: 0, y: 0 } }]), skipped_step_ids: [], launched_at_utc_ms: T0 },
});

const TIMELINE: SessionTimelineResponse = {
  lanes: [
    { name: 'Developer', spans: [{ kind: 'Work', label: 'Build the form', start_utc_ms: T0 + 1_000, end_utc_ms: T0 + 4_000, open: false, invocation_id: 'inv_dev' }] },
    { name: 'Tester', spans: [{ kind: 'QuestionAnswer', label: 'Answer about input', start_utc_ms: T0 + 2_000, end_utc_ms: T0 + 2_500, open: false }] },
    { name: 'You', spans: [{ kind: 'GateWait', label: 'Review C-1', start_utc_ms: T0 + 5_000, end_utc_ms: T0 + 8_000, open: false, card_code: 'C-1' }] },
  ],
  arrows: [{ thread_id: 'th_1', from_lane: 'Developer', to_lane: 'Tester', asked_at_utc_ms: T0 + 2_000, answered_at_utc_ms: T0 + 2_500, preview: 'Check on change?' }],
  marks: [
    { kind: 'Delivery', at_utc_ms: T0 + 9_000, label: 'Delivered to main', succeeded: true },
    { kind: 'Round', at_utc_ms: T0 + 1_000, label: 'Round 1' },
    { kind: 'Asset', at_utc_ms: T0 + 3_000, label: 'Developer asked for a picture: logo' },
  ],
};
const frame = (seq: number, atS: number, over: Partial<ReplayFrame>): ReplayFrame => ({ seq, at_utc_ms: T0 + atS * 1_000, kind: 'NodeState', round: 1, label: `frame ${String(seq)}`, ...over });
const FRAMES: readonly ReplayFrame[] = [
  frame(1, 0, { kind: 'RoundLine', round: 1, label: '4 events kept as one line', round_summary: { outputs: 2, output_bytes: 120 } }),
  frame(2, 1, { node_id: 'node_dev', node_status: 'Running', round: 2 }),
  frame(3, 4, { kind: 'CardMoved', card_id: 'crd_1', column: 'ToTest', round: 2 }),
  frame(4, 6, { kind: 'ValueEmitted', node_id: 'node_dev', label: 'code: 3 files', round: 2 }),
  frame(5, 10, { node_id: 'node_dev', node_status: 'Succeeded', round: 2 }),
];

const fetchMock = vi.fn((_url: string, _init?: RequestInit): Promise<Response> => Promise.reject(new Error('offline')));
function installClient(): { readonly timeline: ReturnType<typeof vi.fn>; readonly replay: ReturnType<typeof vi.fn> } {
  const timeline = vi.fn(() => Promise.resolve(TIMELINE));
  const replay = vi.fn(() => Promise.resolve({ frames: [...FRAMES] }));
  useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: timeline, getSessionReplay: replay } });
  return { timeline, replay };
}
const noop = (): void => undefined;
function scrubbed(): number {
  const el = screen.getByTestId('replay-scrubber');
  if (!(el instanceof HTMLInputElement)) throw new Error('the scrubber is a range input');
  return Number(el.value);
}
const viewProps: SessionViewProps = { session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['timeline', 'replay'], onSelectTurn: noop, onOpenView: noop, onAddTurn: noop };

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  fetchMock.mockClear();
  vi.stubGlobal('fetch', fetchMock);
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('Timeline and Replay (1440x900)', () => {
  it('draws hatched gate waits, question arrows, delivery markers, tooltips and an accessible table, and opens a run on click', async () => {
    const { timeline } = installClient();
    const onInspectInvocation = vi.fn();
    const { container } = render(
      <div style={{ width: 1440, height: 900 }}>
        <SessionInvocationContext value={{ onInspectInvocation, invocations: [] }}><TimelineView {...viewProps} /></SessionInvocationContext>
      </div>,
    );
    const arrow = await screen.findByTestId('timeline-arrow-th_1');
    expect(timeline).toHaveBeenCalledWith('ses_tl');
    expect(arrow.getAttribute('data-direction')).toBe('down');
    expect(arrow.getAttribute('data-answered')).toBe('true');
    expect(arrow.getAttribute('aria-label')).toContain('Developer asked Tester');
    expect(screen.getByTestId('timeline-mark-delivery-0').className).toContain('bg-status-success');
    expect(screen.getByTestId('timeline-mark-round-1')).toBeTruthy();
    // A picture asked for is a quiet row under the lanes, never a line over them.
    expect(screen.queryByTestId('timeline-mark-asset-2')).toBeNull();
    const pictureRow = within(screen.getByTestId('timeline-activity-section')).getByTestId('timeline-activity-asset_2');
    expect([pictureRow.getAttribute('data-activity-kind'), pictureRow.textContent?.includes('Developer asked for a picture: logo')]).toEqual(['asset', true]);
    expect(within(pictureRow).getByText('Developer asked for a picture: logo').className).toContain('text-muted-foreground');

    const gate = screen.getByTestId('timeline-span-You:0');
    expect(gate.getAttribute('data-span-kind')).toBe('GateWait');
    expect(gate.className).toContain('repeating-linear-gradient');

    const work = screen.getByTestId('timeline-span-Developer:0');
    fireEvent.mouseEnter(work);
    expect(screen.getByRole('tooltip').textContent).toContain('Build the form');
    fireEvent.click(work);
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_dev');

    const table = screen.getByTestId('timeline-table');
    expect(table.querySelector('caption')).toBeTruthy();
    expect(within(table).getAllByRole('columnheader')).toHaveLength(6);
    // Newest first, as every timeline list reads.
    expect(within(table).getAllByRole('rowheader').map((th) => th.textContent)).toEqual(['You', 'Tester', 'Developer']);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('plays stored frames at 1x to 100x with a scrubber and runs nothing', async () => {
    const { replay } = installClient();
    render(<div style={{ width: 1440, height: 900 }}><ReplayView {...viewProps} /></div>);
    await screen.findByTestId('replay-stored');
    expect(replay).toHaveBeenCalledWith('ses_tl');

    const scrubber = screen.getByTestId('replay-scrubber');
    fireEvent.change(scrubber, { target: { value: '0' } });
    expect(screen.getByTestId('replay-round-line-1').textContent).toContain('2 outputs');
    expect(screen.queryByTestId('replay-node-node_dev')).toBeNull();

    expect(['1', '5', '20', '100'].map((s) => screen.getByTestId(`replay-speed-${s}`).getAttribute('aria-pressed'))).toEqual(['true', 'false', 'false', 'false']);
    vi.useFakeTimers();
    fireEvent.click(screen.getByTestId('replay-play-toggle'));
    act(() => { vi.advanceTimersByTime(100); });
    expect(scrubbed()).toBeCloseTo(1, 5);
    fireEvent.click(screen.getByTestId('replay-speed-20'));
    act(() => { vi.advanceTimersByTime(100); });
    expect(scrubbed()).toBeCloseTo(21, 5);
    expect(screen.getByTestId('replay-node-node_dev').getAttribute('data-status')).toBe('Running');
    fireEvent.click(screen.getByTestId('replay-speed-100'));
    expect(screen.getByTestId('replay-speed-100').getAttribute('aria-pressed')).toBe('true');
    act(() => { vi.advanceTimersByTime(800); });
    expect(String(scrubbed())).toBe('100');
    vi.useRealTimers();

    await waitFor(() => { expect(screen.getByTestId('replay-node-node_dev').getAttribute('data-status')).toBe('Succeeded'); });
    expect(screen.getByTestId('replay-card-crd_1').getAttribute('data-column')).toBe('ToTest');
    expect(screen.getByTestId('replay-value-4').textContent).toBe('Developer · code: 3 files');
    // Zero executions: the replay only reads; nothing was sent to the daemon besides reads.
    expect(fetchMock.mock.calls.filter(([, init]) => (init?.method ?? 'GET') !== 'GET')).toEqual([]);
  });

  it('coalesces re-reads of the timeline while the session keeps saving, and stays live', async () => {
    vi.useFakeTimers();
    const answers: Array<(timeline: SessionTimelineResponse) => void> = [];
    const timeline = vi.fn(() => new Promise<SessionTimelineResponse>((resolve) => { answers.push(resolve); }));
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: timeline } });
    const view = (savedAt: number): ReactElement => <TimelineView {...viewProps} session={{ ...session, updated_at_utc_ms: savedAt }} />;
    const { rerender } = render(view(T0 + 10_000));
    for (let save = 1; save <= 6; save += 1) rerender(view(T0 + 10_000 + save));
    expect(timeline).toHaveBeenCalledTimes(1);

    // The first read answers; the saves made meanwhile wait for one second and then read once.
    await act(async () => { answers[0]?.(TIMELINE); await vi.advanceTimersByTimeAsync(0); });
    expect(timeline).toHaveBeenCalledTimes(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(timeline).toHaveBeenCalledTimes(2);
    await act(async () => { answers[1]?.(TIMELINE); await vi.advanceTimersByTimeAsync(5_000); });
    expect(timeline).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId('timeline-arrow-th_1')).toBeTruthy();

    // A later save reads again at once.
    rerender(view(T0 + 20_000));
    expect(timeline).toHaveBeenCalledTimes(3);
  });

  it('plays two summarized rounds as two lines that each name their round once', async () => {
    const lines = [
      frame(0, 0, { kind: 'RoundLine', round: 1, label: '', round_summary: { outputs: 2, output_bytes: 1 } }),
      frame(0, 1, { kind: 'RoundLine', round: 2, label: '', round_summary: { outputs: 3, output_bytes: 1 } }),
    ];
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionReplay: vi.fn(() => Promise.resolve({ frames: lines })) } });
    const errors = vi.spyOn(console, 'error').mockImplementation(noop);
    render(<ReplayView {...viewProps} />);
    await screen.findByTestId('replay-stored');
    fireEvent.change(screen.getByTestId('replay-scrubber'), { target: { value: '100' } });
    expect(['1', '2'].map((round) => screen.getByTestId(`replay-round-line-${round}`).textContent)).toEqual(['Round 1 · 2 outputs', 'Round 2 · 3 outputs']);
    expect(errors.mock.calls.filter((call) => call.some((part) => String(part).includes('same key')))).toEqual([]);
    errors.mockRestore();
  });

  it('keeps every node, card and value of the frames up to a moment', () => {
    const at = replayStateAt(FRAMES, T0 + 5_000);
    expect([at.shown, at.nodes.get('node_dev'), at.cards.get('crd_1'), at.values.length, at.roundLines.length]).toEqual([3, 'Running', 'ToTest', 0, 1]);
  });

  it('labels the time axis at round moments, never twice the same, with seconds only for a short session', () => {
    setDateTimeFormat({ hourCycle: 'h24', dateStyle: 'month_day_year' });
    const labels = (from: number, to: number): readonly string[] => timeAxisTicks(from, to).map((tick) => tick.label);
    // A 17 s session: every 5 s, with seconds.
    const short = timeAxisTicks(Date.UTC(2026, 11, 30, 19, 0, 41), Date.UTC(2026, 11, 30, 19, 0, 58));
    expect(short.map((tick) => tick.label)).toEqual(['19:00:45', '19:00:50', '19:00:55'].map((at) => formatClockTime(Date.parse(`2026-12-30T${at}Z`))));
    // An hour: no seconds; several days: the day on every label.
    expect(labels(T0, T0 + 3_600_000).every((label) => !/\d+:\d+:\d+/u.test(label))).toBe(true);
    expect(labels(T0, T0 + 3 * 86_400_000).every((label) => /[A-Z][a-z]+ \d+/u.test(label))).toBe(true);
    for (const span of [700, 17_000, 59_000, 61_000, 119_000, 3_599_000, 7_200_000, 86_399_000, 90_000_000, 3 * 86_400_000, 40 * 86_400_000, 800 * 86_400_000]) {
      const ticks = timeAxisTicks(T0 + 123, T0 + 123 + span);
      expect(ticks.length).toBeLessThanOrEqual(7);
      expect(new Set(ticks.map((tick) => tick.label)).size).toBe(ticks.length);
      expect(ticks.every((tick) => tick.atMs >= T0 + 123 && tick.atMs <= T0 + 123 + span)).toBe(true);
    }
    expect(timeAxisTicks(T0, T0)).toEqual([]);
  });

  it('lists in the legend only the kinds on screen, none for one kind, and keeps a short run in sight', async () => {
    installClient();
    render(<TimelineView {...viewProps} />);
    await screen.findByTestId('timeline-arrow-th_1');
    const legend = screen.getByTestId('timeline-legend');
    expect(within(legend).getAllByTestId(/^timeline-legend-/u).map((item) => item.getAttribute('data-testid'))).toEqual(
      ['timeline-legend-Work', 'timeline-legend-QuestionAnswer', 'timeline-legend-GateWait'],
    );
    const ticks = screen.getAllByTestId('timeline-tick').map((tick) => tick.textContent);
    expect(new Set(ticks).size).toBe(ticks.length);
    // 500 ms on a 10 s axis: true to its length, and never under 6 px.
    const answer = screen.getByTestId('timeline-span-Tester:0');
    expect([answer.style.width, answer.style.minWidth]).toEqual(['5.00%', '6px']);

    cleanup();
    useSessionStore.setState({
      client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: vi.fn(() => Promise.resolve({ ...TIMELINE, lanes: TIMELINE.lanes.slice(0, 1), arrows: [] })) },
    });
    render(<TimelineView {...viewProps} />);
    await screen.findByTestId('timeline-span-Developer:0');
    expect(screen.queryByTestId('timeline-legend')).toBeNull();
  });

  it('draws one line per agent: a node label and the agent it runs are the same line', async () => {
    const flow = flowOf([{ node_id: 'agent-worker', label: 'Worker Agent', agent_id: 'agt_claude', turn_id: 'step_1', position: { x: 0, y: 0 } }]);
    const ran = makeSession({
      ...session,
      launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: T0 },
      turns: [makeTurn({ step_id: 'step_1', agents: [makeExec({ agent_id: 'agt_claude', agent_name: 'Claude Code' }), makeExec({ agent_id: 'agt_rev', agent_name: 'Reviewer' })] })],
    });
    const lanes: SessionTimelineResponse = {
      ...TIMELINE,
      arrows: [{ thread_id: 'th_o', from_lane: 'Worker Agent', to_lane: COORDINATOR_NODE_ID, asked_at_utc_ms: T0 + 2_000, answered_at_utc_ms: T0 + 2_200, preview: 'Which colour?' }],
      lanes: [
        { name: 'Worker Agent', spans: [{ kind: 'Work', label: 'Run', start_utc_ms: T0 + 1_000, end_utc_ms: T0 + 4_000, open: false }] },
        { name: COORDINATOR_NODE_ID, spans: [{ kind: 'QuestionAnswer', label: 'Answered', start_utc_ms: T0 + 2_000, end_utc_ms: T0 + 2_200, open: false }] },
      ],
    };
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: vi.fn(() => Promise.resolve(lanes)) } });
    render(<TimelineView {...viewProps} session={ran} />);
    await screen.findByTestId('timeline-span-Worker Agent:0');
    const rows = within(screen.getByTestId('timeline-table')).getAllByRole('rowheader').map((th) => th.textContent);
    // The orchestrator's runs carry an engine id; its lane is named in words.
    // Newest first: the orchestrator answered after the worker started.
    expect(rows).toEqual(['Orchestrator', 'Worker Agent']);
    expect(screen.queryByText('Claude Code')).toBeNull();
    expect(screen.getByTestId('timeline-arrow-th_o').getAttribute('aria-label')).toBe('Worker Agent asked Orchestrator: Which colour?');
    expect(screen.getByTestId('session-view-timeline').textContent).not.toContain(COORDINATOR_NODE_ID);
    // An agent that has not worked yet keeps its empty line.
    expect(screen.getByText('Reviewer')).toBeTruthy();
  });

  it('names the agents and words their outputs: no engine id and no raw data in the replay', async () => {
    const painted = makeSession({
      ...session,
      launch_snapshot: { flow: flowOf([{ node_id: 'agent-paint', label: 'Pixel Painter', turn_id: 'step_1', position: { x: 0, y: 0 } }]), skipped_step_ids: [], launched_at_utc_ms: T0 },
    });
    const frames = [
      frame(1, 0, { node_id: 'node-start', node_status: 'Succeeded' }),
      frame(2, 0, { kind: 'ValueEmitted', node_id: 'node-start', label: 'start' }),
      frame(3, 1, { node_id: 'entry__agent-paint__workspace', node_status: 'Succeeded' }),
      frame(4, 1, { kind: 'ValueEmitted', node_id: 'entry__agent-paint__workspace', label: 'workspace' }),
      frame(5, 2, { node_id: 'agent-paint', node_status: 'Succeeded' }),
      frame(6, 3, { kind: 'ValueEmitted', node_id: 'agent-paint', label: 'Painted the launch banner.\nIn orange.' }),
      frame(7, 4, { kind: 'ValueEmitted', node_id: 'agent-paint', label: '{"deliverable":"agent-output.md","effort":null,"is_error":false,"model":"fake-1","res' }),
    ];
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionReplay: vi.fn(() => Promise.resolve({ frames })) } });
    render(<ReplayView {...viewProps} session={painted} />);
    const stored = await screen.findByTestId('replay-stored');
    expect(within(stored).getByRole('heading', { name: /Agents/u })).toBeTruthy();
    expect(screen.getByTestId('replay-node-agent-paint').textContent).toBe('Pixel PainterBuild');
    expect([screen.queryByTestId('replay-node-node-start'), screen.queryByTestId('replay-node-entry__agent-paint__workspace')]).toEqual([null, null]);
    expect([screen.getByTestId('replay-value-7').textContent, screen.getByTestId('replay-value-6').textContent]).toEqual(['Pixel Painter · Data', 'Pixel Painter · Painted the launch banner.']);
    const text = stored.textContent;
    expect([/node-|entry__/u.test(text), [...stored.querySelectorAll('li')].some((li) => /^\s*\{/u.test(li.textContent))]).toEqual([false, false]);
    // One list of agents on the page: the record's list is for a replay without stored frames.
    expect(screen.queryByTestId('replay-agents-record')).toBeNull();
  });

  it('words an output by its text, its summary field or what it holds', () => {
    expect([
      replayOutputWords('  First line\nsecond'),
      replayOutputWords('{"summary":"Made the page","n":1}'),
      replayOutputWords('{"a":1,"b":2,"c":3}'),
      replayOutputWords('{"only":true}'),
      replayOutputWords('{"deliverable":"agent-output.md","effort":null,"is_error":false,"mo'),
      replayOutputWords('{"model":"m","result":"Painted \\"it\\" well","usage":{"inp'),
      replayOutputWords('[1,2]'),
      replayOutputWords('workspace'),
      replayOutputWords('skipped'),
    ]).toEqual(['First line', 'Made the page', 'Data · 3 fields', 'Data · 1 field', 'Data', 'Painted "it" well', 'List · 2 items', 'Its work in the project folder', 'Skipped']);
  });

  it('plays and pauses with Space only while the focus is in the replay and not on a control', async () => {
    installClient();
    render(<ReplayView {...viewProps} />);
    await screen.findByTestId('replay-stored');
    const view = screen.getByTestId('session-view-replay');
    const toggle = screen.getByTestId('replay-play-toggle');
    const playing = (): boolean => toggle.textContent.includes('Pause');
    vi.useFakeTimers();
    // Outside the replay nothing happens.
    fireEvent.keyDown(document.body, { key: ' ' });
    expect(playing()).toBe(false);
    view.focus();
    fireEvent.keyDown(view, { key: ' ' });
    expect(playing()).toBe(true);
    fireEvent.keyDown(screen.getByTestId('replay-stored'), { key: ' ' });
    expect(playing()).toBe(false);
    // On a button or a field Space keeps its own meaning.
    fireEvent.keyDown(toggle, { key: ' ' });
    fireEvent.keyDown(screen.getByTestId('replay-scrubber'), { key: ' ' });
    fireEvent.keyDown(view, { key: ' ', ctrlKey: true });
    expect(playing()).toBe(false);
    vi.useRealTimers();
  });

  it('words the sub-agent and process codes in English', () => {
    const subRunOf = (id: string): SubRunRecord => ({ id, invocation_id: 'inv', depth: 1, state: 'done', mode: 'sync', started_at_utc_ms: 1, tokens_incomplete: false });
    const words = (): readonly (string | null)[] => [
      formatSubRunMode('sync'), formatSubRunMode('background'), formatSubRunMode(null), formatProcessKind('cli'), formatProcessKind('package_manager'),
      formatProcessKind(null), formatLeftRunning(true), formatLeftRunning(false), formatMoreProcesses(12), formatMoreProcesses(0),
      formatStartedSubAgents(3), formatStartedSubAgents(1), formatStartedSubAgents(0), formatSubRunTitle({ ...subRunOf('sr_c'), name: null, kind: null }),
      formatSubRunStartedBy({ kind: 'agent' }, 'Agent'), formatSubRunStartedBy({ kind: 'sub_agent', subRun: { ...subRunOf('sr_a'), name: 'reader' } }, 'Agent'),
      formatSubRunStartedBy(null, 'Agent'), formatSubAgentTokens('included_in_parent'), formatSubAgentTokens('not_reported'),
    ];
    expect(words()).toEqual([
      'Waited for', 'Ran beside', null, 'the CLI itself', 'package manager', null, 'Left running', null, '12 more not listed', null,
      'started 3 sub-agents', 'started 1 sub-agent', null, 'Sub-agent', 'Started by Agent', 'Started by reader', null, 'of which sub-agents',
      'sub-agents not reported',
    ]);
  });
});
