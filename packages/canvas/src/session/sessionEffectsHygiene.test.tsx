import { useRef } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CardDependencyEdge,
  ChangeSetEntry,
  ChangeSetRecord,
  ChatMessage,
  FlowConfigFile,
  FlowGraph,
  HandoverRecord,
  PictureRequest,
  Project,
  Session,
  SessionChatsResponse,
  SessionEstimateResponse,
  SessionPipelineResponse,
  SessionRoundsResponse,
  SessionTimelineResponse,
  SessionTurn,
  TurnLineResponse,
} from '@prometheon/contracts';
import {
  createSpec003ApiClient,
  turnRoundFlowEngine,
  useChatStore,
  usePictureRequestStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  ChangeSetsApiClient,
  ChatApiClient,
  DurableEventFrame,
  EstimateApiClient,
  EventStreamClient,
  EventStreamListener,
  PictureRequestApiClient,
} from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ChangeSetReviewPanel } from './ChangeSetReviewPanel';
import { useSessionHandovers } from './ChildHandoversSection';
import { EstimateClientContext, useSessionEstimateRead } from './EstimateRanges';
import { FlowStepLanes } from './NestedFlowSteps';
import { NewSessionModal } from './NewSessionModal';
import { PlanDependencyOverlay } from './PlanDependencyOverlay';
import { PlanView } from './PlanView';
import { useSessionRounds } from './RoundsList';
import { SessionChatDrawer } from './SessionChatDrawer';
import { SessionGraphView } from './SessionGraphView';
import { useTurnLine } from './SessionTurnLine';
import { SessionWorkspace } from './SessionWorkspace';
import { TimelineView } from './TimelineView';

const SUBFLOW_FLOW: FlowConfigFile = {
  schema_version: 1,
  flow_id: 'flw_parent',
  name: 'Parent flow',
  description: '',
  is_template: false,
  engine_class: turnRoundFlowEngine.className,
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 400, y: 0 } },
  turns: [{ id: 'step_1', order_index: 1, title: 'Build', description: '' }],
  inputs: [],
  agents: [],
  loops: [],
  connections: [],
  subflow_nodes: [
    {
      node_id: 'sub_1',
      label: 'Child step',
      flow_id: 'flw_child',
      output_kind: 'Text',
      turn_id: 'step_1',
      position: { x: 150, y: 0 },
    },
  ],
};

function makeChangeSetRecord(id: string, turnId: string, round: number): ChangeSetRecord {
  const sha = 'a'.repeat(40);
  return {
    id,
    session_id: 'ses_cs',
    turn_id: turnId,
    round,
    attempt: 1,
    run_id: 'run_1',
    folder_id: 'fld_1',
    branch: 'prometheon/session-1',
    base_sha: sha,
    head_sha: 'b'.repeat(40),
    review_base_sha: sha,
    node_ids: ['n_dev'],
    commits: [],
    commit_count: 1,
    diff: 'stored',
    recorded_at_utc_ms: 10,
    summary: { files: [{ path: 'src/a.ts', status: 'modified', insertions: 2, deletions: 1 }], insertions: 2, deletions: 1 },
  };
}

function makeTurnLineAnswer(turnId: string): TurnLineResponse {
  return {
    turns: [{
      turn_id: turnId,
      order_index: 0,
      round: 1,
      title: 'Build',
      status: 'Running',
      human_gate: false,
      gate_waiting: false,
      progress: { done: 1, total: 2 },
      facts: [],
      duration_ms: 0,
      tokens: 0,
    }],
    live_turn_id: turnId,
    last_seq: 1,
    agent_names: {},
  };
}

beforeEach(() => {
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [], specs: [] });
  usePictureRequestStore.setState({ bySession: {} });
  useChatStore.setState({ sessions: {}, threads: {} });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [], specs: [] });
  usePictureRequestStore.setState({ bySession: {} });
  useChatStore.setState({ sessions: {}, threads: {} });
});

describe('session effects hygiene (P7-SESSION-EFFECTS-HYGIENE)', () => {
  it('ChangeSetReviewPanel fetches once, avoids refetch loops, re-triggers on status/timestamp/turn changes, and drops stale responses', async () => {
    let resolveFirst: (entries: readonly ChangeSetEntry[]) => void = (): void => {};
    let callCount = 0;
    const listChangeSets = vi.fn((_sessionId: string, turnId: string, round: number): Promise<readonly ChangeSetEntry[]> => {
      callCount += 1;
      if (callCount === 1) {
        return new Promise<readonly ChangeSetEntry[]>((resolve) => {
          resolveFirst = resolve;
        });
      }
      return Promise.resolve([{ record: makeChangeSetRecord(`chs_${turnId}_${String(callCount)}`, turnId, round) }]);
    });
    const listStepComments = vi.fn(() => Promise.resolve([]));
    const client: ChangeSetsApiClient = {
      listChangeSets,
      getChangeSetDiff: vi.fn(),
      listStepComments,
      createStepComment: vi.fn(),
      updateStepComment: vi.fn(),
      deleteStepComment: vi.fn(),
    };

    const turn1: SessionTurn = makeTurn({ id: 'trn_1', session_id: 'ses_cs', round: 1, status: 'Running' });
    const session1: Session = makeSession({ id: 'ses_cs', updated_at_utc_ms: 100, turns: [turn1] });

    const { rerender } = render(<ChangeSetReviewPanel session={session1} turn={turn1} client={client} />);
    expect(listChangeSets).toHaveBeenCalledTimes(1);
    expect(listStepComments).toHaveBeenCalledTimes(1);

    // Unrelated prop wrapper re-render with identical keys must not refetch.
    rerender(<ChangeSetReviewPanel session={{ ...session1, title: 'Renamed' }} turn={{ ...turn1 }} client={client} />);
    expect(listChangeSets).toHaveBeenCalledTimes(1);

    // Updating turn.status re-triggers and supersedes the in-flight first response.
    const turnDone: SessionTurn = { ...turn1, status: 'Done' };
    rerender(<ChangeSetReviewPanel session={session1} turn={turnDone} client={client} />);
    expect(listChangeSets).toHaveBeenCalledTimes(2);
    expect(await screen.findByTestId('change-set-chs_trn_1_2')).toBeTruthy();

    // Resolving the stale first request must NOT overwrite the newer record.
    await act(async () => {
      resolveFirst([{ record: makeChangeSetRecord('chs_stale', 'trn_1', 1) }]);
      await Promise.resolve();
    });
    expect(screen.queryByTestId('change-set-chs_stale')).toBeNull();
    expect(screen.getByTestId('change-set-chs_trn_1_2')).toBeTruthy();

    // Updating session.updated_at_utc_ms re-triggers.
    rerender(<ChangeSetReviewPanel session={{ ...session1, updated_at_utc_ms: 200 }} turn={turnDone} client={client} />);
    await waitFor(() => { expect(listChangeSets).toHaveBeenCalledTimes(3); });
  });

  it('useSessionEstimateRead fetches once, does not loop, and re-triggers when done count, estimate timestamp, or session.id changes', async () => {
    const emptyResponse: SessionEstimateResponse = {
      estimate: { duration_secs: { min: 0, max: 0 }, cards: {}, unestimated_card_ids: [], computed_at_utc_ms: 10 },
      actuals: {},
      appetite_policy: null,
    };
    const sessionFn = vi.fn(() => Promise.resolve(emptyResponse));
    const client: EstimateApiClient = { preRun: vi.fn(), session: sessionFn };

    function Probe(props: { readonly session: Session }): ReactElement {
      const read = useSessionEstimateRead(props.session);
      return <span data-testid="estimate-probe">{read.actuals === null ? 'empty' : 'loaded'}</span>;
    }

    const baseSession = makeSession({
      id: 'ses_est_1',
      cards: [makeCard({ id: 'c1', code: 'C-1', column: 'InProgress' })],
      current_estimate: { duration_secs: { min: 60, max: 120 }, cards: {}, computed_at_utc_ms: 10 },
    });

    const { rerender } = render(
      <EstimateClientContext value={client}><Probe session={baseSession} /></EstimateClientContext>,
    );
    await waitFor(() => { expect(screen.getByTestId('estimate-probe').textContent).toBe('loaded'); });
    expect(sessionFn).toHaveBeenCalledTimes(1);

    // Unrelated session update (same id, same done count, same computed_at_utc_ms) must not refetch.
    rerender(
      <EstimateClientContext value={client}><Probe session={{ ...baseSession, title: 'Updated' }} /></EstimateClientContext>,
    );
    await act(async () => { await Promise.resolve(); });
    expect(sessionFn).toHaveBeenCalledTimes(1);

    // Moving a card to Done re-triggers.
    const doneCardSession = { ...baseSession, cards: [makeCard({ id: 'c1', code: 'C-1', column: 'Done' })] };
    rerender(<EstimateClientContext value={client}><Probe session={doneCardSession} /></EstimateClientContext>);
    await waitFor(() => { expect(sessionFn).toHaveBeenCalledTimes(2); });

    // Switching session.id re-triggers.
    rerender(<EstimateClientContext value={client}><Probe session={{ ...doneCardSession, id: 'ses_est_2' }} /></EstimateClientContext>);
    await waitFor(() => { expect(sessionFn).toHaveBeenCalledTimes(3); });
    expect(sessionFn).toHaveBeenLastCalledWith('ses_est_2');
  });

  it('useSessionRounds fetches once and re-triggers when round, status, or session.id changes', async () => {
    const answer: SessionRoundsResponse = { rounds: [], kept_rounds: 50 };
    const getSessionRounds = vi.fn(() => Promise.resolve(answer));
    const client = { getSessionRounds };

    function Probe(props: { readonly session: Session }): ReactElement {
      const result = useSessionRounds(props.session, true, client);
      return <span data-testid="rounds-probe">{result === null ? 'pending' : 'ready'}</span>;
    }

    const base = makeSession({ id: 'ses_rnd_1', current_round: 1, status: 'Running' });
    const { rerender } = render(<Probe session={base} />);
    await waitFor(() => { expect(screen.getByTestId('rounds-probe').textContent).toBe('ready'); });
    expect(getSessionRounds).toHaveBeenCalledTimes(1);

    rerender(<Probe session={{ ...base, title: 'No round change' }} />);
    await act(async () => { await Promise.resolve(); });
    expect(getSessionRounds).toHaveBeenCalledTimes(1);

    rerender(<Probe session={{ ...base, current_round: 2 }} />);
    await waitFor(() => { expect(getSessionRounds).toHaveBeenCalledTimes(2); });

    rerender(<Probe session={{ ...base, current_round: 2, status: 'Completed' }} />);
    await waitFor(() => { expect(getSessionRounds).toHaveBeenCalledTimes(3); });

    rerender(<Probe session={{ ...base, id: 'ses_rnd_2', current_round: 2, status: 'Completed' }} />);
    await waitFor(() => { expect(getSessionRounds).toHaveBeenCalledTimes(4); });
    expect(getSessionRounds).toHaveBeenLastCalledWith('ses_rnd_2');
  });

  it('useTurnLine fetches once and re-triggers when turn status, active_turn_id, current_round, or session.id changes', async () => {
    const getTurnLine = vi.fn((sessionId: string) => Promise.resolve(makeTurnLineAnswer(`trn_${sessionId}`)));
    const client = { getTurnLine };

    function Probe(props: { readonly session: Session }): ReactElement {
      const line = useTurnLine(props.session, client);
      return <span data-testid="turn-line-probe">{line?.live_turn_id ?? 'none'}</span>;
    }

    const turnA = makeTurn({ id: 'trn_a', session_id: 'ses_tl_1', status: 'Running' });
    const base = makeSession({ id: 'ses_tl_1', status: 'Running', active_turn_id: 'trn_a', current_round: 1, turns: [turnA] });
    const { rerender } = render(<Probe session={base} />);
    await waitFor(() => { expect(screen.getByTestId('turn-line-probe').textContent).toBe('trn_ses_tl_1'); });
    expect(getTurnLine).toHaveBeenCalledTimes(1);

    rerender(<Probe session={{ ...base, title: 'Same turn statuses' }} />);
    await act(async () => { await Promise.resolve(); });
    expect(getTurnLine).toHaveBeenCalledTimes(1);

    rerender(<Probe session={{ ...base, turns: [{ ...turnA, status: 'Done' }] }} />);
    await waitFor(() => { expect(getTurnLine).toHaveBeenCalledTimes(2); });

    rerender(<Probe session={{ ...base, id: 'ses_tl_2', turns: [{ ...turnA, status: 'Done' }] }} />);
    await waitFor(() => { expect(getTurnLine).toHaveBeenCalledTimes(3); });
    expect(getTurnLine).toHaveBeenLastCalledWith('ses_tl_2');
  });

  it('useSessionHandovers fetches once, re-triggers on handover_made and session.status changes, and closes its stream on unmount', async () => {
    const record: HandoverRecord = {
      child_session_id: 'ses_child_1',
      parent_session_id: 'ses_ho_1',
      top_session_id: 'ses_ho_1',
      parent_node_id: 'sub_1',
      parent_round: 1,
      parent_iteration: 1,
      attempt: 1,
      flow_id: 'flw_child',
      status: 'completed',
      values: {},
      deliveries: [],
      assets: [],
      deterministic_note: 'done',
      open_items: [],
      created_at_utc_ms: 1,
    };
    const fetchMock = vi.fn(() => Promise.resolve(new Response(JSON.stringify([record]), { status: 200, headers: { 'Content-Type': 'application/json' } })));
    vi.stubGlobal('fetch', fetchMock);
    vi.stubGlobal('__PROMETHEON_DAEMON_ORIGIN__', 'http://daemon.test');

    let listener: EventStreamListener | null = null;
    const closeSpy = vi.fn(() => { listener = null; });
    const stream: EventStreamClient = {
      openSessionStream: (sessionId, l) => {
        listener = l;
        return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: closeSpy };
      },
      follow: vi.fn(),
      unfollow: vi.fn(),
      subscribeGlobal: () => () => {},
      subscribeInvocation: () => () => {},
      getSessionLastSeq: () => 0,
      getGlobalLastSeq: () => 0,
      closeAll: vi.fn(),
    };
    useSessionStore.setState({ eventStreamClient: stream });

    function Probe(props: { readonly session: Session }): ReactElement {
      const handovers = useSessionHandovers(props.session, false);
      return <span data-testid="handovers-probe">{String(handovers.byChild.size)}</span>;
    }

    const base = makeSession({
      id: 'ses_ho_1',
      status: 'Running',
      launch_snapshot: { flow: SUBFLOW_FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    });
    const { rerender, unmount } = render(<Probe session={base} />);
    await waitFor(() => { expect(screen.getByTestId('handovers-probe').textContent).toBe('1'); });
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Unrelated update must not refetch.
    rerender(<Probe session={{ ...base, title: 'Unchanged status' }} />);
    await act(async () => { await Promise.resolve(); });
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Stream handover_made event re-triggers.
    const frame: DurableEventFrame = {
      seq: 2,
      ts_utc_ms: 2,
      session_id: 'ses_ho_1',
      run_id: null,
      turn_id: null,
      card_id: null,
      node_id: null,
      invocation_id: null,
      top_session_id: null,
      session_path: null,
      stream: 'session',
      eventType: 'handover_made',
      event: { type: 'handover_made' },
    };
    act(() => { listener?.onEvent?.(frame); });
    await waitFor(() => { expect(fetchMock).toHaveBeenCalledTimes(2); });

    // Status change re-triggers.
    rerender(<Probe session={{ ...base, status: 'Completed' }} />);
    await waitFor(() => { expect(fetchMock).toHaveBeenCalledTimes(3); });

    unmount();
    expect(closeSpy).toHaveBeenCalledTimes(1);
  });

  it('TimelineView reads server timeline once on mount (no duplicate read) and re-triggers on session switch even with identical timestamp', async () => {
    const emptyTimeline: SessionTimelineResponse = { lanes: [], arrows: [], marks: [] };
    const getSessionTimeline = vi.fn(() => Promise.resolve(emptyTimeline));
    useSessionStore.setState({
      client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline },
    });

    const viewProps = (session: Session) => ({
      session,
      agents: [],
      flows: [],
      selectedTurnId: null,
      onSelectTurn: vi.fn(),
      onOpenView: vi.fn(),
      visibleViewIds: ['timeline'] as const,
      onAddTurn: vi.fn(),
    });

    const s1 = makeSession({ id: 'ses_tv_1', updated_at_utc_ms: 5000 });
    const { rerender } = render(<TimelineView {...viewProps(s1)} />);
    await waitFor(() => { expect(getSessionTimeline).toHaveBeenCalledTimes(1); });

    // Re-rendering with same session.id and updated_at_utc_ms must NOT re-trigger.
    rerender(<TimelineView {...viewProps({ ...s1, title: 'Same version' })} />);
    await act(async () => { await Promise.resolve(); });
    expect(getSessionTimeline).toHaveBeenCalledTimes(1);

    // Switching session.id with the exact same updated_at_utc_ms MUST re-trigger immediately.
    const s2 = makeSession({ id: 'ses_tv_2', updated_at_utc_ms: 5000 });
    rerender(<TimelineView {...viewProps(s2)} />);
    await waitFor(() => { expect(getSessionTimeline).toHaveBeenCalledTimes(2); });
    expect(getSessionTimeline).toHaveBeenLastCalledWith('ses_tv_2');
  });

  it('PlanView loads owner routes once per folder and re-triggers when folder_bindings or launched flow_id changes', async () => {
    const loadOwnerRoutes = vi.fn(() => Promise.resolve());
    const loadPlan = vi.fn(() => Promise.resolve(null));
    const loadGates = vi.fn(() => Promise.resolve(true));
    useSessionStore.setState({ loadOwnerRoutes, loadPlan, loadGates });

    const baseSession = makeSession({
      id: 'ses_pv_1',
      cards: [makeCard({ id: 'c1', code: 'C-1', folder_id: 'fld_a' })],
      folder_bindings: [{ folder_id: 'fld_a', target_branch: 'main', session_branch: null }],
      launch_snapshot: { flow: SUBFLOW_FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    });

    const propsOf = (session: Session) => ({
      session,
      agents: [],
      flows: [],
      selectedTurnId: null,
      onSelectTurn: vi.fn(),
      onOpenView: vi.fn(),
      visibleViewIds: ['plan'] as const,
      onAddTurn: vi.fn(),
    });

    const { rerender } = render(<PlanView {...propsOf(baseSession)} />);
    await waitFor(() => { expect(loadOwnerRoutes).toHaveBeenCalledTimes(1); });
    expect(loadOwnerRoutes).toHaveBeenCalledWith('ses_pv_1', 'fld_a');

    // Unrelated session update with identical folder/bindings/flow must not re-fetch owner routes.
    rerender(<PlanView {...propsOf({ ...baseSession, title: 'Same bindings' })} />);
    await act(async () => { await Promise.resolve(); });
    expect(loadOwnerRoutes).toHaveBeenCalledTimes(1);

    // Changing folder_bindings re-triggers loadOwnerRoutes.
    rerender(<PlanView {...propsOf({ ...baseSession, folder_bindings: [{ folder_id: 'fld_a', target_branch: 'dev', session_branch: null }] })} />);
    await waitFor(() => { expect(loadOwnerRoutes).toHaveBeenCalledTimes(2); });

    // Changing launched flow_id re-triggers loadOwnerRoutes.
    rerender(<PlanView {...propsOf({
      ...baseSession,
      folder_bindings: [{ folder_id: 'fld_a', target_branch: 'dev', session_branch: null }],
      launch_snapshot: { flow: { ...SUBFLOW_FLOW, flow_id: 'flw_other' }, skipped_step_ids: [], launched_at_utc_ms: 1 },
    })} />);
    await waitFor(() => { expect(loadOwnerRoutes).toHaveBeenCalledTimes(3); });
  });

  it('PlanDependencyOverlay re-measures arrows cleanly when layoutKey changes without looping', () => {
    const edges: readonly CardDependencyEdge[] = [{ prerequisite_code: 'C-1', card_code: 'C-2' }];
    let shiftX = 0;

    function Host(props: { readonly layoutKey: string; readonly edges: readonly CardDependencyEdge[] }): ReactElement {
      const ref = useRef<HTMLDivElement | null>(null);
      return (
        <div ref={ref}>
          <div data-plan-code="C-1" />
          <div data-plan-code="C-2" />
          <PlanDependencyOverlay
            containerRef={ref}
            edges={props.edges}
            layoutKey={props.layoutKey}
            isHighlighted={() => false}
            isRemovable={() => false}
            onRemove={vi.fn()}
          />
        </div>
      );
    }

    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      const code = this.getAttribute('data-plan-code');
      const left = code === 'C-1' ? 10 : code === 'C-2' ? 200 + shiftX : 0;
      return new DOMRect(left, 10, 80, 40);
    });

    const { rerender } = render(<Host layoutKey="group" edges={[]} />);
    rerender(<Host layoutKey="group" edges={edges} />);
    const dBefore = screen.getByTestId('plan-arrow-C-1-C-2').getAttribute('d');
    expect(dBefore).toContain('200');

    shiftX = 120;
    rerender(<Host layoutKey="folder" edges={edges} />);
    const dAfter = screen.getByTestId('plan-arrow-C-1-C-2').getAttribute('d');
    expect(dAfter).toContain('320');
    expect(dAfter).not.toBe(dBefore);
  });

  it('SessionWorkspace picture requests and SessionGraphView held breakpoints load once and re-trigger on key changes', async () => {
    const listPictureRequests = vi.fn((): Promise<PictureRequest[]> => Promise.resolve([]));
    const pictureClient: PictureRequestApiClient = {
      listPictureRequests,
      getPictureRequest: vi.fn(),
      watchedFileUrl: vi.fn(() => ''),
      uploadPicture: vi.fn(),
      pickWatchedFile: vi.fn(),
    };

    const s1 = makeSession({ id: 'ses_pic_1', updated_at_utc_ms: 1000 });
    const { rerender } = render(
      <SessionWorkspace
        session={s1}
        activeTab="summary"
        agents={[]}
        pictureClient={pictureClient}
        eventStreamClient={null}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    await waitFor(() => { expect(listPictureRequests).toHaveBeenCalledTimes(1); });

    // Unrelated render with identical session.id and updated_at_utc_ms does not refetch.
    rerender(
      <SessionWorkspace
        session={{ ...s1, title: 'Same ts' }}
        activeTab="summary"
        agents={[]}
        pictureClient={pictureClient}
        eventStreamClient={null}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    await act(async () => { await Promise.resolve(); });
    expect(listPictureRequests).toHaveBeenCalledTimes(1);

    // Advancing updated_at_utc_ms re-triggers.
    rerender(
      <SessionWorkspace
        session={{ ...s1, updated_at_utc_ms: 2000 }}
        activeTab="summary"
        agents={[]}
        pictureClient={pictureClient}
        eventStreamClient={null}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    await waitFor(() => { expect(listPictureRequests).toHaveBeenCalledTimes(2); });

    cleanup();

    const loadHeldBreakpoints = vi.fn(() => Promise.resolve());
    useSessionStore.setState({ loadHeldBreakpoints, focusedBreakpointId: null });
    const graphSession = makeSession({ id: 'ses_bp_1' });
    const graphView = render(
      <SessionGraphView
        session={graphSession}
        selectedTurnId={null}
        onSelectTurn={vi.fn()}
        onOpenTurnTab={vi.fn()}
        onOpenAddTurn={vi.fn()}
      />,
    );
    await waitFor(() => { expect(loadHeldBreakpoints).toHaveBeenCalledTimes(1); });

    act(() => { useSessionStore.setState({ focusedBreakpointId: 'bkp_focus' }); });
    await waitFor(() => { expect(loadHeldBreakpoints).toHaveBeenCalledTimes(2); });

    graphView.rerender(
      <SessionGraphView
        session={{ ...graphSession, id: 'ses_bp_2' }}
        selectedTurnId={null}
        onSelectTurn={vi.fn()}
        onOpenTurnTab={vi.fn()}
        onOpenAddTurn={vi.fn()}
      />,
    );
    await waitFor(() => { expect(loadHeldBreakpoints).toHaveBeenCalledTimes(3); });
    expect(loadHeldBreakpoints).toHaveBeenLastCalledWith('ses_bp_2');
  });

  it('NestedFlowSteps child timeline reads once on unfold and re-triggers when a new pipeline snapshot arrives', async () => {
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] });
    const makePipeline = (summary: string): SessionPipelineResponse => ({
      top_session_id: 'ses_top_n',
      tree_flows: [{ flow_id: 'flw_child', flow: { ...SUBFLOW_FLOW, flow_id: 'flw_child', subflow_nodes: [] } }],
      nodes: [{
        session: {
          session_id: 'ses_child_n',
          parent_session_id: 'ses_top_n',
          parent_node_id: 'sub_1',
          attempt: 1,
          depth: 1,
          title: 'Child',
          flow_id: 'flw_child',
          status: 'Completed',
          waiting_count: 0,
          cards_count: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          active_ms: 0,
        },
        active_node_ids: [],
        waiting_node_ids: [],
        started_at_utc_ms: 100,
        ended_at_utc_ms: 200,
        summary,
      }],
    });
    let pipelineVersion = 0;
    const getSessionPipeline = vi.fn(() => {
      pipelineVersion += 1;
      return Promise.resolve(makePipeline(`v${String(pipelineVersion)}`));
    });
    const getSessionTimeline = vi.fn((): Promise<SessionTimelineResponse> => Promise.resolve({
      lanes: [{ name: 'Dev', spans: [{ kind: 'Work', label: 'Build', start_utc_ms: 100, end_utc_ms: 200, open: false }] }],
      arrows: [],
      marks: [],
    }));
    useSessionStore.setState({
      client: { ...createSpec003ApiClient('http://daemon.test'), getSessionPipeline, getSessionTimeline },
      watchSession: () => () => {},
    });

    const parentSession = makeSession({
      id: 'ses_top_n',
      launch_snapshot: { flow: SUBFLOW_FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    });

    render(
      <FlowStepLanes
        session={parentSession}
        minMs={0}
        totalRangeMs={1000}
        present={() => ({ label: 'Work', barClass: 'bg-status-success' })}
      />,
    );
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    const lane = screen.getByTestId('timeline-flow-lane-ses_top_n-sub_1');
    const toggleBtn = lane.querySelector('button');
    if (toggleBtn === null) throw new Error('expected disclosure button');
    fireEvent.click(toggleBtn);
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(getSessionTimeline).toHaveBeenCalledTimes(1);
    expect(getSessionTimeline).toHaveBeenCalledWith('ses_child_n');

    // A fresh pipeline event after the throttle gap re-triggers pipeline read, then child timeline read.
    act(() => { useSessionStore.setState({ treeEvents: { ses_top_n: 1 } }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(1_050); });
    expect(getSessionPipeline).toHaveBeenCalledTimes(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(1_050); });
    expect(getSessionTimeline).toHaveBeenCalledTimes(2);
  });

  it('NewSessionModal seeds folders synchronously on project switch so preflight never sends previous project folders', async () => {
    const alphaFolder = {
      id: 'fld_alpha',
      path: '/alpha/repo',
      label: 'Alpha Repo',
      is_primary_output: true,
      access: 'ReadWrite' as const,
      is_writable_on_disk: true,
      is_git_repo: true,
      git_branch: 'main',
      default_target_branch: 'main',
      link_status: 'Ready' as const,
      description: '',
    };
    const projectA: Project = {
      id: 'prj_a',
      name: 'Alpha',
      description: '',
      root_path: '/alpha',
      asset_output_subdir: 'assets',
      linked_folders: [alphaFolder],
      core_instruction: '',
      created_at_utc_ms: 0,
      updated_at_utc_ms: 0,
    };
    const projectB: Project = {
      ...projectA,
      id: 'prj_b',
      name: 'Beta',
      root_path: '/beta',
      linked_folders: [{
        ...alphaFolder,
        id: 'fld_beta',
        path: '/beta/repo',
        label: 'Beta Repo',
      }],
    };
    const flow: FlowGraph = {
      id: 'flw_switch',
      name: 'Switch flow',
      description: '',
      nodes: [],
      edges: [],
      ui_meta: { is_template: false, turns: [] },
    };

    const recordedBodies: Array<{ readonly project_id?: string; readonly selected_folder_ids?: readonly string[] }> = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/api/sessions/preflight') && typeof init?.body === 'string') {
        const parsed: unknown = JSON.parse(init.body);
        if (typeof parsed === 'object' && parsed !== null) {
          const projectId = 'project_id' in parsed && typeof parsed.project_id === 'string' ? parsed.project_id : undefined;
          const folderIds = 'selected_folder_ids' in parsed && Array.isArray(parsed.selected_folder_ids)
            ? parsed.selected_folder_ids.filter((x): x is string => typeof x === 'string')
            : undefined;
          recordedBodies.push({
            ...(projectId !== undefined ? { project_id: projectId } : {}),
            ...(folderIds !== undefined ? { selected_folder_ids: folderIds } : {}),
          });
        }
        return Promise.resolve(new Response(JSON.stringify({
          report: { can_launch: true, skipped_step_ids: [], checks: [] },
          defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
          inputs: [],
        })));
      }
      return Promise.resolve(new Response('[]'));
    }));

    render(
      <NewSessionModal
        isOpen
        projects={[projectA, projectB]}
        defaultProjectId="prj_a"
        agents={[]}
        flows={[flow]}
        spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_switch' } });
    await waitFor(() => { expect(recordedBodies.length).toBeGreaterThanOrEqual(1); });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(recordedBodies[0]).toMatchObject({ project_id: 'prj_a', selected_folder_ids: ['fld_alpha'] });

    fireEvent.change(screen.getByTestId('new-session-project'), { target: { value: 'prj_b' } });
    await waitFor(() => {
      expect(recordedBodies.some((body) => body.project_id === 'prj_b')).toBe(true);
    });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    const betaBodies = recordedBodies.filter((body) => body.project_id === 'prj_b');
    expect(betaBodies.length).toBeGreaterThanOrEqual(1);
    // Every preflight fired for prj_b must already carry fld_beta — never stale fld_alpha.
    for (const body of betaBodies) {
      expect(body.selected_folder_ids).toEqual(['fld_beta']);
    }
  });

  it('SessionChatDrawer does not rewrite feed scrollTop on composer typing, and shows a new message on top without scrolling', async () => {
    const chatId = 'cht_scroll_1';
    const listing: SessionChatsResponse = {
      chats: [{ id: chatId, session_id: 'ses_chat_scroll', title: 'Main', is_default: true, created_at_utc_ms: 1 }],
      mention_targets: [],
      limits: { max_chars: 200, max_attachments: 2, max_attachment_bytes: 1024 },
    };
    const msg1: ChatMessage = {
      id: 'cmg_1',
      chat_id: chatId,
      role: 'user',
      content: 'first',
      attachment_ids: [],
      created_at_utc_ms: 10,
    };
    const client: ChatApiClient = {
      listChats: vi.fn(() => Promise.resolve(listing)),
      createChat: vi.fn(),
      listMessages: vi.fn(() => Promise.resolve({ messages: [msg1] })),
      postMessage: vi.fn(),
    };
    let listener: EventStreamListener | null = null;
    const stream: EventStreamClient = {
      openSessionStream: (sessionId, l) => {
        listener = l;
        return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: () => { listener = null; } };
      },
      follow: vi.fn(),
      unfollow: vi.fn(),
      subscribeGlobal: () => () => {},
      subscribeInvocation: () => () => {},
      getSessionLastSeq: () => 0,
      getGlobalLastSeq: () => 0,
      closeAll: vi.fn(),
    };

    render(<SessionChatDrawer sessionId="ses_chat_scroll" client={client} streamClient={stream} onClose={vi.fn()} />);
    await screen.findByTestId('chat-message-cmg_1');

    const feed = screen.getByTestId('chat-feed');
    let scrollWrites = 0;
    let storedTop = 0;
    Object.defineProperty(feed, 'scrollHeight', { configurable: true, get: () => 400 });
    Object.defineProperty(feed, 'scrollTop', {
      configurable: true,
      get: () => storedTop,
      set: (value: number) => {
        scrollWrites += 1;
        storedTop = value;
      },
    });

    const composer = screen.getByTestId('chat-composer');
    fireEvent.change(composer, { target: { value: 'hello', selectionStart: 5, selectionEnd: 5 } });
    fireEvent.change(composer, { target: { value: 'hello world', selectionStart: 11, selectionEnd: 11 } });
    expect(scrollWrites).toBe(0);

    const msg2: ChatMessage = { ...msg1, id: 'cmg_2', role: 'orchestrator', content: 'reply', created_at_utc_ms: 20 };
    const frame: DurableEventFrame = {
      seq: 2,
      ts_utc_ms: 20,
      session_id: 'ses_chat_scroll',
      run_id: null,
      turn_id: null,
      card_id: null,
      node_id: null,
      invocation_id: null,
      top_session_id: null,
      session_path: null,
      stream: 'session',
      eventType: 'chat_message',
      event: { type: 'chat_message', message: msg2 },
    };
    act(() => { listener?.onEvent?.(frame); });
    await screen.findByTestId('chat-message-cmg_2');
    // Newest on top: a reader at the top sees it come with no scroll at all.
    expect(scrollWrites).toBe(0);
    expect(storedTop).toBe(0);
    expect(within(feed).getAllByTestId(/^chat-message-/).map((el) => el.dataset['testid'])).toEqual(['chat-message-cmg_2', 'chat-message-cmg_1']);
  });
});
