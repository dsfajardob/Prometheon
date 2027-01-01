import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  ChildSessionLink, FlowConfigFile, FlowGraph, FlowSubFlowBindingDef, Project, Session, SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus,
  SessionTimelineResponse, SessionViewProps,
} from '@prometheon/contracts';
import { createSpec003ApiClient, turnRoundFlowEngine, useAttentionStore, useSessionStore } from '@prometheon/domain';
import type { SessionEventHandlers } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { ReplayView } from './ReplayView';
import { TimelineView } from './TimelineView';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring)-(zinc|slate|gray|neutral|black|white)(?:-\d+|\b)|\bdark:|transition-all/i;
const T0 = 1_760_000_000_000;
const at = (s: number): number => T0 + s * 1_000;

function flow(id: string, steps: readonly FlowSubFlowBindingDef[]): FlowConfigFile {
  const graph: FlowGraph = { id, name: id, description: '', nodes: [], edges: [], ui_meta: { is_template: false, turns: [], rounds: [] } };
  return { ...turnRoundFlowEngine.extractConfigFile(graph), subflow_nodes: [...steps] };
}
const step = (nodeId: string, label: string, flowId: string, turnId: string): FlowSubFlowBindingDef =>
  ({ node_id: nodeId, label, flow_id: flowId, output_kind: 'Code', turn_id: turnId, position: { x: 0, y: 0 } });
const TOP_FLOW = flow('flw_top', [step('studio', 'Studio', 'flw_dev', 's1')]);
const DEV_FLOW = flow('flw_dev', [step('qa', 'QA', 'flw_qa', 'd2')]);

function piece(id: string, parent: string | null, nodeId: string | null, status: SessionStatus, from: number, to: number | null, more: Partial<SessionPipelineNodeSummary> = {}): SessionPipelineNodeSummary {
  return {
    session: {
      session_id: id, parent_session_id: parent, parent_node_id: nodeId, depth: parent === null ? 0 : 1, title: id, status, flow_id: parent === null ? 'flw_top' : nodeId === 'qa' ? 'flw_qa' : 'flw_dev',
      waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0,
    },
    active_node_ids: [], waiting_node_ids: [], summary: status, started_at_utc_ms: at(from), ended_at_utc_ms: to === null ? null : at(to), ...more,
  };
}
const PIPELINE: SessionPipelineResponse = {
  top_session_id: 'ses_top',
  tree_flows: [{ flow_id: 'flw_dev', flow: DEV_FLOW }, { flow_id: 'flw_qa', flow: flow('flw_qa', []) }],
  nodes: [
    piece('ses_top', null, null, 'Running', 0, null),
    piece('ses_c1', 'ses_top', 'studio', 'Completed', 10, 40, { card_code: 'C-1' }),
    piece('ses_c2', 'ses_top', 'studio', 'Running', 20, null, { card_code: 'C-2' }),
    piece('ses_g', 'ses_c2', 'qa', 'NeedsYou', 50, null),
  ],
};
const TOP = makeSession({
  id: 'ses_top', title: 'Top', status: 'Running', created_at_utc_ms: at(0), updated_at_utc_ms: at(100),
  launch_snapshot: { flow: TOP_FLOW, skipped_step_ids: [], launched_at_utc_ms: at(0) },
  turns: [makeTurn({ id: 'trn_build', session_id: 'ses_top', step_id: 's1', title: 'Build', status: 'Running', started_at_utc_ms: at(5) })],
});
const lane = (name: string, kind: 'Work' | 'GateWait', from: number, to: number): SessionTimelineResponse['lanes'][number] =>
  ({ name, spans: [{ kind, label: `${name} ${kind}`, start_utc_ms: at(from), end_utc_ms: at(to), open: false }] });
const TIMELINES: Readonly<Record<string, SessionTimelineResponse>> = {
  ses_top: { lanes: [], arrows: [], marks: [] },
  ses_c1: { lanes: [lane('Coder', 'Work', 10, 30), lane('You', 'GateWait', 30, 40)], arrows: [], marks: [] },
  ses_c2: { lanes: [lane('Coder', 'Work', 20, 50), { name: 'Tester', spans: [{ kind: 'Work', label: 'Check', start_utc_ms: at(20), end_utc_ms: at(50), open: false, succeeded: false }] }], arrows: [], marks: [] },
  ses_g: { lanes: [lane('Checker', 'Work', 50, 60)], arrows: [], marks: [] },
};
const CHILD: Session = makeSession({
  id: 'ses_c1', title: 'C-1', status: 'Completed', created_at_utc_ms: at(10), updated_at_utc_ms: at(40),
  turns: [
    makeTurn({ id: 'trn_code', session_id: 'ses_c1', step_id: 'd1', title: 'Code', status: 'Done', started_at_utc_ms: at(10), ended_at_utc_ms: at(30), agents: [makeExec({ agent_name: 'Coder' })] }),
    makeTurn({ id: 'trn_review', session_id: 'ses_c1', order_index: 1, step_id: 'd2', title: 'Review', status: 'Done', started_at_utc_ms: at(30), ended_at_utc_ms: at(40), agents: [makeExec({ agent_name: 'Reviewer' })] }),
  ],
});

const getSessionTimeline = vi.fn(async (id: string) => TIMELINES[id] ?? { lanes: [], arrows: [], marks: [] });
const getSession = vi.fn(async (id: string) => (id === 'ses_c1' ? CHILD : makeSession({ id, turns: [] })));
const noop = (): void => undefined;
const viewProps: SessionViewProps = { session: TOP, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['timeline', 'replay'], onSelectTurn: noop, onOpenView: noop, onAddTurn: noop };
const stateOf = (testId: string): string | null => screen.getByTestId(testId).getAttribute('data-state');

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', () => Promise.reject(new Error('offline')));
  getSessionTimeline.mockClear();
  getSession.mockClear();
  useSessionStore.setState({ client: {
    ...createSpec003ApiClient('http://127.0.0.1:1'), getSessionTimeline, getSession, getSessionPipeline: vi.fn(async () => PIPELINE),
    connectSessionEvents: (_id: string, _h: SessionEventHandlers): (() => void) => noop,
  } });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useAttentionStore.getState().reset(); });

describe('Flows inside in Timeline, Replay and Home (1440x900)', () => {
  it('Timeline draws one lane per flow step that unfolds into its sessions\' agent and gate spans, level by level', async () => {
    const { container } = render(<TimelineView {...viewProps} />);
    await screen.findByTestId('timeline-flow-run-ses_c2');
    expect(screen.queryByText('No timeline spans recorded for this session yet.')).toBeNull();
    expect(screen.getByTestId('timeline-flow-run-ses_c1').getAttribute('data-status')).toBe('Completed');
    // Folded, nothing inside is read.
    expect(getSessionTimeline.mock.calls.map(([id]) => id)).toEqual(['ses_top']);

    fireEvent.click(screen.getByRole('button', { name: 'Studio' }));
    const gate = await screen.findByTestId('timeline-child-span-ses_c1-You-0');
    expect(gate.getAttribute('data-span-kind')).toBe('GateWait');
    expect(gate.className).toContain('repeating-linear-gradient');
    expect(screen.getByTestId('timeline-child-span-ses_c2-Coder-0').getAttribute('aria-label')).toBe('Coder · Work · Coder Work');
    // A run that failed is filled in its tone and says so, as on the session's own lanes.
    const failed = screen.getByTestId('timeline-child-span-ses_c2-Tester-0');
    expect([failed.getAttribute('aria-label'), failed.dataset['tone'], failed.className.includes('bg-status-error')]).toEqual(['Tester · Work · Failed · Check', 'error', true]);
    expect(screen.getByText('Card C-1')).toBeTruthy();

    // The running child's own flow step is a lane of its own, folded until asked.
    expect(screen.queryByTestId('timeline-child-lane-ses_g-Checker')).toBeNull();
    expect(within(screen.getByTestId('timeline-flow-lane-ses_c1-qa')).getByRole('button', { name: 'QA' })).toHaveProperty('disabled', true);
    fireEvent.click(within(screen.getByTestId('timeline-flow-lane-ses_c2-qa')).getByRole('button', { name: 'QA' }));
    expect(await screen.findByTestId('timeline-child-lane-ses_g-Checker')).toBeTruthy();
    expect(FORBIDDEN.test(container.innerHTML)).toBe(false);
  });

  it('Replay unfolds a flow step\'s frame and plays its sessions\' turns and agents on the shared scrubber clock', async () => {
    const { container } = render(<ReplayView {...viewProps} />);
    const scrub = (pct: number): void => { fireEvent.change(screen.getByTestId('replay-scrubber'), { target: { value: String(pct) } }); };
    await screen.findByTestId('replay-flow-light-ses_c1');
    scrub(5);
    expect(stateOf('replay-flow-light-ses_c1')).toBe('pending');
    fireEvent.click(screen.getByRole('button', { name: /Studio/ }));
    await screen.findByTestId('replay-child-turn-trn_code');
    expect(getSession).toHaveBeenCalledWith('ses_c1');
    expect(stateOf('replay-child-turn-trn_code')).toBe('pending');

    scrub(35);
    expect(stateOf('replay-flow-light-ses_c1')).toBe('active');
    expect(stateOf('replay-child-turn-trn_code')).toBe('done');
    expect(stateOf('replay-child-turn-trn_review')).toBe('active');
    expect(stateOf('replay-child-agent-trn_review-Reviewer')).toBe('active');

    scrub(60);
    expect(stateOf('replay-flow-light-ses_c1')).toBe('done');
    expect(stateOf('replay-flow-light-ses_c2')).toBe('active');
    expect(stateOf('replay-child-turn-trn_review')).toBe('done');
    expect(screen.getByTestId('replay-flow-frame-ses_top-studio').textContent).toContain('1/2');
    expect(FORBIDDEN.test(container.innerHTML)).toBe(false);
  });

  it('Home\'s Continue strip shows a top session\'s flow steps as segments of their sessions\' lights', async () => {
    const link = (parent: string, depth: number, node: string): ChildSessionLink => ({
      parent_session_id: parent, top_session_id: 'ses_top', parent_node_id: node, parent_run_key: `n=${node}`, attempt: 1, depth, session_path: ['ses_top'], start_commits: {},
    });
    const project: Project = {
      id: 'prj_1', name: 'calc', description: '', root_path: '/tmp/calc', asset_output_subdir: 'outputs', linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available: true,
    };
    const sessions: Session[] = [
      // Waiting, so listed under Continue (a running one is under Running now only).
      { ...TOP, status: 'NeedsYou' },
      makeSession({ id: 'ses_c1', status: 'Completed', created_at_utc_ms: at(10), child_of: link('ses_top', 1, 'studio') }),
      makeSession({ id: 'ses_c2', status: 'Running', created_at_utc_ms: at(20), child_of: link('ses_top', 1, 'studio') }),
      makeSession({ id: 'ses_g', status: 'NeedsYou', created_at_utc_ms: at(50), child_of: link('ses_c2', 2, 'qa') }),
      makeSession({ id: 'ses_plain', title: 'Plain', status: 'Paused' }),
    ];
    render(<HomeOverviewPage sessions={sessions} agents={[]} projects={[project]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    const segment = screen.getByTestId('home-continue-flow-ses_top-studio');
    expect(segment.getAttribute('aria-label')).toBe('Studio: 1 of 2 done');
    expect(segment.textContent).toBe('1/2');
    expect(segment.className).toContain('tabular-nums');
    expect([...segment.querySelectorAll('[data-status]')].map((dot) => dot.getAttribute('data-status'))).toEqual(['Completed', 'Running']);
    expect(document.querySelectorAll('[data-testid^="home-continue-flow-ses_plain"]')).toHaveLength(0);
    await waitFor(() => { expect(document.body.innerHTML).not.toMatch(FORBIDDEN); });
  });
});
