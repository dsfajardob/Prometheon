import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { RenderResult } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CardTimelineResponse, EphemeralEvent, InsideChangedEvent, InvocationRecord, Session, SessionTimelineResponse, SessionViewProps, SubRunLive, SubRunRecord,
  WatchActiveInvocation, WatchActiveResponse,
} from '@prometheon/contracts';
import {
  createSpec003ApiClient, createStarterAgents, parseFlowConfigFile, parseSessionSummaryResponse, turnRoundFlowEngine, useFlowGraphStore, useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type { EventStreamListener, InsideReadState, InvocationInsideRead, WatchWallStream } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { CardDetailDrawer } from './CardDetailDrawer';
import { FlowCanvas } from '../FlowCanvas';
import { WatchWallPage } from '../pages/WatchWallPage';
import { createDefaultPluginRegistry } from '../registry';
import { ReplayView } from './ReplayView';
import { SessionGraphView } from './SessionGraphView';
import { SessionInvocationContext } from './SessionWorkspace';
import { formatClockTime } from './sessionFormatters';
import { SummaryView } from './SummaryView';
import { TimelineView } from './TimelineView';

const SESSION_ID = 'ses_inside_graph', TURN = 'trn_inside', AGENT = 'agt_arch', INV = 'inv_arch';
const ID = `graph-inside-${TURN}-${AGENT}`;
const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;
const RECORD: InvocationRecord = {
  id: INV, run_id: 'run_inside', node_id: AGENT, agent_id: AGENT, iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 1,
  duration_ms: 20_000, input_tokens: 900, output_tokens: 40, incomplete_metrics: false, turn_id: TURN,
};

const subRun = (id: string, over: Partial<SubRunRecord> = {}): SubRunRecord => ({
  id, invocation_id: INV, depth: 1, state: 'done', mode: 'sync', started_at_utc_ms: 1_000, ended_at_utc_ms: 13_000, tokens_incomplete: false, ...over,
});
const inside = (subRuns: SubRunRecord[], over: Partial<InvocationInsideRead> = {}): InvocationInsideRead => ({
  invocation_id: INV, recorded: true, cli_reports_sub_agents: true, started_while_off: false, sub_runs: subRuns, processes_more: 0, ...over,
});
const ready = (value: InvocationInsideRead): InsideReadState => ({ status: 'ready', inside: value });

const realWatch = useRunTelemetryStore.getState().watchInvocationInside;
let release = vi.fn();
let watch = vi.fn((): (() => void) => release);
let onSelectTurn = vi.fn();

function setStore(read: InsideReadState | null, live: InsideChangedEvent | null = null): void {
  act(() => {
    useRunTelemetryStore.setState({
      insideByInvocationId: read === null ? {} : { [INV]: read }, liveInsideByInvocationId: live === null ? {} : { [INV]: live },
    });
  });
}

function renderGraph(record: InvocationRecord = RECORD): RenderResult {
  const session: Session = makeSession({
    id: SESSION_ID,
    turns: [makeTurn({
      id: TURN, session_id: SESSION_ID, order_index: 0, title: '1 Build', status: 'Done',
      agents: [makeExec({ agent_id: AGENT, agent_name: 'Architect', status: 'Done' })],
    })],
  });
  return render(
    <div style={{ width: 1440, height: 900 }}>
      <SessionGraphView session={session} selectedTurnId={null} onSelectTurn={onSelectTurn} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} invocations={[record]} />
    </div>,
  );
}

const openFrame = (): HTMLElement => { fireEvent.click(screen.getByTestId(`${ID}-open`)); return screen.getByTestId(`${ID}-frame`); };
// Where every node and the viewport sit: the frame must change none of them.
const layout = (): string[] => Array.from(document.querySelectorAll<HTMLElement>('.react-flow__node, .react-flow__viewport')).map((el) => el.style.transform);

describe('sub-agents of a node on the session Graph (INSIDE-07B, 1440x900)', () => {
  beforeEach(() => {
    release = vi.fn();
    watch = vi.fn((): (() => void) => release);
    onSelectTurn = vi.fn();
    useRunTelemetryStore.setState({ watchInvocationInside: watch, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });
  afterEach(() => {
    cleanup();
    useRunTelemetryStore.setState({ watchInvocationInside: realWatch, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });

  it.each([
    [0, undefined, undefined, null],
    [3, undefined, undefined, '3 sub-agents · 3 running'],
    [1, 3, 1, '3 sub-agents · 1 running · 1 failed'],
  ] as const)('says %i at work (of %s, %s failed) in one badge under the row, reading nothing', (active, total, failed, text) => {
    renderGraph();
    setStore(null, { active_subagents: active, working: [], ...(total === undefined ? {} : { total_subagents: total }), ...(failed === undefined ? {} : { failed_subagents: failed }) });
    expect(screen.queryByTestId(`${ID}-open-count`)?.textContent ?? null).toBe(text);
    if (text !== null) {
      const dot = screen.getByTestId(`${ID}-open-dot`);
      expect([dot.getAttribute('data-tone'), dot.className.includes('animate-pulse')]).toEqual(['running', true]);
      expect(screen.getByTestId(`${ID}-open-count`).className).toContain('tabular-nums');
    }
    expect(watch).not.toHaveBeenCalled();
  });

  it('counts a finished run\'s sub-agents from its record before the frame is opened, reading nothing', () => {
    renderGraph({ ...RECORD, sub_agent_count: 4, sub_agents_failed: 1 });
    const badge = screen.getByTestId(`${ID}-open`);
    expect(badge.tagName).toBe('BUTTON');
    expect(screen.getByTestId(`${ID}-open-count`).textContent).toBe('4 sub-agents · 1 failed');
    expect(badge.getAttribute('aria-label')).toBe('Show the sub-agents of Architect in 1 Build: 4 sub-agents, 1 failed');
    const dot = screen.getByTestId(`${ID}-open-dot`);
    expect([dot.getAttribute('data-tone'), dot.className.includes('animate-pulse')]).toEqual(['failed', false]);
    expect(watch).not.toHaveBeenCalled();
    // A read another view keeps is better than the record.
    setStore(ready(inside([subRun('sr_1'), subRun('sr_2')])));
    expect(screen.getByTestId(`${ID}-open-count`).textContent).toBe('2 sub-agents');
    expect(screen.getByTestId(`${ID}-open-dot`).getAttribute('data-tone')).toBe('done');
  });

  it.each([
    ['a CLI that does not report', inside([], { cli_reports_sub_agents: false })],
    ['a run from before tracing', inside([], { recorded: false })],
    ['a run that started none', inside([])],
  ])('shows nothing of sub-agents on the node for %s', (_case, value) => {
    renderGraph();
    setStore(ready(value));
    expect(screen.queryByTestId(`${ID}-mark`)).toBeNull();
    expect(screen.queryByTestId(`${ID}-open`)).toBeNull();
  });

  it('opens their lanes over the canvas, three levels deep with the deeper ones counted, and moves no node either way', () => {
    renderGraph();
    setStore(
      ready(inside([
        subRun('sr_a', { name: 'reader', task: 'Read the layout', tool_calls: 3, tokens: { input_tokens: 1_000, output_tokens: 200 } }),
        subRun('sr_b', { parent_sub_run_id: 'sr_a', depth: 2, kind: 'checker', state: 'working', ended_at_utc_ms: null, started_at_utc_ms: Date.now() - 5_000 }),
        subRun('sr_c', { parent_sub_run_id: 'sr_b', depth: 3, state: 'failed' }),
        subRun('sr_d', { parent_sub_run_id: 'sr_c', depth: 4 }),
      ])),
      { active_subagents: 1, working: [{ sub_run_id: 'sr_b', state: { kind: 'tool_call', tool_name: 'Read' }, last_action: 'Read {"file_path":"src/app.ts"}' }] },
    );
    expect(screen.getByTestId(`${ID}-open-count`).textContent).toBe('4 sub-agents · 1 running · 1 failed');
    const before = layout();
    expect(before.filter((t) => t.startsWith('translate')).length).toBeGreaterThan(1);
    const frame = openFrame();
    expect(watch).toHaveBeenCalledWith(SESSION_ID, INV);
    expect(screen.getByTestId(`${ID}-open`).getAttribute('aria-expanded')).toBe('true');
    expect(within(frame).getByRole('heading').textContent).toBe('Sub-agents of Architect in 1 Build');
    const top = within(frame).getByTestId(`${ID}-row-sr_a`);
    expect(within(top).getByText('reader')).toBeTruthy();
    expect(within(top).getByText('Read the layout')).toBeTruthy();
    expect(screen.getByTestId(`${ID}-meta-sr_a`).textContent).toBe('3 tool calls · 12 s');
    expect(screen.getByTestId(`${ID}-line-sr_a`).textContent).toBe('Done · 1.2k tok');
    const second = within(top).getByTestId(`${ID}-row-sr_b`);
    expect(within(second).getByText('checker')).toBeTruthy();
    expect(screen.getByTestId(`${ID}-line-sr_b`).textContent).toBe('Read src/app.ts');
    expect(screen.getByTestId(`${ID}-meta-sr_b`).textContent).toMatch(/^[56] s$/);
    // Only the one at work pulses; the failed one is said in its colour.
    expect(['sr_a', 'sr_b', 'sr_c'].map((id) => screen.getByTestId(`${ID}-dot-${id}`).className.includes('animate-pulse'))).toEqual([false, true, false]);
    expect(screen.getByTestId(`${ID}-line-sr_c`).className).toContain('text-status-error');
    expect(screen.getByTestId(`${ID}-more-sr_c`).textContent).toBe('and 1 more inside');
    expect(screen.queryByTestId(`${ID}-row-sr_d`)).toBeNull();
    // Read-only and outside the graph: no port, no node of the canvas, no engine word or id as a label.
    expect(frame.closest('.react-flow')).toBeNull();
    expect(frame.querySelector('.react-flow__handle, input, textarea, [draggable="true"]')).toBeNull();
    expect(frame.textContent).not.toMatch(/sr_|inv_|sub-run|invocation|depth/i);
    expect(frame.className).toContain('bg-popover/90');
    expect(TOKEN_VIOLATION.test(document.body.innerHTML)).toBe(false);
    expect(layout()).toEqual(before);
    fireEvent.click(screen.getByTestId(`${ID}-open`));
    expect(screen.queryByTestId(`${ID}-frame`)).toBeNull();
    expect(layout()).toEqual(before);
    expect(onSelectTurn).not.toHaveBeenCalled();
  });

  it('closes on Escape with the focus back on the badge, on a click outside and on unmount, ending its watch each time', () => {
    const view = renderGraph();
    setStore(ready(inside([subRun('sr_1')])));
    const badge = screen.getByTestId(`${ID}-open`);
    const frame = openFrame();
    expect(badge.getAttribute('aria-expanded')).toBe('true');
    expect(document.activeElement).toBe(frame);
    fireEvent.keyDown(frame, { key: 'Escape' });
    expect(screen.queryByTestId(`${ID}-frame`)).toBeNull();
    expect(document.activeElement).toBe(badge);
    expect(release).toHaveBeenCalledTimes(1);

    openFrame();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByTestId(`${ID}-frame`)).toBeNull();
    expect(release).toHaveBeenCalledTimes(2);

    openFrame();
    view.unmount();
    expect(watch).toHaveBeenCalledTimes(3);
    expect(release).toHaveBeenCalledTimes(3);
    expect(onSelectTurn).not.toHaveBeenCalled();
  });

  it('shows one sentence and a way to try again when the read failed', () => {
    renderGraph({ ...RECORD, sub_agent_count: 2 });
    setStore({ status: 'failed', message: 'HTTP 500' });
    const frame = openFrame();
    expect(screen.getByTestId(`${ID}-failed`).textContent).toBe('The sub-agents could not be read.');
    expect(frame.textContent).not.toContain('HTTP 500');
    fireEvent.click(screen.getByTestId(`${ID}-retry`));
    expect(watch).toHaveBeenCalledTimes(2);
    expect(release).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId(`${ID}-frame`)).toBeTruthy();
    expect(onSelectTurn).not.toHaveBeenCalled();
  });

  it('leaves the flow editor node unchanged: the editor shows nothing of sub-agents', () => {
    const agent = createStarterAgents(1_765_000_000_000)[0];
    if (agent === undefined) throw new Error('Expected a starter agent.');
    const config = parseFlowConfigFile({
      schema_version: 1, flow_id: 'flw_inside', name: 'Inside', description: '', is_template: false, template_badge: null,
      engine_class: turnRoundFlowEngine.className, start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
      end_node: { node_id: 'end', label: 'End', position: { x: 600, y: 0 } }, rounds: [], inputs: [], loops: [], connections: [],
      turns: [{ id: 's1', order_index: 1, title: 'Build', description: '', output_name: null, output_kind: null, conversation_turns: null }],
      agents: [{ node_id: 'a', label: agent.name, agent_id: agent.id, turn_id: 's1', round_id: null, parent_loop_id: null, gate_role: null,
        consult_agent_names: null, position: { x: 200, y: 0 } }],
    });
    act(() => { useFlowGraphStore.getState().loadFlow(turnRoundFlowEngine.compileConfigToGraph(config)); });
    render(<div style={{ width: 1440, height: 900 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" /></div>);
    const node = document.querySelector<HTMLElement>('.react-flow__node[data-id="a"]');
    if (node === null) throw new Error('Expected the editor node.');
    const html = node.innerHTML;
    setStore(ready(inside([subRun('sr_a', { state: 'working', ended_at_utc_ms: null })])), { active_subagents: 1, working: [] });
    expect(node.innerHTML).toBe(html);
    expect(screen.getByTestId('flow-canvas').querySelector('[data-testid^="graph-inside-"]')).toBeNull();
    expect(screen.getByTestId('flow-canvas').textContent).not.toMatch(/sub-agent/i);
  });
});

describe('sub-agents in the Timeline and the Replay (INSIDE-08, 1440x900)', () => {
  const T0 = 1_760_000_000_000;
  const at = (s: number): number => T0 + s * 1_000;
  const session: Session = makeSession({
    id: SESSION_ID, created_at_utc_ms: T0, updated_at_utc_ms: at(10),
    turns: [makeTurn({ id: TURN, session_id: SESSION_ID, order_index: 0, title: '1 Build', agents: [makeExec({ agent_id: AGENT, agent_name: 'Architect' })] })],
  });
  const viewProps: SessionViewProps = { session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['timeline', 'replay'], onSelectTurn: vi.fn(), onOpenView: vi.fn(), onAddTurn: vi.fn() };
  const TIMELINE: SessionTimelineResponse = {
    lanes: [
      { name: 'Architect', spans: [{ kind: 'Work', label: 'Plan the app', start_utc_ms: at(1), end_utc_ms: at(6), open: false, invocation_id: INV }] },
      { name: 'Tester', spans: [{ kind: 'Work', label: 'Check it', start_utc_ms: at(6), end_utc_ms: at(8), open: false, invocation_id: 'inv_test' }] },
    ],
    arrows: [{ thread_id: 'th_1', from_lane: 'Architect', to_lane: 'Tester', asked_at_utc_ms: at(2), answered_at_utc_ms: at(3), preview: 'Which port?' }],
    marks: [],
  };
  let storedRuns: SubRunRecord[] = [];
  const storedInside = (id: string): Promise<InvocationInsideRead> => (id === 'inv_bad' ? Promise.reject(new Error('HTTP 500')) : Promise.resolve(inside(storedRuns)));
  const readInside = vi.fn(storedInside);
  function install(): void {
    useSessionStore.setState({
      client: {
        ...createSpec003ApiClient('http://daemon.test'), getInvocationInside: readInside, getSessionTimeline: () => Promise.resolve(TIMELINE),
        getSessionReplay: () => Promise.resolve({ frames: [
          { seq: 1, at_utc_ms: at(0), kind: 'NodeState', round: 1, label: 'Running', node_id: AGENT, node_status: 'Running' },
          { seq: 9, at_utc_ms: at(10), kind: 'NodeState', round: 1, label: 'Succeeded', node_id: AGENT, node_status: 'Succeeded' },
        ] }),
      },
    });
  }
  const withRuns = (records: readonly InvocationRecord[], view: ReactElement): ReactElement => (
    <div style={{ width: 1440, height: 900 }}><SessionInvocationContext value={{ onInspectInvocation: vi.fn(), invocations: records }}>{view}</SessionInvocationContext></div>
  );
  const metaOf = (id: string): string => screen.getByTestId(`timeline-sub-meta-${id}`).textContent ?? '';
  beforeEach(() => {
    watch = vi.fn((): (() => void) => vi.fn());
    readInside.mockReset().mockImplementation(storedInside);
    storedRuns = [];
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
    useRunTelemetryStore.setState({ watchInvocationInside: watch, insideByInvocationId: {}, liveInsideByInvocationId: {} });
    install();
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
    useRunTelemetryStore.setState({ watchInvocationInside: realWatch, insideByInvocationId: {}, liveInsideByInvocationId: {} });
  });

  it('unfolds a run\'s bar into one lane per sub-agent, two levels deep, the deeper ones counted, and moves the arrows with the lanes', async () => {
    const { container } = render(withRuns([{ ...RECORD, sub_agent_count: 5 }], <TimelineView {...viewProps} />));
    const arrow = await screen.findByTestId('timeline-arrow-th_1');
    expect(arrow.style.height).toBe('41px');
    expect(watch).not.toHaveBeenCalled();
    const open = screen.getByTestId('timeline-sub-open-Architect:0');
    expect(open.textContent).toBe('5');
    expect(screen.queryByTestId('timeline-sub-open-Tester:0')).toBeNull();
    fireEvent.click(open);
    expect(watch).toHaveBeenCalledWith(SESSION_ID, INV);
    expect(screen.getByTestId(`timeline-sub-note-${INV}`).textContent).toBe('Reading the sub-agents…');
    setStore(ready(inside([
      subRun('sr_a', { name: 'reader', mode: 'background', started_at_utc_ms: at(2), ended_at_utc_ms: at(5) }),
      subRun('sr_b', { parent_sub_run_id: 'sr_a', depth: 2, kind: 'checker', state: 'stopped_with_run', started_at_utc_ms: at(3), ended_at_utc_ms: at(6) }),
      subRun('sr_c', { parent_sub_run_id: 'sr_b', depth: 3 }),
      subRun('sr_d', { parent_sub_run_id: 'sr_c', depth: 4 }),
      subRun('sr_e', { name: 'writer', state: 'end_not_reported', started_at_utc_ms: at(4), ended_at_utc_ms: at(6) }),
    ])));
    const lanes = Array.from(container.querySelectorAll<HTMLElement>('[data-testid^="timeline-sub-sr_"]'));
    expect(lanes.map((l) => [l.dataset['testid'], l.dataset['level']])).toEqual([['timeline-sub-sr_a', '1'], ['timeline-sub-sr_b', '2'], ['timeline-sub-sr_e', '1']]);
    expect(screen.getByTestId('timeline-sub-mode-sr_a').textContent).toBe('Ran beside');
    expect(screen.queryByTestId('timeline-sub-mode-sr_b')).toBeNull();
    expect(metaOf('sr_a')).toBe(`Done · ${formatClockTime(at(2))}–${formatClockTime(at(5))}`);
    expect(metaOf('sr_b')).toMatch(/^Stopped with its run · .+ · 2 more inside$/);
    expect(metaOf('sr_e')).toMatch(/^End not reported · /);
    expect(screen.getByTestId('timeline-sub-meta-sr_b').className).toContain('tabular-nums');
    for (const id of ['sr_b', 'sr_e']) {
      expect(screen.getByTestId(`timeline-sub-bar-${id}`).className).not.toContain('status-error');
      expect(screen.getByTestId(`timeline-sub-${id}`).textContent).not.toContain('Failed');
    }
    // The Tester's row is now the fifth: the arrow reaches it across the three lanes.
    expect(arrow.style.height).toBe(`${String(4 * 41)}px`);
    expect(TOKEN_VIOLATION.test(container.innerHTML)).toBe(false);
    fireEvent.click(open);
    expect(container.querySelector('[data-testid^="timeline-sub-sr_"]')).toBeNull();
    expect(arrow.style.height).toBe('41px');
  });

  it('draws a session from before tracing exactly as without sub-agents, reading nothing', async () => {
    const draw = async (records: readonly InvocationRecord[]): Promise<string> => {
      const { container } = render(withRuns(records, <TimelineView {...viewProps} />));
      await screen.findByTestId('timeline-arrow-th_1');
      const html = container.innerHTML;
      cleanup();
      return html;
    };
    const before = await draw([]);
    expect(await draw([RECORD, { ...RECORD, id: 'inv_test', sub_agent_count: 0 }])).toBe(before);
    expect(before).not.toContain('timeline-sub-');
    expect(watch).not.toHaveBeenCalled();
  });

  it('replays the stored sub-agents in their stored order, with no live call, at three points in time', async () => {
    storedRuns = [
      subRun('sr_1', { name: 'reader', started_at_utc_ms: at(1), ended_at_utc_ms: at(5) }),
      subRun('sr_2', { name: 'checker', state: 'stopped_with_run', started_at_utc_ms: at(1), ended_at_utc_ms: at(8) }),
      subRun('sr_3', { name: 'writer', depth: 2, parent_sub_run_id: 'sr_1', state: 'end_not_reported', started_at_utc_ms: at(6), ended_at_utc_ms: at(9) }),
    ];
    const records: InvocationRecord[] = [
      { ...RECORD, sub_agent_count: 3 }, { ...RECORD, id: 'inv_bad', agent_id: 'agt_rev', node_id: 'Reviewer', sub_agent_count: 1 },
      { ...RECORD, id: 'inv_none', sub_agent_count: 0 }, { ...RECORD, id: 'inv_old' },
    ];
    const view = render(withRuns(records, <ReplayView {...viewProps} />));
    await screen.findByTestId('replay-sub-failed-inv_bad');
    const picture = (percent: number): string[] => {
      fireEvent.change(screen.getByTestId('replay-scrubber'), { target: { value: String(percent) } });
      return within(screen.getByTestId(`replay-sub-lane-${INV}`)).getAllByRole('listitem')
        .map((li) => `${li.dataset['testid'] ?? ''}=${li.dataset['state'] ?? ''}:${li.textContent ?? ''}`);
    };
    await waitFor(() => { expect(picture(20)).toEqual(['replay-sub-sr_1=working:readerWorking', 'replay-sub-sr_2=working:checkerWorking']); });
    expect(picture(70)).toEqual(['replay-sub-sr_1=done:readerDone', 'replay-sub-sr_2=working:checkerWorking', 'replay-sub-sr_3=working:writerWorking']);
    const end = picture(100);
    expect(end).toEqual(['replay-sub-sr_1=done:readerDone', 'replay-sub-sr_2=stopped_with_run:checkerStopped with its run', 'replay-sub-sr_3=end_not_reported:writerEnd not reported']);
    expect(end.join(' ')).not.toContain('Failed');
    expect(screen.getByTestId('replay-sub-lane-inv_bad').textContent).toBe('ReviewerThe sub-agents of this run could not be read.');
    view.rerender(withRuns(records, <ReplayView {...viewProps} session={{ ...session, updated_at_utc_ms: at(11) }} />));
    expect(readInside.mock.calls.map(([id]) => id)).toEqual([INV, 'inv_bad']);
    expect(watch).not.toHaveBeenCalled();
    expect(TOKEN_VIOLATION.test(document.body.innerHTML)).toBe(false);
  });

  it('keeps at most four reads of stored sub-agents out at once', async () => {
    const answers: Array<() => void> = [];
    readInside.mockImplementation(() => new Promise((resolve) => { answers.push(() => { resolve(inside([])); }); }));
    render(withRuns(['a', 'b', 'c', 'd', 'e'].map((id) => ({ ...RECORD, id: `inv_${id}`, sub_agent_count: 1 })), <ReplayView {...viewProps} />));
    await waitFor(() => { expect(readInside).toHaveBeenCalledTimes(4); });
    await act(async () => { answers[0]?.(); await Promise.resolve(); });
    await waitFor(() => { expect(readInside).toHaveBeenCalledTimes(5); });
  });
});

describe('sub-agents in a card\'s history and in the Summary (INSIDE-08B, 1440x900)', () => {
  const CARD = makeCard({ id: 'crd_in', code: 'C1', title: 'Form checks' });
  const session: Session = makeSession({ id: SESSION_ID, cards: [CARD] });
  const TIMELINE: CardTimelineResponse = { card_id: 'crd_in', iterations: [{ iteration: 1, entries: [
    { seq: 1, at_utc_ms: 1_000, kind: 'Consult', label: 'Asked the Tester', invocation_id: INV },
    { seq: 2, at_utc_ms: 2_000, kind: 'Invocation', label: 'Architect worked', agent_name: 'Architect', invocation_id: INV, succeeded: true, duration_ms: 4_000 },
    { seq: 3, at_utc_ms: 3_000, kind: 'Invocation', label: 'Old run', agent_name: 'Architect', invocation_id: 'inv_old', succeeded: true },
    { seq: 4, at_utc_ms: 4_000, kind: 'Invocation', label: 'Quiet run', agent_name: 'Architect', invocation_id: 'inv_none', succeeded: true },
  ] }] };
  const readInside = vi.fn((_id: string) => Promise.resolve(inside([
    subRun('sr_1', { name: 'reader' }),
    subRun('sr_2', { parent_sub_run_id: 'sr_1', depth: 2, kind: 'checker', state: 'stopped_with_run' }),
    subRun('sr_3', { name: 'writer', state: 'end_not_reported' }),
  ])));
  const summary = (insideRuns?: unknown): unknown => ({
    markdown: '# Inside\n',
    ...(insideRuns === undefined ? {} : { inside: insideRuns }),
    report: {
      session_id: SESSION_ID, title: 'Inside', brief: 'b', status: 'Completed', completed_cards: [], outputs: [], changes: { files: [], insertions: 0, deletions: 0 },
      disagreements: [], send_backs: [], fallbacks: [], agents: [{ agent_name: 'Architect', runs: 1, tokens: 10, duration_ms: 1 }], unfinished: [], deliveries: [], images: [],
    },
  });
  const ARCHITECT = { invocation_id: INV, agent_name: 'Architect', sub_agents: [{ path: ['reader'], state: 'done' }, { path: ['reader', 'checker'], state: 'done' }] };
  beforeEach(() => {
    readInside.mockClear();
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response('{}', { status: 404 }))));
    useSessionStore.setState({ gates: [] });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

  it('adds one entry "started N sub-agents" after each run that had any, which unfolds to their names and end states', async () => {
    const client = { ...createSpec003ApiClient('http://daemon.test'), getCardTimeline: () => Promise.resolve(TIMELINE), getInvocationInside: readInside };
    const runs: InvocationRecord[] = [{ ...RECORD, card_id: 'crd_in', sub_agent_count: 3 }, { ...RECORD, id: 'inv_old' }, { ...RECORD, id: 'inv_none', sub_agent_count: 0 }];
    render(<div style={{ width: 1440, height: 900 }}><CardDetailDrawer session={session} card={CARD} client={client} artifactsClient={null} invocations={runs} onInspectInvocation={vi.fn()} onClose={vi.fn()} /></div>);
    const open = await screen.findByTestId(`card-timeline-sub-open-${INV}`);
    const order = Array.from(screen.getByTestId('card-timeline-iteration-1').querySelectorAll('ol > li')).map((li) => li.getAttribute('data-testid'));
    // Newest first; the sub-agent entry stays right under the line of its run.
    expect(order).toEqual(['card-timeline-entry-4', 'card-timeline-entry-3', 'card-timeline-entry-2', `card-timeline-sub-${INV}`, 'card-timeline-entry-1']);
    expect(open.textContent).toBe('Architect started 3 sub-agents');
    expect(open.getAttribute('aria-expanded')).toBe('false');
    expect(readInside).not.toHaveBeenCalled();
    fireEvent.click(open);
    expect(readInside).toHaveBeenCalledWith(INV);
    const reader = await screen.findByTestId('card-timeline-sub-agent-sr_1');
    expect(within(reader).getByTestId('card-timeline-sub-agent-sr_2').textContent).toBe('checkerStopped with its run');
    expect(reader.firstElementChild?.textContent).toBe('readerDone');
    expect(screen.getByTestId('card-timeline-sub-agent-sr_3').textContent).toBe('writerEnd not reported');
    const list = screen.getByTestId(`card-timeline-sub-list-${INV}`);
    expect(Array.from(list.querySelectorAll('[aria-hidden="true"]')).map((d) => /bg-status-(\w+)/.exec(d.className)?.[1])).toEqual(['success', 'idle', 'idle']);
    expect(list.textContent).not.toMatch(/Failed|sr_|inv_/);
    expect(TOKEN_VIOLATION.test(screen.getByTestId(`card-timeline-sub-${INV}`).innerHTML)).toBe(false);
    fireEvent.click(open);
    expect(screen.queryByTestId(`card-timeline-sub-list-${INV}`)).toBeNull();
  });

  it.each([
    ['a run that left a process running', [{ ...ARCHITECT, left_running: [{ kind: 'server', program: 'vite' }, { kind: 'shell', program: 'shell' }] }],
      ['Architect > reader: Done', 'Architect > reader > checker: Done', 'Architect > server (vite): Left running', 'Architect > shell: Left running']],
    ['runs that left none running', [{ ...ARCHITECT, left_running: [] }, { invocation_id: 'inv_t', agent_name: 'Tester', sub_agents: [{ path: ['…', 'writer'], state: 'failed' }], left_running: [] }],
      ['Architect > reader: Done', 'Architect > reader > checker: Done', 'Tester > … > writer: Failed']],
    ['a session from before tracing', undefined, null],
  ])('the Summary draws what ran inside for %s, from the summary payload', async (_case, insideRuns, lines) => {
    const client = { ...createSpec003ApiClient('http://daemon.test'), getSessionSummary: () => Promise.resolve(parseSessionSummaryResponse(summary(insideRuns))) };
    useSessionStore.setState({ sessions: [session], client });
    render(<div style={{ width: 1440, height: 900 }}><SummaryView session={session} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['summary']} onSelectTurn={vi.fn()} onOpenView={vi.fn()} onAddTurn={vi.fn()} /></div>);
    await screen.findByTestId('summary-agents');
    const section = screen.queryByTestId('summary-inside');
    expect(section === null ? null : within(section).getAllByRole('listitem').map((li) => li.textContent)).toEqual(lines);
    expect(document.body.textContent).toContain(lines === null ? 'Who did what' : 'Sub-agents and processes');
    if (lines === null) expect(document.body.textContent).not.toMatch(/Left running|sub-agent/i);
    if (section !== null) expect(TOKEN_VIOLATION.test(section.innerHTML)).toBe(false);
  });
});

describe('sub-agents on the Watch wall (INSIDE-08C, 1440x900)', () => {
  const runner = (n: number): WatchActiveInvocation => ({
    session_id: 'ses_wall', session_title: 'Login', project_name: 'P', agent_name: `Agent ${String(n)}`, elapsed_ms: 1_000, state: { kind: 'writing' },
    running: { invocation_id: `inv_w${String(n)}`, node_id: 'dev', agent_id: `agt_${String(n)}`, started_at_utc_ms: 1_000 + n },
  });
  const sub = (id: string, lastAction: string | null, state: SubRunLive['state'] = { kind: 'thinking' }): SubRunLive => ({ sub_run_id: id, state, last_action: lastAction });
  let follows = new Map<string, EventStreamListener>(), globals: EventStreamListener[] = [];
  const stream: WatchWallStream = {
    subscribeGlobal: (listener) => { globals.push(listener); return (): void => { globals.splice(globals.indexOf(listener), 1); }; },
    subscribeInvocation: (id, listener) => { follows.set(id, listener); return (): void => { follows.delete(id); }; },
  };
  const send = (id: string, payload: EphemeralEvent['payload']): void => {
    act(() => { follows.get(id)?.onEphemeral?.({ seq: 1, ts_utc_ms: 0, invocation_id: id, payload }); });
  };
  const changed = (id: string, active: number, working: SubRunLive[]): void => { send(id, { type: 'inside_changed', active_subagents: active, working }); };
  const finished = (id: string): void => {
    act(() => {
      globals[0]?.onEvent?.({
        seq: 1, ts_utc_ms: 0, session_id: null, run_id: null, turn_id: null, card_id: null, node_id: null,
        invocation_id: id, top_session_id: null, session_path: null, stream: 'session', eventType: 'invocation_finished', event: {},
      });
    });
  };
  async function renderWall(count: number): Promise<() => Promise<WatchActiveResponse>> {
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => Promise.resolve({ invocations: Array.from({ length: count }, (_, i) => runner(i + 1)) }));
    render(
      <div style={{ width: 1440, height: 900 }}>
        <WatchWallPage reader={{ getWatchActive }} stream={stream} apiBaseUrl="http://127.0.0.1:0" secondScreen={false} onSecondScreenChange={vi.fn()} />
      </div>,
    );
    await screen.findByTestId('wall-tile-inv_w1');
    return getWatchActive;
  }
  const header = (): string => screen.getByTestId('wall-at-work').textContent ?? '';
  beforeEach(() => { follows = new Map(); globals = []; });
  afterEach(() => { cleanup(); });

  it('counts each tile\'s sub-agents with their three latest lines, and the header, from the frames alone; an ended run clears its count', async () => {
    const getWatchActive = await renderWall(2);
    expect(header()).toBe('2 agents at work');
    expect(screen.queryByTestId('wall-subagents-inv_w1')).toBeNull();

    changed('inv_w1', 4, [
      sub('s1', 'Read {"path":"src/old.ts"}'), sub('s2', 'Grep {"pattern":"login","path":"src"}'),
      sub('s3', null, { kind: 'tool_call', tool_name: 'Edit' }), sub('s4', null, { kind: 'starting' }),
    ]);
    expect(screen.getByTestId('wall-subagents-inv_w1').textContent).toBe('4 sub-agents · 4 running');
    const lines = [...screen.getByTestId('wall-subagent-lines-inv_w1').children].map((line) => line.textContent);
    expect(lines).toEqual(['Grep "login" in src', 'Working, calling Edit', 'Starting']);
    expect(header()).toBe('2 agents at work, with 4 sub-agents');

    changed('inv_w2', 1, [sub('s9', 'Bash ls')]);
    expect(screen.getByTestId('wall-subagents-inv_w2').textContent).toBe('1 sub-agent · 1 running');
    expect(header()).toBe('2 agents at work, with 5 sub-agents');
    expect([screen.getByTestId('wall-at-work'), screen.getByTestId('wall-subagents-inv_w1-count')].every((el) => el.classList.contains('tabular-nums'))).toBe(true);

    // The run that ended takes its count with it; one with none left shows nothing of them.
    finished('inv_w1');
    expect(screen.queryByTestId('wall-tile-inv_w1')).toBeNull();
    expect(header()).toBe('1 agent at work, with 1 sub-agent');
    changed('inv_w2', 0, []);
    expect(header()).toBe('1 agent at work');
    expect(screen.queryByTestId('wall-subagents-inv_w2')).toBeNull();
    expect(screen.queryByTestId('wall-subagent-lines-inv_w2')).toBeNull();
    // The wall was read once, at its start: nothing is read per tile.
    expect(getWatchActive).toHaveBeenCalledTimes(1);
  });

  it('says the header count covers the tiles shown when more agents are listed below, without following them', async () => {
    await renderWall(13);
    changed('inv_w1', 2, [sub('s1', 'Bash ls'), sub('s2', null)]);
    expect(header()).toBe('13 agents at work, with 2 sub-agents in the 12 shown');
    expect(screen.getByTestId('wall-row-inv_w13')).toBeTruthy();
    expect([follows.size, follows.has('inv_w13')]).toEqual([12, false]);
  });

  it('names each sub-agent at work with its task and how long it runs, and counts the failed ones', async () => {
    await renderWall(1);
    send('inv_w1', {
      type: 'inside_changed', active_subagents: 1, total_subagents: 3, failed_subagents: 1,
      working: [{ sub_run_id: 's1', state: { kind: 'thinking' }, label: 'Explore', task: 'List the sound cues', started_at_utc_ms: Date.now() - 65_000 }],
    });
    expect(screen.getByTestId('wall-subagents-inv_w1').textContent).toBe('3 sub-agents · 1 running · 1 failed');
    expect(screen.getByTestId('wall-subagent-s1').textContent).toMatch(/^ExploreList the sound cues1:0[3-7]$/);
    // Its last action, once it has one, says more than its task.
    send('inv_w1', {
      type: 'inside_changed', active_subagents: 1, total_subagents: 3, failed_subagents: 1,
      working: [{ sub_run_id: 's1', state: { kind: 'tool_call', tool_name: 'Read' }, label: 'Explore', task: 'List the sound cues', last_action: 'Read {"file_path":"src/level.rs"}' }],
    });
    expect(screen.getByTestId('wall-subagent-s1').textContent).toBe('ExploreRead src/level.rs');
  });

  it('keeps the tile still as the lines come and go, in the design tokens only', async () => {
    await renderWall(1);
    send('inv_w1', { type: 'text_delta', text: 'step one\nstep two' });
    const tail = screen.getByTestId('wall-tail-inv_w1');
    changed('inv_w1', 1, [sub('s1', 'Bash ls')]);
    const slot = screen.getByTestId('wall-subagent-lines-inv_w1');
    changed('inv_w1', 3, [sub('s1', 'Bash ls'), sub('s2', null), sub('s3', null)]);
    // A slot of three lines' height from the first line on, above a tail held to its newest line.
    expect(screen.getByTestId('wall-subagent-lines-inv_w1')).toBe(slot);
    expect(slot.children).toHaveLength(3);
    expect(slot.className.split(' ')).toEqual(expect.arrayContaining(['h-12', 'shrink-0', 'leading-4', 'overflow-hidden', 'text-muted-foreground']));
    expect(screen.getByTestId('wall-tail-inv_w1')).toBe(tail);
    expect(tail.className.split(' ')).toEqual(expect.arrayContaining(['flex-col', 'justify-end']));
    expect(tail.textContent).toContain('step two');
    // Each line keeps its height in the column: a short tile drops its oldest lines instead.
    expect([...tail.children].map((line) => line.className.split(' ').includes('shrink-0'))).toEqual([true, true]);
    expect(slot.nextElementSibling).toBe(tail);
    expect(TOKEN_VIOLATION.test(screen.getByTestId('wall-tile-inv_w1').outerHTML)).toBe(false);
  });
});
