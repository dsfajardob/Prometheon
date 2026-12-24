import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { RenderResult } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { InsideChangedEvent, InvocationRecord, Session, SubRunRecord } from '@prometheon/contracts';
import { createStarterAgents, parseFlowConfigFile, turnRoundFlowEngine, useFlowGraphStore, useRunTelemetryStore } from '@prometheon/domain';
import type { InsideReadState, InvocationInsideRead } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { FlowCanvas } from '../FlowCanvas';
import { createDefaultPluginRegistry } from '../registry';
import { SessionGraphView } from './SessionGraphView';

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

  it.each([[0, 0, null], [3, 3, null], [7, 0, '7']] as const)('counts %i sub-agents at work as %i dots or the number %s, reading nothing', (count, dots, number) => {
    renderGraph();
    setStore(null, { active_subagents: count, working: [] });
    expect(screen.queryAllByTestId(`${ID}-dot`)).toHaveLength(dots);
    expect(screen.queryByTestId(`${ID}-number`)?.textContent ?? null).toBe(number);
    expect(screen.queryByTestId(`${ID}-count`)?.className.includes('tabular-nums') ?? null).toBe(count === 0 ? null : true);
    expect(watch).not.toHaveBeenCalled();
  });

  it('counts a finished run\'s sub-agents from its record before the frame is opened, reading nothing', () => {
    renderGraph({ ...RECORD, sub_agent_count: 4 });
    const dots = screen.getAllByTestId(`${ID}-dot`);
    expect(dots.map((d) => d.getAttribute('data-tone'))).toEqual(['other', 'other', 'other', 'other']);
    expect(screen.getByTestId(`${ID}-open`).getAttribute('aria-label')).toBe('Show the 4 sub-agents of Architect in 1 Build');
    expect(watch).not.toHaveBeenCalled();
    setStore(ready(inside([subRun('sr_1'), subRun('sr_2', { state: 'failed' })])));
    expect(screen.getAllByTestId(`${ID}-dot`).map((d) => d.getAttribute('data-tone'))).toEqual(['done', 'failed']);
  });

  it('colours each dot by its state and pulses only the one at work; a run from before tracing has no mark', () => {
    renderGraph();
    setStore(ready(inside([subRun('sr_1', { state: 'working', ended_at_utc_ms: null }), subRun('sr_2'), subRun('sr_3', { state: 'failed' })])));
    const dots = screen.getAllByTestId(`${ID}-dot`);
    expect(dots.map((d) => d.getAttribute('data-tone'))).toEqual(['working', 'done', 'failed']);
    expect(dots.map((d) => d.className.includes('animate-pulse'))).toEqual([true, false, false]);
    expect(dots.map((d) => /bg-status-(running|success|error)/.exec(d.className)?.[1])).toEqual(['running', 'success', 'error']);
    setStore(ready(inside([], { recorded: false })));
    expect(screen.queryByTestId(`${ID}-count`)).toBeNull();
  });

  it('unfolds two levels over the canvas, counts the deeper ones, and moves no node either way', () => {
    renderGraph();
    setStore(
      ready(inside([
        subRun('sr_a', { name: 'reader', tokens: { input_tokens: 1_000, output_tokens: 200 } }),
        subRun('sr_b', { parent_sub_run_id: 'sr_a', depth: 2, kind: 'checker', state: 'working', ended_at_utc_ms: null }),
        subRun('sr_c', { parent_sub_run_id: 'sr_b', depth: 3 }),
        subRun('sr_d', { parent_sub_run_id: 'sr_c', depth: 4 }),
      ])),
      { active_subagents: 1, working: [{ sub_run_id: 'sr_b', state: { kind: 'tool_call', tool_name: 'Read' }, last_action: 'Read src/app.ts' }] },
    );
    const before = layout();
    expect(before.filter((t) => t.startsWith('translate')).length).toBeGreaterThan(1);
    const frame = openFrame();
    expect(watch).toHaveBeenCalledWith(SESSION_ID, INV);
    const top = within(frame).getByTestId(`${ID}-row-sr_a`);
    expect(within(top).getByText('reader')).toBeTruthy();
    expect(screen.getByTestId(`${ID}-meta-sr_a`).textContent).toBe('Done · 12 s · 1.2k tok');
    const second = within(top).getByTestId(`${ID}-row-sr_b`);
    expect(within(second).getByText('checker')).toBeTruthy();
    expect(screen.getByTestId(`${ID}-meta-sr_b`).textContent).toBe('Working · calling Read');
    expect(within(second).getByText('Read src/app.ts')).toBeTruthy();
    expect(screen.getByTestId(`${ID}-more-sr_b`).textContent).toBe('and 2 more inside');
    expect(screen.queryByTestId(`${ID}-row-sr_c`)).toBeNull();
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

  it.each([
    ['a CLI that does not report', inside([], { cli_reports_sub_agents: false }), 'This CLI does not report its sub-agents'],
    ['a run from before tracing', inside([], { recorded: false }), 'Not recorded for this run'],
    ['a run that started none', inside([]), 'It started no sub-agents'],
  ])('says it in a sentence for %s, with no mark on the node', (_case, value, sentence) => {
    renderGraph();
    setStore(ready(value));
    expect(screen.queryByTestId(`${ID}-count`)).toBeNull();
    openFrame();
    expect(screen.getAllByTestId(`${ID}-notice`).map((el) => el.textContent)).toEqual([sentence]);
  });

  it('says that tokens were not reported in words, never as 0', () => {
    renderGraph();
    setStore(ready(inside([subRun('sr_x', { name: 'reader', tokens: null }), subRun('sr_y', { name: 'writer', tokens: {} })])));
    openFrame();
    expect(screen.getByTestId(`${ID}-meta-sr_x`).textContent).toBe('Done · 12 s · Tokens not reported');
    expect(screen.getByTestId(`${ID}-meta-sr_y`).textContent).toBe('Done · 12 s · Tokens not reported');
  });

  it('closes on Escape with the focus back on the chevron, on a click outside and on unmount, ending its watch each time', () => {
    const view = renderGraph();
    setStore(ready(inside([])));
    const chevron = screen.getByTestId(`${ID}-open`);
    expect(chevron.tagName).toBe('BUTTON');
    expect(chevron.getAttribute('aria-label')).toBe('Show the sub-agents of Architect in 1 Build');
    const frame = openFrame();
    expect(chevron.getAttribute('aria-expanded')).toBe('true');
    expect(document.activeElement).toBe(frame);
    fireEvent.keyDown(frame, { key: 'Escape' });
    expect(screen.queryByTestId(`${ID}-frame`)).toBeNull();
    expect(document.activeElement).toBe(chevron);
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
    renderGraph();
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
