import { useState } from 'react';
import type { ReactElement } from 'react';
import { getViewportForBounds } from '@xyflow/react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  AttemptEnd,
  CardMoveReason,
  FlowConfigFile,
  HarnessOverview,
  InvocationDetailResponse,
  InvocationRecord,
  Session,
  SessionStatus,
  TurnId,
} from '@prometheon/contracts';
import {
  createEventStreamClient,
  createSpec003ApiClient,
  createStarterAgents,
  parseSession,
  parseSessionEventFrame,
  useAgentRosterStore,
  useAttentionStore,
  useNavigationStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  AttentionRow,
  ConversationsApiClient,
  ConversationsListing,
  DurableEventFrame,
  EventStreamClient,
  EventStreamListener,
  EventWebSocketLike,
  SessionEventHandlers,
} from '@prometheon/domain';
import { ConversationsClientContext } from './ConversationThreadsPanel';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { SessionWorkspace } from './SessionWorkspace';
import { TurnView } from './TurnView';
import {
  makeCard,
  makeExec,
  makeSession,
  makeTurn,
} from '@prometheon/domain/testing';
import { BoardView, lastMoveAddsSomething, moveReasonWords } from './BoardView';
import { STEP_CARD_MIN_HEIGHT } from './graph/StepCardBack';
import {
  GRAPH_CANVAS_MAX_HEIGHT,
  GRAPH_CANVAS_MIN_HEIGHT,
  GRAPH_COLUMN_SPACING,
  GRAPH_FIT_MAX_ZOOM,
  GRAPH_FIT_MIN_ZOOM,
  GRAPH_FIT_PADDING,
  GRAPH_ORIGIN_X,
  GRAPH_ORIGIN_Y,
  GRAPH_ROW_SPACING,
  GRAPH_TURN_CARD_WIDTH,
  SessionGraphView,
  buildSessionGraphTopology,
  consultsAskedNow,
  fittedCanvasHeight,
  keepMeasuredSizes,
  withKeptLayout,
} from './SessionGraphView';

function makeStarterCalcSession(): Session {
  const t0 = 1_765_000_000_000;
  const sessionId = 'ses_01JCALC_ROUND3';

  return makeSession({
    id: sessionId,
    status: 'NeedsYou',
    current_round: 3,
    active_turn_id: 'trn_calc_4',
    turns: [
      makeTurn({
        id: 'trn_calc_1',
        session_id: sessionId,
        order_index: 0,
        round: 0,
        title: '1 Spec',
        agents: [
          makeExec({
            agent_id: 'agt_starter_pm',
            agent_name: 'PM',
            agent_role: 'Product',
            tokens: { input_tokens: 10_200, output_tokens: 2_400 },
            consult_targets: ['Architect'],
          }),
          makeExec({
            agent_id: 'agt_starter_architect',
            agent_name: 'Architect',
            model_label: 'claude-opus-4-6',
            tokens: { input_tokens: 8_200, output_tokens: 1_700 },
          }),
        ],
        outputs: [
          {
            id: 'out_calc_spec',
            label: 'Calculator & Plot Spec',
            kind: 'Text',
            summary: 'Spec summary.',
            card_code: null,
            branch_or_path: 'docs/calculator-spec.md',
            status_badge: 'Ready',
            asset_hash: null,
            created_at_utc_ms: t0,
          },
        ],
      }),
      makeTurn({
        id: 'trn_calc_2',
        session_id: sessionId,
        order_index: 1,
        round: 0,
        title: '2 Planning',
        agents: [
          makeExec({
            agent_id: 'agt_starter_architect',
            agent_name: 'Architect',
            tokens: { input_tokens: 24_000, output_tokens: 6_800 },
            consult_targets: ['Backend Dev', 'Frontend Dev'],
          }),
        ],
      }),
      makeTurn({
        id: 'trn_calc_r1',
        session_id: sessionId,
        order_index: 2,
        round: 1,
        title: 'R1 Core Engine & Keypad',
        loop_label: 'dev-loop',
        tokens: { input_tokens: 41_500, output_tokens: 14_200 },
        agents: [
          makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev' }),
          makeExec({ agent_id: 'agt_starter_frontend', agent_name: 'Frontend Dev' }),
        ],
      }),
      makeTurn({
        id: 'trn_calc_r2',
        session_id: sessionId,
        order_index: 3,
        round: 2,
        title: 'R2 Graphics Plotter',
        loop_label: 'dev-loop',
        tokens: { input_tokens: 52_000, output_tokens: 18_900 },
        agents: [
          makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev' }),
          makeExec({
            agent_id: 'agt_starter_frontend',
            agent_name: 'Frontend Dev',
            tokens: { input_tokens: 28_000, output_tokens: 10_500 },
          }),
        ],
        outputs: [
          {
            id: 'out_calc_r2',
            label: 'Round 2 commits (C-8..C-15)',
            kind: 'Code',
            summary: 'Delivered plotter.',
            card_code: 'C-15',
            branch_or_path: 'feat/calc-r2',
            status_badge: 'Merged',
            asset_hash: null,
            created_at_utc_ms: t0,
          },
        ],
      }),
      makeTurn({
        id: 'trn_calc_3',
        session_id: sessionId,
        order_index: 4,
        round: 3,
        title: '3 Implementation',
        loop_label: 'dev-loop',
        tokens: { input_tokens: 36_400, output_tokens: 11_600 },
        agents: [
          makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev' }),
          makeExec({ agent_id: 'agt_starter_frontend', agent_name: 'Frontend Dev' }),
          makeExec({ agent_id: 'agt_starter_qa', agent_name: 'QA', agent_role: 'Qa' }),
        ],
      }),
      makeTurn({
        id: 'trn_calc_4',
        session_id: sessionId,
        order_index: 5,
        round: 3,
        title: '4 Review',
        human_gate: true,
        status: 'WaitingForYou',
        agents: [
          makeExec({
            agent_id: 'agt_starter_qa',
            agent_name: 'QA',
            agent_role: 'Qa',
            status: 'WaitingForYou',
          }),
        ],
      }),
      makeTurn({
        id: 'trn_calc_5',
        session_id: sessionId,
        order_index: 6,
        round: 3,
        title: '5 Integration',
        loop_label: 'dev-loop',
        status: 'Pending',
        agents: [makeExec({ agent_name: 'Orchestrator', status: 'Pending' })],
      }),
    ],
  });
}

function GraphHarness(props: {
  readonly session: Session;
  readonly initialTurnId?: TurnId | null;
  readonly onSelectTurnSpy?: (turnId: TurnId) => void;
  readonly onOpenTurnTabSpy?: (turnId: TurnId) => void;
  readonly onOpenAddTurnSpy?: () => void;
}): ReactElement {
  const {
    session,
    initialTurnId = session.turns[0]?.id ?? null,
    onSelectTurnSpy,
    onOpenTurnTabSpy,
    onOpenAddTurnSpy,
  } = props;
  const [selectedTurnId, setSelectedTurnId] = useState<TurnId | null>(
    initialTurnId,
  );

  return (
    <SessionGraphView
      session={session}
      selectedTurnId={selectedTurnId}
      onSelectTurn={(turnId) => {
        setSelectedTurnId(turnId);
        onSelectTurnSpy?.(turnId);
      }}
      onOpenTurnTab={(turnId) => {
        onOpenTurnTabSpy?.(turnId);
      }}
      onOpenAddTurn={() => {
        onOpenAddTurnSpy?.();
      }}
    />
  );
}

describe('SessionGraphView layout & interactivity (1440x900)', () => {
  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('positions Turn, Gate, Start, and End nodes without horizontal overlap and routes talk lines on dedicated bottom handles', () => {
    const session = makeStarterCalcSession();
    const topology = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: session.turns[0]?.id ?? null,
      heatMode: 'none',
      showTalkLines: true,
      onInspect: () => {},
      onInspectAgent: () => {},
    });

    const startNode = topology.nodes.find((n) => n.id === 'graph-start');
    expect(startNode?.position).toEqual({ x: 24, y: 120 });

    const turnNodes = topology.nodes.filter((n) => n.type === 'graph-turn');
    expect(turnNodes).toHaveLength(session.turns.length);
    // The graph invents no gates: only turns, Start and End are nodes.
    expect(topology.nodes).toHaveLength(session.turns.length + 2);

    for (const node of topology.nodes) {
      expect(node.style).toEqual({
        background: 'transparent',
        border: 'none',
        padding: 0,
      });
    }

    for (const turnNode of turnNodes) {
      expect(turnNode.draggable).toBe(true);
    }
    expect(GRAPH_ROW_SPACING).toBe(430);

    // Verify End node sits 150px past the final turn column
    const endNode = topology.nodes.find((n) => n.id === 'graph-end');
    const lastTurnNode = turnNodes[turnNodes.length - 1];
    expect(endNode).toBeDefined();
    expect(lastTurnNode).toBeDefined();
    if (endNode !== undefined && lastTurnNode !== undefined) {
      expect(endNode.position.x).toBe(
        lastTurnNode.position.x + GRAPH_TURN_CARD_WIDTH + 150,
      );
      expect(lastTurnNode.position.x).toBeGreaterThanOrEqual(GRAPH_ORIGIN_X);
      expect(GRAPH_COLUMN_SPACING - GRAPH_TURN_CARD_WIDTH).toBe(150);
    }

    // Verify talk-* edges use talk-out -> talk-in and conversational violet curve for the inspected turn
    const talkEdges = topology.edges.filter((e) => e.id.startsWith('talk-'));
    expect(talkEdges.length).toBeGreaterThan(0);
    for (const talkEdge of talkEdges) {
      expect(talkEdge.type).toBe('default');
      expect(talkEdge.sourceHandle).toBe('talk-out');
      expect(talkEdge.targetHandle).toBe('talk-in');
      expect(talkEdge.label).toBeUndefined();
      expect(talkEdge.style?.stroke).toBe('var(--status-accent)');
      expect(talkEdge.style?.strokeOpacity).toBe(0.55);
      expect(talkEdge.style?.strokeWidth).toBe(1.4);
      expect(talkEdge.style?.strokeDasharray).toBe('4 4');
    }

    const forwardEdges = topology.edges.filter(
      (e) => e.id.startsWith('edge-') && e.id !== 'edge-loop-next-round',
    );
    expect(forwardEdges.length).toBeGreaterThan(0);
    for (const forwardEdge of forwardEdges) {
      expect(forwardEdge.type).toBe('smoothstep');
      expect(forwardEdge.sourceHandle).toBe('out');
      expect(forwardEdge.targetHandle).toBe('in');
    }
  });

  it('highlights only the selected turn slice on one unchanged graph (TURN-05)', () => {
    const session = makeStarterCalcSession();
    const build = (selectedTurnId: TurnId) =>
      buildSessionGraphTopology({
        session,
        filterMode: 'ALL',
        selectedTurnId,
        heatMode: 'none',
        showTalkLines: false,
        onInspect: () => {},
        onInspectAgent: () => {},
      });
    const shape = (t: ReturnType<typeof build>) => ({
      nodes: t.nodes.map((n) => [n.id, n.position.x, n.position.y]),
      edges: t.edges.map((e) => [e.id, e.source, e.target]),
    });
    const ids = session.turns.map((t) => t.id);
    const first = build(ids[0] ?? '');
    for (const turnId of ids) {
      const topology = build(turnId);
      expect(shape(topology)).toEqual(shape(first));
      const sliceId = `graph-turn-${turnId}`;
      for (const node of topology.nodes) {
        if (node.type === 'graph-turn') {
          expect(node.data.highlighted).toBe(node.id === sliceId);
          expect(node.data.dimmed).toBe(false);
        }
      }
      for (const edge of topology.edges) {
        const inSlice = edge.source === sliceId || edge.target === sliceId;
        expect(edge.style?.stroke === 'var(--edge-active)').toBe(inSlice);
      }
    }
  });

  it('selects individual agents inside a Turn node and populates the interactive Turn & Agent Detail Panel', () => {
    const session = makeStarterCalcSession();
    const onSelectTurnSpy = vi.fn<(turnId: TurnId) => void>();
    const onOpenTurnTabSpy = vi.fn<(turnId: TurnId) => void>();
    const onOpenAddTurnSpy = vi.fn<() => void>();

    render(
      <GraphHarness
        session={session}
        initialTurnId="trn_calc_r1"
        onSelectTurnSpy={onSelectTurnSpy}
        onOpenTurnTabSpy={onOpenTurnTabSpy}
        onOpenAddTurnSpy={onOpenAddTurnSpy}
      />,
    );

    // Click Architect inside Turn 1 (1 Spec)
    const architectBtn = screen.getByTestId(
      'graph-turn-agent-trn_calc_1-agt_starter_architect',
    );
    fireEvent.click(architectBtn);

    expect(onSelectTurnSpy).toHaveBeenCalledWith('trn_calc_1');

    const detailPanel = screen.getByTestId('graph-agent-detail-panel');
    expect(detailPanel.textContent).toContain('Architect');
    expect(detailPanel.textContent).toContain('claude-opus-4-6');
    expect(detailPanel.textContent).toContain('8,200 in / 1,700 out');
    expect(detailPanel.textContent).toContain('Calculator & Plot Spec');

    // Click PM inside Turn 1 (1 Spec) -> displays PM metrics & interactive consult target chip
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_1-agt_starter_pm'),
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '10,200 in / 2,400 out',
    );
    const consultChip = screen.getByTestId('graph-consult-target-Architect');
    fireEvent.click(consultChip);

    // Jumping via consult chip selects 2 Planning (trn_calc_2) where Architect consults Backend Dev & Frontend Dev
    expect(onSelectTurnSpy).toHaveBeenCalledWith('trn_calc_2');
    expect(
      screen.getByTestId('graph-inspector-strip').textContent,
    ).toContain('2 Planning');
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '24,000 in / 6,800 out',
    );
    expect(
      screen.getByTestId('graph-consult-target-Backend Dev'),
    ).toBeDefined();
    expect(
      screen.getByTestId('graph-consult-target-Frontend Dev'),
    ).toBeDefined();

    // Quick actions in inspector strip
    fireEvent.click(screen.getByRole('button', { name: /Open in Turn tab/i }));
    expect(onOpenTurnTabSpy).toHaveBeenCalledWith('trn_calc_2');

    fireEvent.click(screen.getByTestId('graph-inspector-menu'));
    fireEvent.click(
      screen.getByRole('menuitem', { name: /Add follow-up turn/i }),
    );
    expect(onOpenAddTurnSpy).toHaveBeenCalledTimes(1);

    // A step opens the step panel, not its top agent; the chips open an agent's panel.
    fireEvent.click(screen.getByTestId('graph-node-trn_calc_r2'));
    expect(screen.getByTestId('graph-step-panel')).toBeDefined();
    expect(screen.queryByTestId('graph-agent-detail-panel')).toBeNull();
    expect(screen.getByTestId('graph-inspector-step-chip').getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(
      screen.getByTestId('graph-inspector-agent-chip-agt_starter_frontend'),
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '28,000 in / 10,500 out',
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      'Round 2 commits (C-8..C-15)',
    );
  });

  it('opens a step on its step panel, with one chip for the step and one for each agent, even a lone one', () => {
    const lone = makeSession({
      id: 'ses_lone', turns: [makeTurn({ id: 'trn_doc', session_id: 'ses_lone', title: 'Docs', status: 'Done', agents: [makeExec({ agent_id: 'agt_doc', agent_name: 'Doc Writer', status: 'Done' })] })],
    });
    render(<GraphHarness session={lone} />);
    const strip = screen.getByTestId('graph-inspector-strip');
    expect(within(strip).getByTestId('graph-inspector-step-chip').getAttribute('aria-pressed')).toBe('true');
    expect(within(strip).getByTestId('graph-step-panel')).toBeDefined();
    expect(within(strip).queryByTestId('graph-agent-detail-panel')).toBeNull();
    fireEvent.click(within(strip).getByTestId('graph-inspector-agent-chip-agt_doc'));
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain('Doc Writer');
    fireEvent.click(within(strip).getByTestId('graph-inspector-step-chip'));
    expect(screen.queryByTestId('graph-agent-detail-panel')).toBeNull();
    cleanup();

    const pair = makeSession({
      id: 'ses_pair', turns: [makeTurn({ id: 'trn_pair', session_id: 'ses_pair', title: 'Build', status: 'Done', agents: [
        makeExec({ agent_id: 'agt_doc', agent_name: 'Doc Writer', status: 'Done', model_label: 'model-doc' }),
        makeExec({ agent_id: 'agt_dev', agent_name: 'Developer', status: 'Done', model_label: 'model-dev' }),
      ] })],
    });
    render(<GraphHarness session={pair} />);
    expect(screen.getByRole('group', { name: 'Agents' })).toBeDefined();
    expect(screen.getByTestId('graph-inspector-agent-chip-agt_doc').getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_dev'));
    expect(screen.getByTestId('graph-inspector-agent-chip-agt_dev').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain('model-dev');
  });

  it('supports Round & Turn filter pills, heat overlay, talk-line toggle, Tidy reset, Follow/Fit controls, and Graph/List switch', () => {
    const session = makeStarterCalcSession();
    render(<GraphHarness session={session} />);

    // Round filter pill (R3 dims non-R3 turns)
    fireEvent.click(screen.getByTestId('graph-filter-round-3'));
    const turn1Node = screen.getByTestId('graph-node-trn_calc_1');
    const turn3Node = screen.getByTestId('graph-node-trn_calc_3');
    expect(turn1Node.className).toContain('opacity-40');
    expect(turn3Node.className).toContain('opacity-100');

    // Turn filter pill
    fireEvent.click(screen.getByTestId('graph-filter-turn-trn_calc_4'));
    expect(
      screen.getByTestId('graph-inspector-strip').textContent,
    ).toContain('4 Review');

    // All turns resets filter opacity
    fireEvent.click(screen.getByTestId('graph-filter-all'));
    expect(screen.getByTestId('graph-node-trn_calc_1').className).toContain(
      'opacity-100',
    );

    // Heat overlay (Token heat highlights highest-token turn R2)
    fireEvent.click(screen.getByTestId('session-graph-view-options'));
    fireEvent.change(screen.getByLabelText('Graph heat overlay'), {
      target: { value: 'tokens' },
    });
    // The heat colours the card's face (the surface that turns over).
    expect(screen.getByTestId('graph-card-trn_calc_r2-front').firstElementChild?.className).toContain(
      'border-status-warning/60',
    );

    // Talk lines toggle
    const talkBtn = screen.getByTestId('graph-toggle-talk-lines');
    expect(talkBtn.textContent).toBe('Hide talk lines');
    fireEvent.click(talkBtn);
    expect(talkBtn.textContent).toBe('Show talk lines');
    fireEvent.click(talkBtn);
    expect(talkBtn.textContent).toBe('Hide talk lines');

    // Follow toggle, Tidy reset layout button, and Fit button
    const followBtn = screen.getByTestId('session-graph-follow');
    expect(followBtn.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(followBtn);
    expect(followBtn.getAttribute('aria-pressed')).toBe('true');

    const tidyBtn = screen.getByTestId('session-graph-reset-layout');
    expect(tidyBtn.textContent).toContain('Tidy');
    // No card moved by hand yet: Tidy has nothing to put back, and says why instead of doing nothing.
    expect(tidyBtn.hasAttribute('disabled')).toBe(true);
    expect(tidyBtn.getAttribute('title')).toBe('No card was moved: each sits where the Graph put it');
    fireEvent.click(screen.getByTestId('session-graph-fit'));

    // Graph | List toggle
    fireEvent.click(screen.getByRole('button', { name: 'List' }));
    expect(screen.getByTestId('session-graph-list')).toBeDefined();
    expect(screen.queryByTestId('session-graph-canvas')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Graph' }));
    expect(screen.getByTestId('session-graph-canvas')).toBeDefined();
  });

  it('renders readable dev-loop Router mini-flow and connected bottom consult chips that navigate on click', () => {
    const session = makeStarterCalcSession();
    const onSelectTurnSpy = vi.fn<(turnId: TurnId) => void>();
    render(
      <GraphHarness
        session={session}
        initialTurnId="trn_calc_1"
        onSelectTurnSpy={onSelectTurnSpy}
      />,
    );

    // Every loop turn renders explicit Router pill and retains agent testids
    expect(
      screen.getByTestId('session-graph-loop-router-trn_calc_r1').textContent,
    ).toContain('Router');
    expect(
      screen.getByTestId('session-graph-loop-router-trn_calc_3').textContent,
    ).toContain('Router');
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_3-agt_starter_backend'),
    ).toBeDefined();
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_3-agt_starter_frontend'),
    ).toBeDefined();
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_3-agt_starter_qa'),
    ).toBeDefined();
    expect(
      screen.getByTestId('session-graph-loop-workers-trn_calc_3').textContent,
    ).toContain('Backend Dev');
    expect(
      screen.getByTestId('session-graph-loop-verifiers-trn_calc_3').textContent,
    ).toContain('QA');

    // Noisy inline "consults ..." text and orphan floor strips are replaced by on-agent "Can talk" footers
    const turn2Node = screen.getByTestId('graph-node-trn_calc_2');
    expect(turn2Node.textContent).not.toContain('consults ');
    expect(
      screen.getByTestId('graph-agent-can-talk-trn_calc_2-agt_starter_architect')
        .textContent,
    ).toContain('Can talk');

    // Toggling talk lines off hides the on-agent "Can talk" footers cleanly
    fireEvent.click(screen.getByTestId('session-graph-view-options'));
    fireEvent.click(screen.getByTestId('graph-toggle-talk-lines'));
    expect(
      screen.queryByTestId(
        'graph-agent-can-talk-trn_calc_2-agt_starter_architect',
      ),
    ).toBeNull();
    fireEvent.click(screen.getByTestId('graph-toggle-talk-lines'));
    expect(
      screen.getByTestId('graph-agent-can-talk-trn_calc_2-agt_starter_architect'),
    ).toBeDefined();

    // Clicking a bottom consult chip jumps to & inspects the target agent's turn
    const backendChip = screen.getByTestId(
      'graph-turn-consult-chip-trn_calc_2-Backend Dev',
    );
    expect(backendChip.textContent).toContain('Backend Dev');
    fireEvent.click(backendChip);

    expect(onSelectTurnSpy).toHaveBeenCalledWith('trn_calc_r1');
    expect(
      screen.getByTestId('graph-inspector-strip').textContent,
    ).toContain('R1 Core Engine & Keypad');
    expect(
      screen.getByTestId('graph-agent-detail-panel').textContent,
    ).toContain('Backend Dev');
  });

  it('highlights same-agent identity across turns and consult chips with active turn badge for PM, Architect, and Backend Dev', () => {
    const baseSession = makeStarterCalcSession();
    // Extend PM participation to 3 turns (working in trn_calc_1 + consulted in trn_calc_3 + working in trn_calc_5)
    const multiPmSession: Session = {
      ...baseSession,
      turns: baseSession.turns.map((turn) => {
        if (turn.id === 'trn_calc_3') {
          return {
            ...turn,
            agents: turn.agents.map((exec) =>
              exec.agent_name === 'QA'
                ? { ...exec, consult_targets: ['PM'] }
                : exec,
            ),
          };
        }
        if (turn.id === 'trn_calc_5') {
          const pmExec = baseSession.turns[0]?.agents.find(
            (a) => a.agent_name === 'PM',
          );
          if (pmExec !== undefined) {
            return {
              ...turn,
              agents: [
                ...turn.agents,
                { ...pmExec, status: 'Pending', consult_targets: [] },
              ],
            };
          }
        }
        return turn;
      }),
    };

    // In starter session, PM is active in only 1 turn -> no same-agent badge
    render(<GraphHarness session={baseSession} initialTurnId="trn_calc_1" />);
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_1-agt_starter_pm'),
    );
    expect(screen.queryByTestId('session-graph-same-agent-badge')).toBeNull();
    cleanup();

    render(<GraphHarness session={multiPmSession} initialTurnId="trn_calc_1" />);

    // 1. PM active in 3 turns -> badge + cross-turn card & consult chip highlight
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_1-agt_starter_pm'),
    );
    expect(
      screen.getByTestId('session-graph-same-agent-badge').textContent,
    ).toContain('Same agent · active in 3 turns');
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_5-agt_starter_pm').className,
    ).toContain('ring-status-warning/50');
    expect(
      screen.getByTestId('graph-turn-consult-chip-trn_calc_3-PM').className,
    ).toContain('ring-status-accent/50');

    // 2. Architect active in 2 turns -> badge + Turn 2 working card + Turn 1 consult chip highlight
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_1-agt_starter_architect'),
    );
    expect(
      screen.getByTestId('session-graph-same-agent-badge').textContent,
    ).toContain('Same agent · active in 2 turns');
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_2-agt_starter_architect')
        .className,
    ).toContain('ring-status-warning/50');
    expect(
      screen.getByTestId('graph-turn-consult-chip-trn_calc_1-Architect')
        .className,
    ).toContain('ring-status-accent/50');

    // 3. Backend Dev active in 4 turns -> badge + R2/3 working cards + Turn 2 consult chip highlight
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_r1-agt_starter_backend'),
    );
    expect(
      screen.getByTestId('session-graph-same-agent-badge').textContent,
    ).toContain('Same agent · active in 4 turns');
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_r2-agt_starter_backend')
        .className,
    ).toContain('ring-status-warning/50');
    expect(
      screen.getByTestId('graph-turn-agent-trn_calc_3-agt_starter_backend')
        .className,
    ).toContain('ring-status-warning/50');
    expect(
      screen.getByTestId('graph-turn-consult-chip-trn_calc_2-Backend Dev')
        .className,
    ).toContain('ring-status-accent/50');
  });

  it('maintains zero bounding-box collisions and readable fitView zoom across 1280x800, 1440x900, 1920x1080, and 2560x1440', () => {
    const session = makeStarterCalcSession();
    const topology = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: session.turns[0]?.id ?? null,
      heatMode: 'none',
      showTalkLines: true,
      onInspect: () => {},
      onInspectAgent: () => {},
    });

    interface NodeRect {
      readonly id: string;
      readonly left: number;
      readonly top: number;
      readonly right: number;
      readonly bottom: number;
    }

    const rects: NodeRect[] = topology.nodes.map((node) => {
      if (node.type === 'graph-turn') {
        const hasLoop =
          node.data.turn.loop_label !== null &&
          node.data.turn.loop_label !== undefined &&
          node.data.turn.loop_label.trim().length > 0;
        const hasConsults = node.data.turn.agents.some(
          (a) => a.consult_targets.length > 0,
        );
        // Conservative tall bounds covering dev-loop + consult strips
        const estimatedHeight = hasLoop
          ? hasConsults
            ? 320
            : 270
          : hasConsults
            ? 240
            : 190;
        return {
          id: node.id,
          left: node.position.x,
          top: node.position.y,
          right: node.position.x + GRAPH_TURN_CARD_WIDTH,
          bottom: node.position.y + estimatedHeight,
        };
      }
      return {
        id: node.id,
        left: node.position.x,
        top: node.position.y,
        right: node.position.x + 74,
        bottom: node.position.y + 34,
      };
    });

    // Pairwise non-collision across every node on the graph
    for (let i = 0; i < rects.length; i += 1) {
      const a = rects[i];
      if (a === undefined) {
        continue;
      }
      for (let j = i + 1; j < rects.length; j += 1) {
        const b = rects[j];
        if (b === undefined) {
          continue;
        }
        const overlaps =
          a.left < b.right &&
          a.right > b.left &&
          a.top < b.bottom &&
          a.bottom > b.top;
        expect(overlaps).toBe(false);
      }
    }

    // Verify generous vertical clearance between Row 0 bottom and Row 1 top for next-round routing
    const row0Bottom = Math.max(
      ...rects
        .filter((r) => r.top === GRAPH_ORIGIN_Y)
        .map((r) => r.bottom),
    );
    const row1Top = Math.min(
      ...rects
        .filter((r) => r.top >= GRAPH_ORIGIN_Y + GRAPH_ROW_SPACING)
        .map((r) => r.top),
    );
    expect(row1Top - row0Bottom).toBeGreaterThanOrEqual(100);

    const minX = Math.min(...rects.map((r) => r.left));
    const minY = Math.min(...rects.map((r) => r.top));
    const maxX = Math.max(...rects.map((r) => r.right));
    const maxY = Math.max(...rects.map((r) => r.bottom));
    const bounds = {
      x: minX,
      y: minY,
      width: maxX - minX,
      height: maxY - minY,
    };

    const resolutions: ReadonlyArray<{
      readonly width: number;
      readonly height: number;
    }> = [
      { width: 1280, height: 800 },
      { width: 1440, height: 900 },
      { width: 1920, height: 1080 },
      { width: 2560, height: 1440 },
    ];

    let previousZoom = 0;
    for (const res of resolutions) {
      Object.defineProperty(window, 'innerWidth', {
        writable: true,
        configurable: true,
        value: res.width,
      });
      Object.defineProperty(window, 'innerHeight', {
        writable: true,
        configurable: true,
        value: res.height,
      });

      render(<GraphHarness session={session} />);
      expect(screen.getByTestId('session-graph-canvas')).toBeDefined();
      expect(screen.getByTestId('session-graph-fit')).toBeDefined();

      const canvasWidth = res.width - 260;
      const canvasHeight = Math.min(
        760,
        Math.max(480, Math.round(res.height * 0.56)),
      );
      const viewport = getViewportForBounds(
        bounds,
        canvasWidth,
        canvasHeight,
        GRAPH_FIT_MIN_ZOOM,
        GRAPH_FIT_MAX_ZOOM,
        GRAPH_FIT_PADDING,
      );

      expect(viewport.zoom).toBeGreaterThanOrEqual(0.35);
      expect(viewport.zoom).toBeLessThanOrEqual(GRAPH_FIT_MAX_ZOOM);
      expect(viewport.zoom).toBeGreaterThanOrEqual(previousZoom);
      previousZoom = viewport.zoom;

      // Projected graph fits cleanly within the canvas bounds with zero clipping
      const projectedLeft = viewport.x + bounds.x * viewport.zoom;
      const projectedTop = viewport.y + bounds.y * viewport.zoom;
      const projectedRight =
        viewport.x + (bounds.x + bounds.width) * viewport.zoom;
      const projectedBottom =
        viewport.y + (bounds.y + bounds.height) * viewport.zoom;

      expect(projectedLeft).toBeGreaterThanOrEqual(-1);
      expect(projectedTop).toBeGreaterThanOrEqual(-1);
      expect(projectedRight).toBeLessThanOrEqual(canvasWidth + 1);
      expect(projectedBottom).toBeLessThanOrEqual(canvasHeight + 1);

      cleanup();
    }
  });

  it('resolves loop verifier stage strictly via output_contract.kind === verdict from registry and roster, never hardcoded names or roles', () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const qaTemplate = starterAgents.find((a) => a.id === 'agt_starter_qa');
    const backendTemplate = starterAgents.find(
      (a) => a.id === 'agt_starter_backend',
    );
    if (qaTemplate === undefined || backendTemplate === undefined) {
      throw new Error('Expected starter QA and Backend templates');
    }

    // 1. Custom "Release Gatekeeper" with NO qa/verifier/reviewer in name/role, but verdict contract -> verifier!
    const gatekeeperAgent: AgentProfile = {
      ...qaTemplate,
      id: 'agt_custom_gatekeeper',
      name: 'Release Gatekeeper',
      role: 'Release Signoff',
      output_contract: { kind: 'verdict' },
    };

    // 2. Agent literally named "QA" / role "Qa", but with code output_contract -> stays in workers!
    const fakeQaCoderAgent: AgentProfile = {
      ...backendTemplate,
      id: 'agt_fake_qa_coder',
      name: 'QA',
      role: 'Qa',
      output_contract: { kind: 'code', check_command: 'pnpm test' },
    };

    useAgentRosterStore.setState({
      agents: [gatekeeperAgent, fakeQaCoderAgent],
    });

    const baseSession = makeStarterCalcSession();
    const customSession: Session = {
      ...baseSession,
      turns: baseSession.turns.map((turn) => {
        if (turn.id === 'trn_calc_r1') {
          const workerExec = turn.agents[0];
          if (workerExec === undefined) {
            return turn;
          }
          // Case A: resolved by agent_id ('agt_custom_gatekeeper') + Case B: fake name 'QA' resolved to code contract
          return {
            ...turn,
            agents: [
              workerExec,
              {
                ...workerExec,
                agent_id: 'agt_fake_qa_coder',
                agent_name: 'QA',
                agent_role: 'Qa',
              },
              {
                ...workerExec,
                agent_id: 'agt_custom_gatekeeper',
                agent_name: 'Release Gatekeeper',
                agent_role: 'Release Signoff',
              },
            ],
          };
        }
        if (turn.id === 'trn_calc_r2') {
          const workerExec = turn.agents[0];
          if (workerExec === undefined) {
            return turn;
          }
          // Case C: agent_id is null -> resolved by profile.name ('Release Gatekeeper') in roster
          return {
            ...turn,
            agents: [
              workerExec,
              {
                ...workerExec,
                agent_id: null,
                agent_name: 'Release Gatekeeper',
                agent_role: 'Ops',
              },
            ],
          };
        }
        return turn;
      }),
    };

    render(<GraphHarness session={customSession} initialTurnId="trn_calc_r1" />);

    const r1Workers = screen.getByTestId(
      'session-graph-loop-workers-trn_calc_r1',
    );
    const r1Verifiers = screen.getByTestId(
      'session-graph-loop-verifiers-trn_calc_r1',
    );
    expect(r1Workers.textContent).toContain('Backend Dev');
    expect(r1Workers.textContent).toContain('QA');
    expect(r1Verifiers.textContent).toContain('Release Gatekeeper');
    expect(r1Verifiers.textContent).not.toContain('QA');

    const r2Workers = screen.getByTestId(
      'session-graph-loop-workers-trn_calc_r2',
    );
    const r2Verifiers = screen.getByTestId(
      'session-graph-loop-verifiers-trn_calc_r2',
    );
    expect(r2Workers.textContent).toContain('Backend Dev');
    expect(r2Verifiers.textContent).toContain('Release Gatekeeper');
  });
});

describe('the Graph keeps its nodes and its talk lines (LIVE browser check)', () => {
  const topologyOf = (session: Session): ReturnType<typeof buildSessionGraphTopology> => buildSessionGraphTopology({
    session, filterMode: 'ALL', selectedTurnId: session.turns[0]?.id ?? null, heatMode: 'none', showTalkLines: true,
    onInspect: () => {}, onInspectAgent: () => {},
  });

  it('puts the measured size back on the nodes a session change rebuilds, so none is hidden', () => {
    const session = makeStarterCalcSession();
    const sizes = keepMeasuredSizes(new Map(), topologyOf(session).nodes.map((n) => ({ id: n.id, type: 'dimensions' as const, dimensions: { width: 320, height: 140 } })));
    expect(keepMeasuredSizes(sizes, [{ id: 'graph-start', type: 'dimensions', dimensions: { width: 320, height: 140 } }])).toBe(sizes);
    // A new frame changes the session: the topology's nodes are new objects without a size.
    const rebuilt = topologyOf({ ...session, status: 'Paused' }).nodes;
    expect(rebuilt.some((n) => n.measured !== undefined)).toBe(false);
    const shown = withKeptLayout(rebuilt, new Map([['graph-start', { x: 5, y: 6 }]]), sizes);
    expect(shown.every((n) => n.measured?.width === 320 && n.measured.height === 140)).toBe(true);
    expect(shown.find((n) => n.id === 'graph-start')?.position).toEqual({ x: 5, y: 6 });
  });

  it('draws a talk line for a question asked before the view opened while its recipient still answers', () => {
    const question = { id: 'm1', conversation_id: 'talk_1', thread_id: 'conv_1', sender: 'agt_starter_architect', recipient: 'agt_starter_backend', kind: 'question' as const, content: 'API shape?', invocation_id: 'inv_arch_1', created_at_utc_ms: 11 };
    const answer = { ...question, id: 'm2', sender: question.recipient, recipient: question.sender, kind: 'answer' as const, invocation_id: 'inv_be_1', created_at_utc_ms: 12 };
    const consult = { invocationId: 'inv_be_1', turnId: 't1', cardId: null, agentId: null, nodeId: 'agt_starter_backend', kind: 'consult' as const };
    expect(consultsAskedNow([question], [consult])).toEqual([{
      key: 'conv_1', conversationId: 'talk_1', threadId: 'conv_1', fromNode: 'agt_starter_architect', toNode: 'agt_starter_backend',
      consultInvocationId: 'inv_be_1', turnId: 't1', fromInvocationId: 'inv_arch_1', preview: 'API shape?',
    }]);
    // Answered, or no consult runs for the recipient (its work run does not count): no line.
    expect(consultsAskedNow([question, answer], [consult])).toEqual([]);
    expect(consultsAskedNow([question], [{ ...consult, kind: 'work' }])).toEqual([]);
    expect(consultsAskedNow([question], [])).toEqual([]);
  });
});

describe('waiting to resume after a pause or restart (RECOVERY-06)', () => {
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  // Work the daemon marks stopped_by waits only while its session is Paused; a resume or the
  // next attempt starting clears the mark, and with it the badge.
  it.each<[SessionStatus, AttemptEnd | null, boolean]>([
    ['Paused', 'shutdown', true],
    ['Paused', 'stop_now', true],
    ['Paused', 'drained', true],
    ['Paused', null, false],
    ['Running', 'stop_now', false],
    ['Pausing', null, false],
  ])('session %s, stopped by %s: waiting %s', async (status, stoppedBy, waiting) => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => new Response('[]', { status: 200 })));
    const session = makeSession({
      id: 'ses_wait',
      status,
      turns: [makeTurn({ id: 'trn_wait', session_id: 'ses_wait', title: 'Build', status: 'Pending', stopped_by: stoppedBy })],
      cards: [makeCard({ code: 'W-1', session_id: 'ses_wait', column: 'InProgress', stopped_by: stoppedBy })],
    });
    render(<GraphHarness session={session} />);
    const badge = screen.queryByTestId('graph-waiting-trn_wait');
    expect(badge !== null).toBe(waiting);
    render(
      <BoardView
        session={session} agents={[]} flows={[]} selectedTurnId={null} onSelectTurn={() => {}}
        onOpenView={() => {}} visibleViewIds={['board']} onAddTurn={() => {}}
      />,
    );
    const pill = screen.queryByTestId('board-card-waiting-W-1');
    expect(pill !== null).toBe(waiting);
    for (const el of [badge, pill]) {
      if (el === null) continue;
      expect(el.textContent).toBe('Waiting to resume');
      expect(el.className).toContain('text-status-warning');
      expect(el.className).not.toContain('animate-pulse');
    }
  });
});

describe('where each card is (WORK-04)', () => {
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
  });
  const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|transition-all/;
  const FLOW: FlowConfigFile = {
    schema_version: 1, flow_id: 'flw_w', name: 'W', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
    turns: [], inputs: [], loops: [], connections: [],
    agents: [{ node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 'step_build', position: { x: 0, y: 0 } }],
  };
  const codes = ['C-1', 'C-2', 'C-3', 'C-4', 'C-5'];
  const working = (extra: Partial<Session> = {}): Session => makeSession({
    id: 'ses_w', status: 'Running',
    launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    active_nodes: [{ node_id: 'n_dev', card_ids: codes.map((c) => `crd_${c}`), active_count: 5 }],
    turns: [makeTurn({ id: 'trn_build', session_id: 'ses_w', step_id: 'step_build', status: 'Running', agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Dev', status: 'Running' })] })],
    cards: codes.map((code, i) => makeCard({ code, session_id: 'ses_w', column: 'InProgress', iteration: i === 1 ? 0 : 2, max_iterations: i === 1 ? 1 : 3, sent_back_count: i === 0 ? 1 : 0 })),
    ...extra,
  });

  it('parses the derived values, refuses a wrong type with its field named, and words every move reason', () => {
    const wire: Record<string, unknown> = { ...working({ cards: [makeCard({ code: 'C-1', conflict_retry_used: true })], turns: [makeTurn({ card_progress: { moved_on: 2, selected: 5 } })] }) };
    const parsed = parseSession(wire);
    expect(parsed.active_nodes?.[0]?.card_ids).toHaveLength(5);
    expect(parsed.turns[0]?.card_progress).toEqual({ moved_on: 2, selected: 5 });
    expect(parsed.cards[0]?.conflict_retry_used).toBe(true);
    const broken: ReadonlyArray<[(w: Record<string, unknown>) => void, string]> = [
      [(w) => { w['active_nodes'] = [{ node_id: 'n', card_ids: 'x', active_count: 1 }]; }, 'Session.active_nodes[0].card_ids'],
      [(w) => { w['turns'] = [{ ...(parsed.turns[0] ?? {}), card_progress: { moved_on: '2', selected: 5 } }]; }, 'Session.turns[0].card_progress.moved_on'],
      [(w) => { w['cards'] = [{ ...(parsed.cards[0] ?? {}), conflict_retry_used: 'yes' }]; }, 'Session.cards[0].conflict_retry_used'],
    ];
    for (const [breakIt, field] of broken) {
      const copy = { ...wire };
      breakIt(copy);
      expect(() => parseSession(copy)).toThrow(field);
    }
    expect(() => parseSessionEventFrame({ seq: 1, ts_utc_ms: 1, payload: { stream: 'session', event: { type: 'card_moved', card_id: 'c', from: 'Backlog', to: 'InProgress', by: 'User', reason: 5 } } })).toThrow('StoredEvent.payload.event.reason');
    const words: ReadonlyArray<[CardMoveReason, string]> = [
      ['finished', 'Done'], ['requeued', 'Back on the Backlog after a take-back'], ['sent_back_to_fix', 'Sent back to fix'],
      ['merge_blocked', 'Could not be merged'], ['returned', 'Returned to the Backlog'], ['started', 'Started'], ['checking', 'Being checked'],
      ['findings_returned', 'QA sent it back'], ['passed_checks', 'Passed its checks'], ['checks_not_passed', 'QA not passed'],
      ['next_round', 'Runs again next round'], ['failed', 'Its run failed'], ['sent_back', 'Sent back'], ['prerequisite_blocked', 'Waits for a card that will not finish this round'],
    ];
    for (const [reason, said] of words) expect(moveReasonWords(reason)).toBe(said);
    // A last move without a comment earns a line only when it says why the card is where it is.
    const quiet = new Set<CardMoveReason>(['started', 'checking', 'finished', 'passed_checks', 'checks_not_passed']);
    for (const [reason] of words) {
      expect(lastMoveAddsSomething(reason, null)).toBe(!quiet.has(reason));
      expect(lastMoveAddsSomething(reason, 'Why')).toBe(true);
    }
  });

  it('shows a working node its pulsing light, its count and one chip per card on the graph', () => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => new Response('[]', { status: 200 })));
    render(<GraphHarness session={working()} />);
    const light = screen.getByTestId('graph-agent-light-trn_build-agt_dev');
    expect(light.className).toContain('size-2');
    expect(light.className).toContain('animate-pulse');
    expect(screen.getByTestId('graph-agent-card-count-trn_build-agt_dev').textContent).toBe('5 cards');
    expect(screen.getByTestId('graph-agent-card-count-trn_build-agt_dev').querySelector('.tabular-nums')?.textContent).toBe('5 cards');
    expect(screen.getByTestId('graph-card-chip-C-1').textContent).toBe('C-1 2/31');
    expect(screen.getByTestId('graph-card-chip-C-1').title).toBe('C-1: loop 2 of 3, sent back once');
    expect(screen.getByTestId('graph-card-sent-back-C-1')).toBeDefined();
    // A card that cannot go round shows no loop counter.
    expect(screen.getByTestId('graph-card-chip-C-2').textContent).toBe('C-2');
    expect(screen.queryByTestId('graph-card-chip-C-5')).toBeNull();
    const row = screen.getByTestId('graph-agent-cards-trn_build-agt_dev');
    expect(row.textContent).toContain('+1');
    for (const el of [light, row, ...row.querySelectorAll('*')]) expect(el.getAttribute('class') ?? '').not.toMatch(TOKEN_VIOLATION);
    cleanup();
    render(<GraphHarness session={working({ active_nodes: null })} />);
    expect(screen.queryByTestId('graph-agent-cards-trn_build-agt_dev')).toBeNull();
  });

  it('says how many selected cards moved on in a per-card turn, and its agents while the cards are being chosen', () => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => new Response('[]', { status: 200 })));
    const view = (session: Session) => <TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_build" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />;
    const turn = working().turns[0];
    render(view(working({ turns: turn === undefined ? [] : [{ ...turn, card_progress: { moved_on: 2, selected: 5 } }] })));
    expect(screen.getByTestId('turn-card-progress').textContent).toBe('2 of 5 cards have moved on');
    expect(screen.queryByText('Agents')).toBeNull();
    cleanup();
    render(view(working()));
    expect(screen.queryByTestId('turn-card-progress')).toBeNull();
    expect(screen.getByText('Agents')).toBeDefined();
  });

  it('pulses on the Board exactly the cards worked on now, flags QA not passed and words the last move', () => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => new Response('[]', { status: 200 })));
    const cards = [
      makeCard({ code: 'A-1', session_id: 'ses_w', column: 'InProgress' }),
      makeCard({ code: 'A-2', session_id: 'ses_w', column: 'InProgress', qa_not_passed_flag: true }),
      makeCard({ code: 'A-3', session_id: 'ses_w', column: 'HumanReview' }),
      makeCard({ code: 'A-4', session_id: 'ses_w', column: 'Backlog', depends_on_codes: ['A-1'] }),
      makeCard({ code: 'A-5', session_id: 'ses_w', column: 'InProgress' }),
    ];
    const board = (active: NonNullable<Session['active_nodes']> | null) => <BoardView session={working({ cards, active_nodes: active })} agents={[]} flows={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['board']} onAddTurn={vi.fn()} />;
    const pulsing = (): readonly string[] => cards.map((c) => c.code).filter((code) => screen.getByTestId(`board-card-light-${code}`).dataset['live'] === 'true');
    useSessionStore.setState({ cardMoves: { ses_w: { 'crd_A-3': { cardId: 'crd_A-3', from: 'ToTest', to: 'HumanReview', reason: 'passed_checks', comment: 'Looks right', atUtcMs: 1 } } } });
    render(board([{ node_id: 'n_dev', card_ids: ['crd_A-1', 'crd_A-3'], active_count: 2 }]));
    expect(pulsing()).toEqual(['A-1', 'A-3']);
    expect(screen.getByTestId('board-card-light-A-5').dataset['tone']).toBe('idle');
    expect(screen.getByTestId('board-card-light-A-2').dataset['tone']).toBe('warning');
    expect(screen.getByTestId('board-card-qa-A-2').textContent).toBe('QA not passed');
    expect(screen.getByTestId('board-card-last-move-A-3').textContent).toBe('Passed its checks · Looks right');
    act(() => { useSessionStore.setState({ gates: [{ gate_id: 'g_sel', session_id: 'ses_w', kind: 'select_items', version: 1, prompt: 'Choose', opened_at_utc_ms: 1 }] }); });
    fireEvent.click(screen.getByTestId('board-choose-A-4'));
    expect(screen.getByTestId('board-select-gate-warning').textContent).toBe('Card A-4 waits for the card A-1, which is not done: choose A-1 too');
    // While the gate is open, the tick takes the glyph's place on a Backlog card.
    expect(screen.queryByTestId('board-card-light-A-4')).toBeNull();
    act(() => { useSessionStore.setState({ gates: [] }); });
    expect(screen.getByTestId('board-card-light-A-4')).toBeTruthy();
    cleanup();
    // A read where no node works: a running session's In progress cards stay still.
    render(board([]));
    expect(pulsing()).toEqual([]);
    cleanup();
    // A session never read (no active nodes at all): the column decides, as before.
    render(board(null));
    expect(pulsing()).toEqual(['A-1', 'A-5']);
  });

  it('keeps the last read values when another answer replaces the session, and reads once per burst of events', async () => {
    const read = working({ turns: [makeTurn({ id: 'trn_build', session_id: 'ses_w', card_progress: { moved_on: 1, selected: 5 } })] });
    const bare: Session = { ...read, active_nodes: null, turns: read.turns.map((t) => ({ ...t, card_progress: null })) };
    let handlers: SessionEventHandlers | null = null;
    const getSession = vi.fn(async (): Promise<Session> => read);
    useSessionStore.setState({ sessions: [read], client: {
      ...createSpec003ApiClient('http://127.0.0.1:1'), getSession,
      listSessions: vi.fn(async () => [bare]),
      controlSession: vi.fn(async () => ({ ...bare, status: 'Paused' as const })),
      connectSessionEvents: (_id: string, h: SessionEventHandlers): (() => void) => { handlers = h; return (): void => {}; },
    } });
    const kept = (): readonly unknown[] => { const s = useSessionStore.getState().sessions[0]; return [s?.active_nodes?.length, s?.turns[0]?.card_progress?.moved_on]; };
    await useSessionStore.getState().loadSessions();
    expect(kept()).toEqual([1, 1]);
    await useSessionStore.getState().controlSession('ses_w', 'pause');
    expect(useSessionStore.getState().sessions[0]?.status).toBe('Paused');
    expect(kept()).toEqual([1, 1]);
    const stop = useSessionStore.getState().watchSession('ses_w');
    for (const [seq, event] of [
      [1, { type: 'card_moved', card_id: 'crd_C-1', from: 'Backlog', to: 'InProgress', by: 'User', reason: 'started' }],
      [2, { type: 'step_run_started', turn_id: 'trn_build', run_id: 'run_1' }],
      [3, { type: 'step_run_finished', turn_id: 'trn_build', run_id: 'run_1', status: 'Succeeded' }],
    ] as const) act(() => { handlers?.onEvent(parseSessionEventFrame({ seq, ts_utc_ms: 1, payload: { stream: 'session', event } })); });
    await waitFor(() => { expect(getSession).toHaveBeenCalledTimes(1); });
    // A read that fails keeps the session and says why.
    getSession.mockImplementation(async () => { throw new Error('offline'); });
    act(() => { handlers?.onEvent(parseSessionEventFrame({ seq: 4, payload: { stream: 'session', event: { type: 'step_run_started', turn_id: 'trn_build', run_id: 'run_2' } } })); });
    await waitFor(() => { expect(getSession).toHaveBeenCalledTimes(2); });
    expect(kept()).toEqual([1, 1]);
    expect(useSessionStore.getState().errorMessage).toBe('offline');
    // The read is the source: no active nodes means none work; a turn without progress (cards being chosen) shows none.
    getSession.mockImplementation(async () => bare);
    act(() => { handlers?.onEvent(parseSessionEventFrame({ seq: 5, ts_utc_ms: 1, payload: { stream: 'session', event: { type: 'card_moved', card_id: 'crd_C-1', from: 'InProgress', to: 'ToTest', by: 'User' } } })); });
    await waitFor(() => { expect(kept()).toEqual([0, undefined]); });
    stop();
  });

  it("counts in the header's Needs you the rows Home lists for the session, never its notices", () => {
    // The daemon's lists: five rows of this session, one of another, and a notice that is not counted.
    const row = (id: string, sessionId: string): AttentionRow => ({
      id, kind: 'BlockedCard', session_id: sessionId, session_title: 'N', project_name: 'P', sentence: `Card ${id} is blocked`, action_label: 'Look', waiting_since_utc_ms: 1,
    });
    const attention = { items: [...['a', 'b', 'c', 'd', 'e'].map((id) => row(id, 'ses_n')), row('f', 'ses_o')], notices: [{ ...row('g', 'ses_n'), kind: 'AppetiteExceeded' as const }], activity: [] };
    vi.stubGlobal('fetch', vi.fn(async (url: string): Promise<Response> => new Response(JSON.stringify(url.endsWith('/api/attention') ? attention : []), { status: 200 })));
    const session = makeSession({ id: 'ses_n', status: 'NeedsYou' });
    useSessionStore.setState({ sessions: [session] });
    useAttentionStore.setState({ ...attention, loaded: true });
    render(<HomeOverviewPage sessions={[session]} agents={[]} projects={[]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    expect(document.querySelectorAll('[data-testid^="attention-item-"]').length).toBe(7);
    cleanup();
    render(<SessionWorkspace session={session} activeTab="summary" agents={[]} flows={[]} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
    expect(screen.getByTestId('session-needs-you').textContent).toBe('Needs you: 5');
  });
});

describe('live consult animation, counters, and invocation drill-down (INSPECT-05)', () => {
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
  });
  const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;

  function makeFakeEventStream(): {
    readonly client: EventStreamClient;
    readonly emit: (eventType: string, event: Readonly<Record<string, unknown>>, seq: number) => void;
  } {
    // Like the real shared socket: every open listener of the session gets each frame.
    const listeners = new Set<EventStreamListener>();
    const client: EventStreamClient = {
      openSessionStream: (sessionId, listener) => {
        listeners.add(listener);
        return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: () => { listeners.delete(listener); } };
      },
      follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
      getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
    };
    return {
      client,
      emit: (eventType, event, seq) => {
        const frame: DurableEventFrame = {
          seq, ts_utc_ms: 1_765_000_000_000 + seq, session_id: 'ses_01JCALC_ROUND3', run_id: 'run_calc_1',
          turn_id: null, card_id: null, node_id: null, invocation_id: null, top_session_id: null, session_path: null,
          stream: 'session', eventType, event,
        };
        act(() => { for (const listener of [...listeners]) listener.onEvent?.(frame); });
      },
    };
  }

  function makeInvocation(id: string, nodeId: string, agentId: string, iteration: number): InvocationRecord {
    return {
      id, run_id: 'run_calc_1', node_id: nodeId, agent_id: agentId, iteration, is_demo: false, succeeded: true,
      started_at_utc_ms: 1_765_000_000_000 + iteration * 1000, duration_ms: 4200, input_tokens: 1800, output_tokens: 600,
      incomplete_metrics: false,
    };
  }

  function makeDetail(id: string, agentId: string, agentName: string, consultInvId?: string, parentInvId?: string): InvocationDetailResponse {
    return {
      ...makeInvocation(id, agentId, agentId, 1),
      kind: parentInvId !== undefined ? 'consult' : 'work',
      harness_id: 'claude', model: 'claude-opus-4-6', effort: 'high',
      ...(parentInvId !== undefined ? { parent_invocation_id: parentInvId } : {}),
      agent_definition_snapshot: {
        agent_id: agentId, name: agentName, role: 'Engineer', harness_id: 'claude', model: 'claude-opus-4-6',
        system_prompt: 'System', main_prompt: 'Main', output_contract: { kind: 'text', expected_files: [] },
      },
      prompt_parts: [{ section: 'main', origin: 'MainTemplate', content: `Prompt for ${agentName}` }],
      tool_calls: consultInvId !== undefined ? [{
        id: 'tc_consult_1', invocation_id: id, seq: 1, tool: 'ask_agent', args_json: '{"to":"Backend Dev"}',
        result_preview: 'Use v2 schema', is_error: false, started_at_utc_ms: 1_765_000_001_000, duration_ms: 900,
        consult_invocation_id: consultInvId,
      }] : [],
      output_text: `Output from ${agentName}`,
    };
  }

  it('animates the talk line on consult_asked, stops on consult_answered, and says on each row who talks with whom', async () => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    const session = makeStarterCalcSession();
    const activeTopology = buildSessionGraphTopology({
      session, filterMode: 'ALL', selectedTurnId: 'trn_calc_2', heatMode: 'none', showTalkLines: true,
      activeConsults: [{ key: 'conv_live_1', conversationId: 'talk_1', threadId: 'conv_live_1', fromNode: 'agt_starter_architect', toNode: 'agt_starter_backend' }],
      onInspect: () => {}, onInspectAgent: () => {},
    });
    const activeEdge = activeTopology.edges.find((e) => e.id === 'talk-trn_calc_2-trn_calc_r1');
    expect(activeEdge?.animated).toBe(true);
    expect(activeEdge?.data).toEqual({ isTalkLine: true, consultActive: true });

    const stream = makeFakeEventStream();
    const convClient: ConversationsApiClient = {
      listConversations: vi.fn(async (): Promise<ConversationsListing> => ({
        conversations: [
          { id: 'talk_1', run_id: 'run_calc_1', session_id: session.id, talk_line_id: 'tl_1', from_node: 'agt_starter_architect', to_node: 'agt_starter_backend', from_agent_id: 'agt_starter_architect', to_agent_id: 'agt_starter_backend', max_messages: 4, used: 2, created_at_utc_ms: 10 },
          { id: 'talk_2', run_id: 'run_calc_1', session_id: session.id, talk_line_id: 'tl_2', from_node: 'agt_starter_architect', to_node: 'agt_starter_frontend', from_agent_id: 'agt_starter_architect', to_agent_id: 'agt_starter_frontend', max_messages: 4, used: 2, created_at_utc_ms: 20 },
        ],
        messages: [
          { id: 'm1', conversation_id: 'talk_1', thread_id: 'conv_live_1', sender: 'agt_starter_architect', recipient: 'agt_starter_backend', kind: 'question', content: 'API shape?', invocation_id: 'inv_arch_1', created_at_utc_ms: 11 },
          { id: 'm2', conversation_id: 'talk_2', thread_id: 'conv_hist_2', sender: 'agt_starter_architect', recipient: 'agt_starter_frontend', kind: 'question', content: 'Layout?', invocation_id: 'inv_arch_1', created_at_utc_ms: 21 },
          { id: 'm3', conversation_id: 'talk_2', thread_id: 'conv_hist_2', sender: 'agt_starter_frontend', recipient: 'agt_starter_architect', kind: 'answer', content: 'Grid.', invocation_id: 'inv_fe_1', created_at_utc_ms: 22 },
        ],
      })),
    };
    const onInspectInvocation = vi.fn<(id: string) => void>();
    const onOpenTurnTab = vi.fn<(id: string) => void>();
    const onSelectTurn = vi.fn();
    const graph = (invocations: readonly InvocationRecord[]): ReactElement => (
      <ConversationsClientContext value={convClient}>
        <SessionGraphView
          session={session} selectedTurnId="trn_calc_2" eventStreamClient={stream.client} invocations={invocations}
          onSelectTurn={onSelectTurn} onOpenTurnTab={onOpenTurnTab} onOpenAddTurn={vi.fn()} onInspectInvocation={onInspectInvocation}
        />
      </ConversationsClientContext>
    );
    const { container, rerender } = render(graph([]));
    const archTalk = (): HTMLElement => screen.getByTestId('graph-agent-talk-trn_calc_2-agt_starter_architect');
    // At rest the row names the peer it talked with last (Frontend Dev answered "Grid.") and how many questions.
    await waitFor(() => { expect(archTalk().textContent).toContain('Frontend Dev · 1 question'); });
    expect(archTalk().getAttribute('title')).toContain('Grid.');
    expect(archTalk().getAttribute('title')).toContain('Backend Dev · 1 question');
    expect(archTalk().getAttribute('data-talk-live')).toBeNull();
    expect(screen.queryByTestId('graph-agent-consult-counts-trn_calc_2-agt_starter_architect')).toBeNull();
    expect(screen.getByTestId('session-graph-canvas').getAttribute('data-active-consult-edges')).toBe('');

    stream.emit('consult_asked', {
      conversation_id: 'talk_1', thread_id: 'conv_live_1', from_node: 'agt_starter_architect', to_node: 'agt_starter_backend',
      from_invocation_id: 'inv_arch_1', consult_invocation_id: 'inv_be_1', preview: 'API shape?',
    }, 1);
    expect(screen.getByTestId('session-graph-canvas').getAttribute('data-active-consult-edges')).toBe('talk-trn_calc_2-trn_calc_r1');
    expect(screen.getByTestId('graph-turn-agent-trn_calc_2-agt_starter_architect').getAttribute('data-consult-active')).toBe('true');
    expect(screen.getByTestId('graph-turn-agent-trn_calc_r1-agt_starter_backend').getAttribute('data-consult-active')).toBe('true');
    expect(screen.getByTestId('graph-turn-consult-chip-trn_calc_2-Backend Dev').getAttribute('data-consult-active')).toBe('true');
    // While it runs: who asks whom, with the first words of the question.
    expect(archTalk().getAttribute('data-talk-live')).toBe('asks');
    expect(archTalk().textContent).toContain('asks Backend Dev');
    expect(archTalk().getAttribute('title')).toContain('API shape?');
    const backendTalk = screen.getByTestId('graph-agent-talk-trn_calc_r1-agt_starter_backend');
    expect(backendTalk.getAttribute('data-talk-live')).toBe('answers');
    expect(backendTalk.textContent).toContain('answers Architect');

    stream.emit('consult_answered', {
      conversation_id: 'talk_1', thread_id: 'conv_live_1', from_node: 'agt_starter_backend', to_node: 'agt_starter_architect',
      consult_invocation_id: 'inv_be_1', preview: 'Use v2.',
    }, 2);
    expect(screen.getByTestId('session-graph-canvas').getAttribute('data-active-consult-edges')).toBe('');
    expect(screen.getByTestId('graph-turn-agent-trn_calc_2-agt_starter_architect').getAttribute('data-consult-active')).toBeNull();
    expect(screen.getByTestId('graph-turn-consult-chip-trn_calc_2-Backend Dev').getAttribute('data-consult-active')).toBeNull();

    // Ended: the latest peer first, counted once though the stored question and its live event both came.
    expect(archTalk().getAttribute('data-talk-live')).toBeNull();
    expect(archTalk().textContent).toContain('Backend Dev · 1 question');
    expect(archTalk().getAttribute('title')).toContain('Use v2.');
    expect(screen.getByTestId('graph-agent-talk-trn_calc_r1-agt_starter_backend').textContent).toContain('Architect · 1 question');
    expect(screen.getByTestId('graph-agent-talk-trn_calc_r1-agt_starter_frontend').textContent).toContain('Architect · 1 question');
    // Its click opens the step's talk, and does not also select the card.
    onSelectTurn.mockClear();
    fireEvent.click(archTalk());
    expect(onOpenTurnTab).toHaveBeenCalledWith('trn_calc_2');
    expect(onSelectTurn).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('graph-agent-inspect-trn_calc_2-agt_starter_architect'));
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_arch_1');
    // Backend Dev later ran on its own and ended: its stored record is newer than the consult the events named.
    rerender(graph([makeInvocation('inv_be_own', 'agt_starter_backend', 'agt_starter_backend', 2)]));
    fireEvent.click(screen.getByTestId('graph-agent-inspect-trn_calc_r1-agt_starter_backend'));
    expect(onInspectInvocation).toHaveBeenLastCalledWith('inv_be_own');
    expect(TOKEN_VIOLATION.test(container.innerHTML)).toBe(false);
  });

  it('opens lazy InvocationInspectorDrawer from SessionGraphView node link, jumps to consult, and opens directly from TurnView rows', async () => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    const base = makeStarterCalcSession();
    const session: Session = { ...base, active_turn_id: 'trn_calc_2', linked_run_id: 'run_calc_1' };
    const invocations = [
      makeInvocation('inv_arch_1', 'agt_starter_architect', 'agt_starter_architect', 1),
      makeInvocation('inv_be_1', 'agt_starter_backend', 'agt_starter_backend', 1),
    ];
    const details: Readonly<Record<string, InvocationDetailResponse>> = {
      inv_arch_1: makeDetail('inv_arch_1', 'agt_starter_architect', 'Architect', 'inv_be_1'),
      inv_be_1: makeDetail('inv_be_1', 'agt_starter_backend', 'Backend Dev', undefined, 'inv_arch_1'),
    };
    const getInvocationDetail = vi.fn(async (id: string): Promise<InvocationDetailResponse> => {
      const found = details[id];
      if (found === undefined) throw new Error(`Missing ${id}`);
      return found;
    });
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:4310'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), getInvocationDetail };
    // The person picked step 2: unpicked, the step that waits for them (step 4) would come first.
    useNavigationStore.getState().setActiveTurnId('trn_calc_2');
    const { rerender } = render(
      <SessionWorkspace
        session={session} activeTab="graph" agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" invocations={invocations} onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />,
    );
    const inspectBtn = await screen.findByTestId('graph-agent-inspect-trn_calc_2-agt_starter_architect');
    fireEvent.click(inspectBtn);
    await waitFor(() => { expect(screen.getByTestId('invocation-inspector-drawer').textContent).toContain('Output from Architect'); });
    expect(getInvocationDetail).toHaveBeenCalledWith('inv_arch_1');

    fireEvent.click(screen.getByTestId('tool-call-consult-tc_consult_1'));
    await waitFor(() => { expect(screen.getByTestId('invocation-inspector-drawer').textContent).toContain('Output from Backend Dev'); });
    expect(getInvocationDetail).toHaveBeenCalledWith('inv_be_1');

    fireEvent.click(screen.getByRole('button', { name: 'Close drawer' }));
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();

    rerender(
      <SessionWorkspace
        session={session} activeTab="turn" agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" invocations={invocations} onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />,
    );
    const row = await screen.findByTestId('turn-invocation-row-inv_arch_1');
    expect(row.textContent).toContain('Architect');
    expect(row.textContent).toContain('Round 1');
    fireEvent.click(row);
    await waitFor(() => { expect(screen.getByTestId('invocation-inspector-drawer').textContent).toContain('Output from Architect'); });
    expect(TOKEN_VIOLATION.test(document.body.innerHTML)).toBe(false);
    useNavigationStore.getState().setActiveTurnId(null);
  });

  it('opens the inspector under the session header, closes it by its button, by Escape from its Inspect and by that Inspect again, gives focus back and keeps its width', async () => {
    window.localStorage.removeItem('prometheon.invocationInspector.width');
    const session: Session = { ...makeStarterCalcSession(), active_turn_id: 'trn_calc_2', linked_run_id: 'run_calc_1' };
    const invocations = [makeInvocation('inv_arch_1', 'agt_starter_architect', 'agt_starter_architect', 1)];
    const getInvocationDetail = vi.fn(async (): Promise<InvocationDetailResponse> => makeDetail('inv_arch_1', 'agt_starter_architect', 'Architect'));
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:4310'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), getInvocationDetail };
    render(
      <SessionWorkspace
        session={session} activeTab="graph" agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" invocations={invocations} onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />,
    );
    const inspect = await screen.findByTestId('graph-agent-inspect-trn_calc_2-agt_starter_architect');
    const open = async (): Promise<HTMLElement> => {
      inspect.focus();
      fireEvent.click(inspect);
      return screen.findByTestId('invocation-inspector-drawer');
    };

    // It sits in the session's own drawer place, below the header, named by its header, with its Inspect pressed.
    let drawer = await open();
    expect(screen.getByTestId('session-drawer-host').contains(drawer)).toBe(true);
    expect(screen.getByTestId('session-workspace').querySelector('header')?.contains(drawer)).toBe(false);
    const title = document.getElementById(drawer.getAttribute('aria-labelledby') ?? '');
    expect(title?.textContent).toBe('Architect');
    await waitFor(() => { expect(screen.getByTestId('invocation-status-badge').textContent).toBe('Succeeded'); });
    expect(inspect.getAttribute('aria-pressed')).toBe('true');

    // Its button closes it and gives the focus back to the Inspect that opened it.
    fireEvent.click(screen.getByRole('button', { name: 'Close drawer' }));
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();
    expect(document.activeElement).toBe(inspect);
    expect(inspect.getAttribute('aria-pressed')).toBe('false');

    // Escape closes it, also while the focus is still on the Inspect (the node keeps only Enter and Space to itself).
    await open();
    inspect.focus();
    fireEvent.keyDown(inspect, { key: 'Escape' });
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();

    // The same Inspect opens and closes it.
    await open();
    fireEvent.click(inspect);
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();

    // A width set once is the width it opens with next time.
    drawer = await open();
    const handle = within(drawer).getByRole('separator');
    const before = Number(handle.getAttribute('aria-valuenow'));
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    const after = Number(handle.getAttribute('aria-valuenow'));
    expect(after).toBeGreaterThan(before);
    expect(window.localStorage.getItem('prometheon.invocationInspector.width')).toBe(String(after));
    fireEvent.click(screen.getByRole('button', { name: 'Close drawer' }));
    drawer = await open();
    expect(within(drawer).getByRole('separator').getAttribute('aria-valuenow')).toBe(String(after));
  });

  it('loads session invocations when linked_run_id is null, omits intra-turn self-loop edges, and clears pulse on failed consult finish', async () => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    const stream = makeFakeEventStream();
    useSessionStore.getState().setEventStreamClient(stream.client);
    const base = makeStarterCalcSession();
    const session: Session = { ...base, active_turn_id: 'trn_calc_r1', linked_run_id: null };
    const listSessionInvocations = vi.fn(async (): Promise<InvocationRecord[]> => [
      { ...makeInvocation('inv_r1_be', 'agt_starter_backend', 'agt_starter_backend', 1), session_id: session.id, turn_id: 'trn_calc_r1' },
    ]);
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:4310'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), listSessionInvocations };

    render(
      <SessionWorkspace
        session={session} activeTab="graph" agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />,
    );
    await waitFor(() => { expect(listSessionInvocations).toHaveBeenCalledWith(session.id); });
    await screen.findByTestId('graph-agent-inspect-trn_calc_r1-agt_starter_backend');

    // Intra-turn consult inside trn_calc_r1 activates agent badges without adding a self-loop talk edge.
    stream.emit('consult_asked', {
      conversation_id: 'talk_intra', thread_id: 'conv_intra',
      from_node: 'agt_starter_backend', to_node: 'agt_starter_frontend',
      from_invocation_id: 'inv_r1_be', consult_invocation_id: 'inv_consult_fail', preview: 'Prop shape?',
    }, 1);
    expect(screen.getByTestId('session-graph-canvas').getAttribute('data-active-consult-edges')).toBe('');
    expect(screen.getByTestId('graph-turn-agent-trn_calc_r1-agt_starter_backend').getAttribute('data-consult-active')).toBe('true');

    // Consult invocation finishes without consult_answered (timeout/cancel) -> active pulse clears.
    stream.emit('invocation_finished', {
      invocation_id: 'inv_consult_fail', run_id: 'run_1', node_id: 'agt_starter_frontend', succeeded: false, duration_ms: 300,
    }, 2);
    expect(screen.getByTestId('graph-turn-agent-trn_calc_r1-agt_starter_backend').getAttribute('data-consult-active')).toBeNull();
  });
});

describe('live activity on graph nodes and in the invocation inspector (LIVE-04B)', () => {
  const SESSION_ID = 'ses_live_graph';
  const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;

  class FakeSocket implements EventWebSocketLike {
    readyState = 0;
    readonly url: string;
    readonly sent: string[] = [];
    private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
    constructor(url: string) { this.url = url; }
    send(data: string): void { this.sent.push(data); }
    close(): void { this.readyState = 3; }
    addEventListener(type: string, listener: (event: unknown) => void): void { this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]); }
    /** A session socket's replay is empty: the daemon says at once that it is over. */
    open(): void {
      this.readyState = 1;
      for (const l of this.listeners.get('open') ?? []) l({});
      if (this.url.includes('/ws/sessions/')) this.emit({ seq: 0, ts_utc_ms: 1, invocation_id: '', session_id: SESSION_ID, payload: { type: 'replay_done' } });
    }
    emit(frame: unknown): void { for (const l of this.listeners.get('message') ?? []) l({ data: JSON.stringify(frame) }); }
    /** The invocations followed now, from the follow and unfollow commands sent. */
    followed(): ReadonlySet<string> {
      const now = new Set<string>();
      for (const command of this.sent.map((s): unknown => JSON.parse(s))) {
        if (typeof command !== 'object' || command === null) continue;
        if ('follow' in command && typeof command.follow === 'string') now.add(command.follow);
        if ('unfollow' in command && typeof command.unfollow === 'string') now.delete(command.unfollow);
      }
      return now;
    }
  }
  let sockets: FakeSocket[] = [];
  const sessionSocket = (): FakeSocket => {
    const found = sockets.find((s) => s.url.includes('/ws/sessions/'));
    if (found === undefined) throw new Error('no session socket');
    return found;
  };
  const send = (frame: unknown): void => { act(() => { sessionSocket().emit(frame); }); };
  const durable = (seq: number, id: string, event: Readonly<Record<string, unknown>>): unknown =>
    ({ seq, ts_utc_ms: seq, session_id: SESSION_ID, invocation_id: id, payload: { stream: 'session', event: { invocation_id: id, ...event } } });
  const started = (seq: number, id: string, agentId: string): unknown => durable(seq, id, { type: 'invocation_started', node_id: agentId, agent_id: agentId });
  const ephemeral = (id: string, payload: Readonly<Record<string, unknown>>): unknown => ({ seq: 0, ts_utc_ms: 1, invocation_id: id, session_id: SESSION_ID, payload });
  const progress = (id: string, body: Readonly<Record<string, unknown>>): unknown => ephemeral(id, { type: 'progress', ...body });
  const calls = (from: number, to: number, ok: boolean | null): unknown[] =>
    Array.from({ length: to - from + 1 }, (_, i) => ({ seq: from + i, name: 'Read', summary: `file ${String(from + i)}`, ok }));
  const toolSeqs = (): string[] => screen.getAllByTestId(/^live-tool-call-/).map((el) => el.getAttribute('data-testid') ?? '');

  function makeLiveSession(): Session {
    return makeSession({
      id: SESSION_ID, status: 'Running', linked_run_id: 'run_live', active_turn_id: 'trn_live', cards: [makeCard({ code: 'C-7' })],
      turns: [makeTurn({
        id: 'trn_live', session_id: SESSION_ID, order_index: 0, title: '1 Build', status: 'Running',
        agents: [
          makeExec({ agent_id: 'agt_arch', agent_name: 'Architect', status: 'Running' }),
          makeExec({ agent_id: 'agt_be', agent_name: 'Backend Dev', status: 'Running' }),
        ],
      })],
    });
  }

  beforeEach(() => {
    sockets = [];
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4310',
      webSocketFactory: (url): EventWebSocketLike => { const s = new FakeSocket(url); sockets.push(s); return s; },
    }));
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    useSessionStore.getState().reset();
  });

  it('shows state, elapsed time, the tightest-limit ring and the card on each running agent from one shared ticker, and lets go when it leaves', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    vi.setSystemTime(100_000);
    const view = render(<SessionGraphView session={makeLiveSession()} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    act(() => { sessionSocket().open(); });
    send(started(1, 'inv_arch', 'agt_arch'));
    send(started(2, 'inv_be', 'agt_be'));
    expect(sessionSocket().followed()).toEqual(new Set(['inv_arch', 'inv_be']));
    expect(screen.queryByTestId('graph-live-badge-inv_arch')).toBeNull();

    send(progress('inv_arch', {
      state: { kind: 'tool_call', tool_name: 'Bash' }, elapsed_ms: 61_000, tightest_limit_ratio: 0.85, tightest_limit: 'turns',
      active_card_id: 'crd_C-7', telemetry: 'unreported', last_action: 'Edit {"file_path":"src/hero.css"}',
    }));
    send(progress('inv_be', { state: { kind: 'thinking' }, elapsed_ms: 5_000 }));
    expect(screen.getByTestId('graph-live-badge-inv_arch').className).toContain('tabular-nums');
    // A third line while it runs: what it did last. The model stays on the line above it.
    expect(screen.getByTestId('graph-live-action-inv_arch').textContent).toBe('Edit src/hero.css');
    expect(screen.queryByTestId('graph-live-action-inv_be')).toBeNull();
    expect(screen.getByTestId('graph-agent-facts-trn_live-agt_arch-ids').textContent).toBe('test-model');
    expect(screen.getByTestId('graph-live-state-inv_arch').textContent).toBe('Using Bash');
    expect(screen.getByTestId('graph-live-card-inv_arch').textContent).toBe('C-7');
    expect(screen.getByTestId('graph-live-ring-inv_arch').getAttribute('data-limit-tone')).toBe('warning');
    expect(screen.getByTestId('graph-live-ring-inv_arch').getAttribute('aria-label')).toBe('Turn limit: 85% used');
    expect(screen.queryByTestId('graph-live-ring-inv_be')).toBeNull();

    expect(vi.getTimerCount()).toBe(1);
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(screen.getByTestId('graph-live-elapsed-inv_arch').textContent).toBe('1:03');
    expect(screen.getByTestId('graph-live-elapsed-inv_be').textContent).toBe('0:07');

    const states: ReadonlyArray<readonly [Readonly<Record<string, unknown>>, string | null]> = [
      [{ kind: 'starting' }, 'Starting'], [{ kind: 'writing' }, 'Writing'], [{ kind: 'waiting_answer' }, 'Waiting for an answer'],
      [{ kind: 'waiting_plan' }, 'Waiting for the plan'], [{ kind: 'checking_output' }, 'Checking the output'], [{ kind: 'stuck' }, 'Stuck'],
      [{ kind: 'compacting' }, null],
    ];
    states.forEach(([state, label], i) => {
      send(progress('inv_be', { state, elapsed_ms: 8_000 + i * 600, tightest_limit_ratio: 0.96, tightest_limit: 'time' }));
      expect(screen.queryByTestId('graph-live-state-inv_be')?.textContent ?? null).toBe(label);
    });
    expect(screen.getByTestId('graph-live-ring-inv_be').getAttribute('data-limit-tone')).toBe('error');

    // #44: while its sub-agents work, a quiet state reads as working with them; one that says more keeps its words.
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_be: { active_subagents: 2, total_subagents: 2 } } }); });
    send(progress('inv_be', { state: { kind: 'starting' }, elapsed_ms: 39_000 }));
    expect(screen.getByTestId('graph-live-state-inv_be').textContent).toBe('Working with 2 helpers');
    send(progress('inv_be', { state: { kind: 'waiting_answer' }, elapsed_ms: 40_000 }));
    expect(screen.getByTestId('graph-live-state-inv_be').textContent).toBe('Waiting for an answer');
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_be: { active_subagents: 1, total_subagents: 2 } } }); });
    send(progress('inv_be', { state: { kind: 'thinking' }, elapsed_ms: 41_000 }));
    expect(screen.getByTestId('graph-live-state-inv_be').textContent).toBe('Working with 1 helper');
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_be: { active_subagents: 0, total_subagents: 2 } } }); });
    expect(screen.getByTestId('graph-live-state-inv_be').textContent).toBe('Thinking');
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: {} }); });

    expect(screen.queryByTestId('graph-live-overflow')).toBeNull();
    act(() => { useRunTelemetryStore.setState({ liveOverflow: 2 }); });
    expect(screen.getAllByTestId('graph-live-overflow').map((el) => el.textContent)).toEqual(['2 more running without live detail']);
    act(() => { useRunTelemetryStore.setState({ liveOverflow: 0 }); });

    send(durable(3, 'inv_be', { type: 'invocation_finished', run_id: 'run_live', node_id: 'agt_be', succeeded: true, duration_ms: 9_000 }));
    expect(screen.queryByTestId('graph-live-badge-inv_be')).toBeNull();
    expect(useRunTelemetryStore.getState().liveByInvocationId['inv_be']).toBeUndefined();
    expect(TOKEN_VIOLATION.test(view.container.innerHTML)).toBe(false);

    view.unmount();
    expect(sessionSocket().followed()).toEqual(new Set());
    expect(useRunTelemetryStore.getState().liveByInvocationId).toEqual({});
    expect(vi.getTimerCount()).toBe(0);
  });

  it('streams reasoning, the answer and a growing tool list in the inspector with no token number until one is reported, then reads the record of a cut run', async () => {
    const getInvocationDetail = vi.fn(async (id: string): Promise<InvocationDetailResponse> => ({
      id, run_id: 'run_live', node_id: 'agt_arch', agent_id: 'agt_arch', iteration: 1, is_demo: false, succeeded: false,
      started_at_utc_ms: 1, duration_ms: 1_800, input_tokens: 900, output_tokens: 40, incomplete_metrics: true, error_class: 'cancelled',
    }));
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:4310'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), getInvocationDetail };
    render(
      <SessionWorkspace
        session={makeLiveSession()} activeTab="graph" agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" invocations={[]} onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />,
    );
    await screen.findByTestId('graph-node-trn_live');
    act(() => { sessionSocket().open(); });
    send(started(1, 'inv_arch', 'agt_arch'));
    send(progress('inv_arch', {
      state: { kind: 'tool_call', tool_name: 'Read' }, telemetry: 'not_reported_until_end', elapsed_ms: 1_000,
      last_action: 'Read src/app.ts', recent_tool_calls: calls(1, 2, null), tool_calls_total: 2,
    }));
    fireEvent.click(await screen.findByTestId('graph-agent-inspect-trn_live-agt_arch'));
    await screen.findByTestId('live-activity-section');
    // While it runs the drawer is titled with the agent and its card, not "Invocation" over an id.
    send(progress('inv_arch', { state: { kind: 'tool_call', tool_name: 'Read' }, telemetry: 'not_reported_until_end', elapsed_ms: 1_200, active_card_id: 'crd_C-7', last_action: 'Read src/app.ts' }));
    expect([document.querySelector('[data-testid="invocation-inspector-drawer"] h2')?.textContent, screen.getByTestId('invocation-card-badge').textContent]).toEqual(['Architect', 'C-7']);
    send(ephemeral('inv_arch', { type: 'reasoning_delta', text: 'Check the layout' }));
    send(ephemeral('inv_arch', { type: 'text_delta', text: 'Hello ' }));
    send(ephemeral('inv_arch', { type: 'text_delta', text: 'world' }));
    expect(screen.getByTestId('live-activity-state').textContent).toBe('Using Read');
    // What it does now, in one sentence from its current call.
    expect(screen.getByTestId('inspect-now').textContent).toBe('Reading file 2');
    expect(screen.getByTestId('live-activity-tokens-unreported').textContent).toBe('Tokens not reported');
    expect(screen.queryByTestId('live-activity-tokens')).toBeNull();
    // The reasoning waits behind its toggle; the answer so far reads as text, not as a terminal box.
    expect(screen.getByTestId('live-activity-reasoning').textContent).toBe('Check the layout');
    expect(screen.getByTestId('inspect-reasoning-toggle').getAttribute('aria-expanded')).toBe('false');
    expect(screen.getByTestId('live-activity-text').textContent).toBe('Hello world');
    expect(screen.getByTestId('live-activity-text').querySelector('p')?.textContent).toBe('Hello world');
    expect(screen.getByTestId('live-activity-text').querySelector('pre')).toBeNull();
    expect(toolSeqs()).toEqual(['live-tool-call-1', 'live-tool-call-2']);
    expect(screen.queryByTestId('live-activity-incomplete')).toBeNull();
    expect(getInvocationDetail).not.toHaveBeenCalled();

    send(progress('inv_arch', {
      state: { kind: 'writing' }, telemetry: 'incomplete', reported_tokens: { input_tokens: 900, output_tokens: 40 }, elapsed_ms: 1_600,
      recent_tool_calls: calls(2, 5, true), tool_calls_total: 5,
    }));
    expect(toolSeqs()).toEqual([1, 2, 3, 4, 5].map((n) => `live-tool-call-${String(n)}`));
    expect(screen.getByTestId('live-activity-tool-total').textContent).toBe('5');
    expect(screen.getByTestId('live-activity-tokens').textContent).toContain('940');
    expect(screen.getByTestId('live-activity-tokens').getAttribute('title')).toContain('900');
    expect(screen.getByTestId('live-activity-incomplete').textContent).toBe('Incomplete');

    // #44 in the drawer too: while its helpers work and it only thinks, its header and "Now" say so, as the Graph row does.
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_arch: { active_subagents: 2, total_subagents: 2 } } }); });
    send(progress('inv_arch', { state: { kind: 'thinking' }, telemetry: 'incomplete', elapsed_ms: 1_700 }));
    expect([screen.getByTestId('live-activity-state').textContent, screen.getByTestId('inspect-now').textContent]).toEqual(['Working with 2 helpers', 'Working with 2 helpers']);
    send(progress('inv_arch', { state: { kind: 'waiting_answer' }, telemetry: 'incomplete', elapsed_ms: 1_750 }));
    expect(screen.getByTestId('live-activity-state').textContent).toBe('Waiting for an answer');

    send(durable(2, 'inv_arch', { type: 'invocation_finished', run_id: 'run_live', node_id: 'agt_arch', succeeded: false, error_class: 'cancelled', duration_ms: 1_800 }));
    expect(await screen.findByTestId('invocation-incomplete-badge')).toBeTruthy();
    expect(screen.queryByTestId('live-activity-section')).toBeNull();
    expect(getInvocationDetail).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('invocation-tokens').textContent).toContain('900');
    expect(useRunTelemetryStore.getState().liveByInvocationId['inv_arch']).toBeUndefined();
    expect(TOKEN_VIOLATION.test(document.body.innerHTML)).toBe(false);
  });

  it('keeps a run\'s sub-agent badge from its end until its record counts them: no blink', () => {
    const session = makeLiveSession();
    const record: InvocationRecord = {
      id: 'inv_arch', run_id: 'run_live', node_id: 'agt_arch', agent_id: 'agt_arch', iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1_000, input_tokens: 9, output_tokens: 1, incomplete_metrics: false, turn_id: 'trn_live', sub_agent_count: 2,
    };
    const Graph = (p: { readonly invocations: readonly InvocationRecord[] }): ReactElement => (
      <SessionGraphView session={session} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} invocations={p.invocations} />
    );
    const view = render(<Graph invocations={[]} />);
    const count = (): string | null => screen.queryByTestId('graph-inside-trn_live-agt_arch-open-count')?.textContent ?? null;
    act(() => { sessionSocket().open(); });
    send(started(1, 'inv_arch', 'agt_arch'));
    act(() => { useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_arch: { active_subagents: 2, total_subagents: 2, working: [] } } }); });
    expect(count()).toBe('2 sub-agents · 2 running');
    // Its end drops the live count before the record comes: the last count stays, none at work.
    send(durable(2, 'inv_arch', { type: 'invocation_finished', run_id: 'run_live', node_id: 'agt_arch', succeeded: true, duration_ms: 1_000 }));
    expect(useRunTelemetryStore.getState().liveInsideByInvocationId['inv_arch']).toBeUndefined();
    expect(count()).toBe('2 sub-agents');
    view.rerender(<Graph invocations={[record]} />);
    expect(count()).toBe('2 sub-agents');
  });

  it('writes the card code once on a node: the live badge leaves it out when the node\'s card chip shows that card', () => {
    const flow: FlowConfigFile = {
      schema_version: 1, flow_id: 'flw_live', name: 'Live', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
      start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
      turns: [], inputs: [], loops: [], connections: [], agents: [{ node_id: 'n_arch', label: 'Architect', agent_id: 'agt_arch', position: { x: 0, y: 0 } }],
    };
    const session: Session = {
      ...makeLiveSession(), launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: 1 },
      active_nodes: [{ node_id: 'n_arch', card_ids: ['crd_C-7'], active_count: 1 }],
    };
    render(<SessionGraphView session={session} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    act(() => { sessionSocket().open(); });
    send(started(1, 'inv_arch', 'agt_arch'));
    send(progress('inv_arch', { state: { kind: 'writing' }, elapsed_ms: 48_000, active_card_id: 'crd_C-7' }));
    expect(screen.getByTestId('graph-card-chip-C-7')).toBeTruthy();
    expect(screen.getByTestId('graph-live-elapsed-inv_arch').textContent).toBe('0:48');
    expect(screen.queryByTestId('graph-live-card-inv_arch')).toBeNull();
  });

  it('Inspect on a running node opens its running invocation when the graph opened after the start', async () => {
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:4310'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), getInvocationDetail: vi.fn() };
    const session = makeLiveSession();
    const Workspace = (p: { readonly graph: boolean }): ReactElement => (
      <SessionWorkspace
        session={session} activeTab={p.graph ? 'graph' : 'summary'} agents={[]} flows={[]} spec003Client={spec003Client}
        apiBaseUrl="http://127.0.0.1:4310" invocations={[]} onChangeTab={vi.fn()} onBackToHome={vi.fn()}
      />
    );
    const { rerender } = render(<Workspace graph={false} />);
    act(() => { sessionSocket().open(); });
    send(started(1, 'inv_arch', 'agt_arch'));
    // The graph's own listener joins the open socket: no replay, so only the store's list names the run.
    rerender(<Workspace graph />);
    await screen.findByTestId('graph-node-trn_live');
    send(progress('inv_arch', { state: { kind: 'writing' }, elapsed_ms: 1_000 }));
    fireEvent.click(await screen.findByTestId('graph-agent-inspect-trn_live-agt_arch'));
    await screen.findByTestId('live-activity-section');
    expect(screen.getByTestId('live-activity-state').textContent).toBe('Writing');
    expect(spec003Client.getInvocationDetail).not.toHaveBeenCalled();
  });
});

describe('the off-by-default Breaker in a session of the standard team (1440x900)', () => {
  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  // The launch switch that turns it on is driven in sessionLaunch.test.tsx.
  it('draws no Breaker in a session that never ran it, and draws one that ran among the loop workers, not the checkers', () => {
    expect(window.innerWidth).toBe(1440);
    useAgentRosterStore.setState({ agents: createStarterAgents(1_765_000_000_000) });
    const base = makeStarterCalcSession();
    const offView = render(<GraphHarness session={base} initialTurnId="trn_calc_3" />);
    expect(screen.queryByTestId('graph-turn-agent-trn_calc_3-agt_starter_breaker')).toBeNull();
    offView.unmount();

    const breaker = makeExec({ agent_id: 'agt_starter_breaker', agent_name: 'Breaker', agent_role: 'Adversarial Tester' });
    const withBreaker: Session = {
      ...base,
      turns: base.turns.map((t) =>
        t.id === 'trn_calc_3' ? { ...t, agents: [...t.agents.slice(0, 2), breaker, ...t.agents.slice(2)] } : t,
      ),
    };
    const view = render(<GraphHarness session={withBreaker} initialTurnId="trn_calc_3" />);
    const agent = screen.getByTestId('graph-turn-agent-trn_calc_3-agt_starter_breaker');
    // Its answer is code, not a verdict: it works in the loop and QA still checks.
    expect(screen.getByTestId('session-graph-loop-workers-trn_calc_3').textContent).toContain('Breaker');
    const verifiers = screen.getByTestId('session-graph-loop-verifiers-trn_calc_3').textContent;
    expect(verifiers).toContain('QA');
    expect(verifiers).not.toContain('Breaker');
    const tokenViolation = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;
    for (const el of [agent, ...agent.querySelectorAll('*')]) {
      expect(el.getAttribute('class') ?? '').not.toMatch(tokenViolation);
    }
    view.unmount();
  });
});

describe('a step with a gate follows its agents (UIFIX-TURN, finding #20, 1440x900)', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
  });

  const planning = (status: 'Running' | 'WaitingForYou' | 'Pending', agentStatus?: 'Running'): Session => makeSession({
    id: 'ses_gated_graph', status: 'Running',
    turns: [
      makeTurn({ id: 'trn_spec', session_id: 'ses_gated_graph', order_index: 0, title: '1 Spec', status: 'Done', agents: [makeExec({ agent_id: 'agt_arch', agent_name: 'Architect' })] }),
      makeTurn({
        id: 'trn_plan', session_id: 'ses_gated_graph', order_index: 1, title: '2 Planning', human_gate: true, status,
        // As the daemon does: a step waiting at its gate moves its agents to waiting too.
        agents: [makeExec({ agent_id: 'agt_pm', agent_name: 'PM', status: agentStatus ?? (status === 'Running' ? 'Running' : status) })],
      }),
    ],
  });
  const graph = (session: Session): ReactElement => (
    <SessionGraphView session={session} selectedTurnId="trn_plan" onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />
  );

  it('draws the running agent with one quiet gate line, and the well only while the step needs the person', () => {
    const view = render(graph(planning('Running')));
    expect(screen.getByTestId('graph-turn-agent-trn_plan-agt_pm').textContent).toContain('PM');
    expect(screen.queryByTestId('graph-gate-trn_plan')).toBeNull();
    expect(screen.getByTestId('graph-gate-note-trn_plan').textContent).toBe('Asks you at this step');
    // The step's status is a glyph shape, never a colour alone.
    expect(screen.getByTestId('graph-turn-status-trn_plan').getAttribute('data-shape')).toBe('running');
    expect(screen.getByTestId('graph-turn-status-trn_spec').getAttribute('data-shape')).toBe('done');
    // The agent's name takes the row's ink, so a theme that recolours the row keeps it readable.
    const row = screen.getByTestId('graph-turn-agent-trn_plan-agt_pm');
    expect(row.className).toContain('text-card-foreground');
    expect(within(row).getByText('PM').className).not.toMatch(/\btext-/);
    view.unmount();

    // Waiting at its gate: the well, without the agents.
    render(graph(planning('WaitingForYou')));
    expect(screen.getByTestId('graph-gate-trn_plan').textContent).toContain('Waits for you');
    expect(screen.queryByTestId('graph-turn-agent-trn_plan-agt_pm')).toBeNull();
    expect(screen.getByTestId('graph-turn-status-trn_plan').getAttribute('data-shape')).toBe('blocked');
    cleanup();

    // Waiting at its gate while its agent still works: the agent stays, and "Waits for you" is not said.
    render(graph(planning('WaitingForYou', 'Running')));
    expect(screen.getByTestId('graph-turn-agent-trn_plan-agt_pm').textContent).toContain('PM');
    expect(screen.queryByTestId('graph-gate-trn_plan')).toBeNull();
    expect(screen.getByTestId('graph-gate-note-trn_plan').textContent).toBe('Asks you at this step');
    cleanup();

    // An open gate on a step not yet started: Needs you.
    useSessionStore.setState({ gates: [{ gate_id: 'gate_p', session_id: 'ses_gated_graph', kind: 'pre_turn_wait_for_me', version: 1, prompt: 'Planning waits for you', turn_id: 'trn_plan', card_id: null, opened_at_utc_ms: 1 }] });
    const pending = render(graph(planning('Pending')));
    expect(screen.getByTestId('graph-gate-trn_plan').textContent).toContain('Needs you');
    expect(screen.queryByTestId('graph-gate-note-trn_plan')).toBeNull();
    pending.unmount();

    // The same open gate while the step's agent runs (FINDINGS #20): the agent, then one line.
    render(graph(planning('Running')));
    expect(screen.getByTestId('graph-turn-agent-trn_plan-agt_pm').textContent).toContain('PM');
    expect(screen.queryByTestId('graph-gate-trn_plan')).toBeNull();
    expect(screen.getByTestId('graph-needs-you-note-trn_plan').textContent).toBe('Needs you');
  });
});

describe('a failed step says its reason once (SWEEP5, 1440x900)', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
  });

  it('leaves out the lone agent\'s line when it is the step\'s own reason, and keeps it where it names who failed', () => {
    const failure = { kind: 'cli_exit', summary: 'The CLI exited with status 1.', retryable: true, at_utc_ms: 5 } as const;
    const session = makeSession({
      id: 'ses_failed_once', status: 'Failed',
      turns: [
        makeTurn({ id: 'trn_one', session_id: 'ses_failed_once', order_index: 0, title: 'Write', status: 'Failed', failure, agents: [makeExec({ agent_id: 'agt_w', agent_name: 'Writer', status: 'Failed', failure })] }),
        makeTurn({
          id: 'trn_two', session_id: 'ses_failed_once', order_index: 1, title: 'Build', status: 'Failed', failure,
          agents: [makeExec({ agent_id: 'agt_a', agent_name: 'Coder', status: 'Failed', failure }), makeExec({ agent_id: 'agt_b', agent_name: 'Tester', status: 'Done' })],
        }),
      ],
    });
    render(<SessionGraphView session={session} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    expect(screen.getByTestId('graph-turn-reason-trn_one').textContent).toContain('The CLI exited with status 1.');
    expect(screen.queryByTestId('graph-agent-reason-trn_one-agt_w')).toBeNull();
    // Two agents: the row of the one that failed still says why.
    expect(screen.getByTestId('graph-agent-reason-trn_two-agt_a').textContent).toContain('The CLI exited with status 1.');
  });

  it('says there are no talk lines instead of offering to hide them when no agent may talk', () => {
    render(<SessionGraphView session={makeSession({ id: 'ses_quiet', turns: [makeTurn({ id: 'trn_q', session_id: 'ses_quiet', order_index: 0, title: 'Write', agents: [makeExec({ agent_id: 'agt_w', agent_name: 'Writer' })] })] })} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    fireEvent.click(screen.getByTestId('session-graph-view-options'));
    const toggle = screen.getByTestId('graph-toggle-talk-lines');
    expect(toggle.hasAttribute('disabled')).toBe(true);
    expect(toggle.getAttribute('title')).toBe('No agent in this session may talk with another, so there are no talk lines');
  });
});

describe('the strip under the Graph shows no figure before there is one (SWEEP6, 1440x900)', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
  });

  const one = (status: 'Running' | 'Done', figures: boolean): Session => makeSession({
    id: 'ses_strip', status: status === 'Running' ? 'Running' : 'Completed',
    turns: [makeTurn({
      id: 'trn_code', session_id: 'ses_strip', order_index: 0, title: 'Code', status,
      agents: [makeExec({ agent_id: 'agt_c', agent_name: 'Coder', status, ...(figures ? { duration_ms: 4_000, tokens: { input_tokens: 1_200, output_tokens: 300 } } : {}) })],
    })],
  });
  const strip = (session: Session): ReactElement => (
    <SessionGraphView session={session} selectedTurnId="trn_code" onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />
  );

  it('leaves out the time, "0 in / 0 out" and "0 recorded outputs" while the agent runs with none, and shows them once it has ended', () => {
    const view = render(strip(one('Running', false)));
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_c'));
    const panel = screen.getByTestId('graph-agent-detail-panel');
    expect(within(panel).queryByTestId('graph-agent-detail-time')).toBeNull();
    expect(within(panel).queryByTestId('graph-agent-detail-tokens')).toBeNull();
    expect(screen.getByTestId('graph-inspector-strip').textContent).not.toContain('0 recorded outputs');
    view.unmount();

    render(strip(one('Done', true)));
    // The canvas clips without being a scroll box, so nothing can scroll its HUD out of it (bug 46).
    const canvas = screen.getByTestId('session-graph-canvas');
    expect(canvas.className).toContain('overflow-clip');
    expect(canvas.className).not.toContain('overflow-hidden');
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_c'));
    const done = screen.getByTestId('graph-agent-detail-panel');
    expect(within(done).getByTestId('graph-agent-detail-time').textContent).toBe('4 s');
    expect(within(done).getByTestId('graph-agent-detail-tokens').textContent).toContain('1,200');
  });
});

describe('agent rows say who runs, on what, and with whom they may talk (UIFIX-CARDSA, 1440x900)', () => {
  afterEach(() => {
    cleanup();
    useAgentRosterStore.setState({ agents: [], harnesses: [] });
  });
  const profile = (id: string, name: string): AgentProfile => {
    const base = createStarterAgents(1)[0];
    if (base === undefined) throw new Error('no starter agent');
    if (base.runtime.runtime_kind !== 'cli_harness') throw new Error('starter agent runs no CLI');
    return { ...base, id, name, runtime: { ...base.runtime, provider: 'ClaudeCode', model: 'sonnet', effort: 'low' } };
  };
  const claudeCode = (multiAgent: boolean): HarnessOverview => ({
    descriptor: {
      harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
      capabilities: {},
      commands: [], models: [],
      ...(multiAgent ? { multi_agent: { prompt_line: 'Use multiple agents for this.' } } : {}),
    },
    detection: { harness_id: 'ClaudeCode', installed: true, version: '2.1.0', resolved_path: '/usr/local/bin/claude', login: 'unknown' },
  });
  const FLOW: FlowConfigFile = {
    schema_version: 1, flow_id: 'flw_cards', name: 'Cards', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
    turns: [
      { id: 'step_spec', order_index: 0, title: 'Spec', description: '', output_name: 'spec', output_kind: 'Text' },
      { id: 'step_build', order_index: 1, title: 'Build', description: '', output_name: 'site', output_kind: 'Code' },
    ],
    inputs: [], loops: [], connections: [],
    agents: [
      { node_id: 'n_pm', label: 'PM', agent_id: 'agt_pm', turn_id: 'step_spec', position: { x: 0, y: 0 }, overrides: { model: 'opus', effort: 'high', multi_agent: false } },
      { node_id: 'n_rev', label: 'Reviewer', agent_id: 'agt_rev', turn_id: 'step_spec', position: { x: 0, y: 0 } },
      { node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 'step_build', position: { x: 0, y: 0 } },
    ],
    talk_lines: [
      { id: 'tl_pm_rev', from_node: 'n_pm', to_node: 'n_rev', direction: 'one_way' },
      // Bound to the spec step: the Dev of the build step may not use it.
      { id: 'tl_dev_pm', from_node: 'n_dev', to_node: 'n_pm', turn_id: 'step_spec' },
    ],
  };
  const session = (): Session => makeSession({
    id: 'ses_cards', status: 'Running', active_turn_id: 'trn_spec',
    launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1, node_overrides: [{ node_id: 'n_pm', changes: { multi_agent: true } }] },
    turns: [
      makeTurn({
        id: 'trn_spec', session_id: 'ses_cards', step_id: 'step_spec', order_index: 0, round: 0, title: 'Spec', status: 'Done',
        agents: [
          makeExec({ agent_id: 'agt_pm', agent_name: 'PM', model_label: 'sonnet', duration_ms: 192_000, tokens: { input_tokens: 40_000, output_tokens: 8_000 } }),
          makeExec({ agent_id: 'agt_rev', agent_name: 'Reviewer', model_label: 'sonnet' }),
        ],
      }),
      makeTurn({
        id: 'trn_build', session_id: 'ses_cards', step_id: 'step_build', order_index: 1, round: 2, title: 'Build', status: 'Running',
        agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Dev', status: 'Running' })],
      }),
    ],
  });
  const work = (id: string, startedAt: number, over: Partial<InvocationRecord> = {}): InvocationRecord => ({
    id, run_id: 'run_cards', node_id: 'n_pm', agent_id: 'agt_pm', iteration: 1, succeeded: true, started_at_utc_ms: startedAt,
    duration_ms: 1, input_tokens: 0, output_tokens: 0, is_demo: false, incomplete_metrics: false, turn_id: 'trn_spec', kind: 'work', ...over,
  });
  // The PM's first try failed; its second took 92 s. The turn's row says 192 s: the step's time.
  const PM_RUNS: readonly InvocationRecord[] = [
    work('inv_1', 1, { succeeded: false, error_class: 'timeout', duration_ms: 100_000, input_tokens: 30_000, output_tokens: 100 }),
    work('inv_2', 2, { duration_ms: 92_000, input_tokens: 40_000, output_tokens: 8_000 }),
    // The Reviewer answered the PM once: a consultation is not the Reviewer's own work.
    work('inv_consult', 3, { node_id: 'n_rev', agent_id: 'agt_rev', kind: 'consult', duration_ms: 7_000, input_tokens: 5_000, output_tokens: 300 }),
    work('inv_rev', 4, { node_id: 'n_rev', agent_id: 'agt_rev', duration_ms: 24_000, input_tokens: 15_600, output_tokens: 2_700 }),
  ];

  it('writes the CLI, model and effort in mono with the time, tokens and tries, the step\'s output on its line and its spine arrow, and the talk lines\' peers', () => {
    useAgentRosterStore.setState({ agents: [profile('agt_pm', 'PM'), profile('agt_rev', 'Reviewer'), profile('agt_dev', 'Dev')], harnesses: [claudeCode(true)] });
    render(<SessionGraphView session={session()} selectedTurnId="trn_spec" invocations={PM_RUNS} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    // The session's layer and the flow node's own changes win over the agent's settings.
    expect(screen.getByTestId('graph-agent-facts-trn_spec-agt_pm-ids').textContent).toBe('Claude Code · opus · high');
    // Its own latest try's time and tokens, not the step's 3 min 12 s (FINDINGS #42).
    expect(screen.getByTestId('graph-agent-facts-trn_spec-agt_pm-figures').textContent).toBe('1 min 32 s · 48k tok · Try 2');
    // The Reviewer's row carries no tokens on the turn: its run's are shown, its consultation left out.
    expect(screen.getByTestId('graph-agent-facts-trn_spec-agt_rev-figures').textContent).toBe('24 s · 18.3k tok');
    expect(screen.getByTestId('graph-agent-facts-trn_spec-agt_pm-figures').className).toContain('tabular-nums');
    expect(screen.getByTestId('graph-agent-facts-trn_spec-agt_rev-ids').textContent).toBe('Claude Code · sonnet · low');
    expect(screen.getByTestId('graph-agent-face-trn_spec-agt_pm')).toBeTruthy();
    expect(screen.getByTestId('graph-inspector-agent-face-agt_pm')).toBeTruthy();
    // The step line: its output on the right, and its round only past the first.
    expect(screen.getByTestId('graph-turn-output-trn_spec').textContent).toBe('→ spec · Text');
    expect(screen.getByTestId('graph-turn-output-trn_build').textContent).toBe('→ site · Code');
    expect(screen.getByTestId('graph-turn-figures-trn_build').textContent).toContain('Round 2');
    expect(screen.getByTestId('graph-turn-figures-trn_spec').textContent).not.toContain('Round');
    // Can talk: from the session's talk lines, one way, and a line bound to another step is not one.
    expect(screen.getByTestId('graph-turn-consult-chip-trn_spec-Reviewer')).toBeTruthy();
    expect(screen.queryByTestId('graph-agent-can-talk-trn_spec-agt_rev')).toBeNull();
    expect(screen.queryByTestId('graph-agent-can-talk-trn_build-agt_dev')).toBeNull();
    // No output is written again on each row.
    expect(screen.getByTestId('graph-turn-agent-trn_spec-agt_pm').textContent).not.toContain('spec · Text');

    const topology = buildSessionGraphTopology({
      session: session(), filterMode: 'ALL', selectedTurnId: null, heatMode: 'none', showTalkLines: true, onInspect: () => {}, onInspectAgent: () => {},
    });
    const spine = topology.edges.find((e) => e.target === 'graph-turn-trn_build' && e.source === 'graph-turn-trn_spec');
    expect(spine?.label).toBe('spec · Text');
    expect(topology.edges.find((e) => e.target === 'graph-turn-trn_spec')?.label).toBeUndefined();
  });

  it('shows the Multi-agent switch read-only in the agent panel, in the words of its CLI', () => {
    useAgentRosterStore.setState({ agents: [profile('agt_pm', 'PM'), profile('agt_rev', 'Reviewer')], harnesses: [claudeCode(true)] });
    const view = render(<SessionGraphView session={session()} selectedTurnId="trn_spec" invocations={PM_RUNS} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_pm'));
    const panel = screen.getByTestId('graph-agent-detail-panel');
    // The step panel says what the agent's own runs spent (FINDINGS #42).
    expect(within(panel).getByTestId('graph-agent-detail-time').textContent).toBe('1 min 32 s');
    expect(within(panel).getByTestId('graph-agent-detail-tokens').textContent).toContain('40,000');
    expect(within(panel).getByTestId('graph-agent-detail-ids').textContent).toBe('Claude Code · opus · high');
    expect(within(panel).getByTestId('graph-agent-multi-agent').textContent).toBe('Multi-agent · on · Claude Code is asked to split the work between sub-agents.');
    expect(within(panel).getByTestId('graph-consult-target-Reviewer')).toBeTruthy();
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_rev'));
    expect(screen.queryByTestId('graph-agent-multi-agent')).toBeNull();

    act(() => { useAgentRosterStore.setState({ harnesses: [claudeCode(false)] }); });
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_pm'));
    expect(screen.getByTestId('graph-agent-multi-agent').textContent).toBe('Multi-agent · on · Claude Code cannot be asked to use several agents yet.');
    view.unmount();
  });

  it('turns a step card over on its button to what the step did, keeps it turned through live frames, and moves nothing', () => {
    useAgentRosterStore.setState({ agents: [profile('agt_pm', 'PM'), profile('agt_rev', 'Reviewer')], harnesses: [claudeCode(true)] });
    const onSelectTurn = vi.fn();
    const onOpenTurnTab = vi.fn<(id: string) => void>();
    const graph = (s: Session): ReactElement => <SessionGraphView session={s} selectedTurnId={null} invocations={PM_RUNS} onSelectTurn={onSelectTurn} onOpenTurnTab={onOpenTurnTab} onOpenAddTurn={vi.fn()} />;
    const view = render(graph(session()));
    const root = screen.getByTestId('graph-node-trn_spec');
    const handles = (): number => root.querySelectorAll(':scope > .react-flow__handle').length;
    expect(handles()).toBe(6);
    expect(screen.queryByTestId('graph-back-trn_spec')).toBeNull();
    // A short card keeps the least step card height on its front, which its back fills (m6).
    const frontSurface = screen.getByTestId('graph-card-trn_spec-front').firstElementChild;
    expect(frontSurface instanceof HTMLElement ? frontSurface.style.minHeight : null).toBe(`${String(STEP_CARD_MIN_HEIGHT)}px`);

    fireEvent.click(screen.getByTestId('graph-card-trn_spec-turn'));
    expect(screen.getByTestId('graph-card-trn_spec-back').className).toContain('absolute inset-0');
    expect(onSelectTurn).not.toHaveBeenCalled();
    expect(screen.getByTestId('graph-card-trn_spec').getAttribute('data-turned')).toBe('true');
    // The back says, per agent, what the front's row says: its CLI, model and effort, and its tries.
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_pm-runs').textContent).toBe('Claude Code · opus · high');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_pm-spent').textContent).toContain('2 tries');
    // Its own runs' time and tokens there too, and the Reviewer's tokens the turn's row dropped.
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_pm-spent').textContent).toBe('40k in · 8k out · 1 min 32 s · 2 tries');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_rev-spent').textContent).toBe('15.6k in · 2.7k out · 24 s');
    expect(handles()).toBe(6);

    // A live frame rebuilds every node: the card stays turned.
    view.rerender(graph({ ...session(), updated_at_utc_ms: 99 }));
    expect(screen.getByTestId('graph-card-trn_spec').getAttribute('data-turned')).toBe('true');
    expect(screen.getByTestId('graph-card-trn_build').getAttribute('data-turned')).toBe('false');
    fireEvent.click(screen.getByTestId('graph-card-trn_spec-turn'));
    expect(screen.getByTestId('graph-card-trn_spec').getAttribute('data-turned')).toBe('false');
    view.unmount();
  });

  it('fits the canvas into the room its scroll area leaves above the step panel, between its least and largest heights', () => {
    expect(fittedCanvasHeight(0, 0)).toBeNull();
    expect(fittedCanvasHeight(607, 48)).toBe(535);
    // The step panel opens below (#40): the canvas makes room for it, so both are in view.
    expect(fittedCanvasHeight(700, 48, 12 + 180 + 24)).toBe(436);
    // A tall banner above (#34): the Graph keeps a usable height, and the area scrolls to the rest.
    expect(fittedCanvasHeight(607, 520)).toBe(GRAPH_CANVAS_MIN_HEIGHT);
    expect(fittedCanvasHeight(583, 48, 12 + 226 + 24)).toBe(GRAPH_CANVAS_MIN_HEIGHT);
    expect(fittedCanvasHeight(1400, 40)).toBe(GRAPH_CANVAS_MAX_HEIGHT);
  });
});
