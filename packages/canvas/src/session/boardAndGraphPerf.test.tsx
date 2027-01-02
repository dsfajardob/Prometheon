import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type {
  AgentMessageRecord,
  AssetCatalogRecord,
  AssetHandle,
  ConversationRecord,
  FlowGraph,
  InvocationRecord,
  OpenGate,
  SessionCard,
  SessionPipelineNodeSummary,
  SessionPipelineResponse,
  SessionStatus,
} from '@prometheon/contracts';
import {
  composeExpandedPipeline,
  getUnmetCardDependencies,
  useSessionStore,
} from '@prometheon/domain';
import type { RunningInvocation } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import {
  BoardView,
  buildBoardCardIndex,
  computeHoverMarksFromIndex,
  computeUnchosenPrereqs,
} from './BoardView';
import { cardEdges, hoverMarks } from './PlanDependencyOverlay';
import {
  buildSessionGraphTopology,
  computeActiveCards,
  computeOffRoundAgentKeys,
  computeQueueAhead,
  consultsAskedNow,
  countFrameAssets,
} from './SessionGraphView';

/** Deterministic PRNG (Mulberry32) for reproducible seeded DAG parity & stress tests. */
function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function buildSeededCards(count: number, seed: number): SessionCard[] {
  const rand = mulberry32(seed);
  const cards: SessionCard[] = [];
  for (let i = 0; i < count; i += 1) {
    const code = `C-${String(i + 1)}`;
    const column = ALL_BOARD_COLUMNS[Math.floor(rand() * ALL_BOARD_COLUMNS.length)] ?? 'Backlog';
    const deps: string[] = [];
    if (i > 0) {
      const depCount = Math.min(i, Math.floor(rand() * 4));
      for (let d = 0; d < depCount; d += 1) {
        // Prefer nearby predecessors to create multi-hop chains and fan-in diamonds.
        const span = Math.min(i, 12);
        const targetIdx = i - 1 - Math.floor(rand() * span);
        const depCode = `C-${String(targetIdx + 1)}`;
        if (!deps.includes(depCode)) deps.push(depCode);
      }
    }
    cards.push(
      makeCard({
        id: `crd_${String(i + 1)}`,
        session_id: 'ses_perf',
        code,
        title: `Task ${code}`,
        column,
        depends_on_codes: deps,
        iteration: column === 'Backlog' ? 0 : 1,
        taken_back_delivery_id: column === 'Done' && i % 17 === 0 ? `del_${String(i)}` : null,
      }),
    );
  }
  return cards;
}

function bruteForceUnchosenPrereqs(
  cards: readonly SessionCard[],
  chosenIds: readonly string[],
): readonly { readonly cardCode: string; readonly prereqCode: string }[] {
  const picked = cards.filter((c) => chosenIds.includes(c.id));
  const isUnchosen = (code: string): boolean => {
    const holders = cards.filter((d) => d.code === code);
    return (
      holders.length > 0 &&
      !holders.some((d) => d.column === 'Done') &&
      !holders.some((d) => chosenIds.includes(d.id))
    );
  };
  return picked.flatMap((c) =>
    c.depends_on_codes
      .filter(isUnchosen)
      .map((prereqCode) => ({ cardCode: c.code, prereqCode })),
  );
}

function makeInvocation(
  id: string,
  nodeId: string,
  agentId: string,
  startedAt: number,
  overrides: Partial<InvocationRecord> = {},
): InvocationRecord {
  return {
    id,
    run_id: 'run_1',
    node_id: nodeId,
    agent_id: agentId,
    iteration: 1,
    is_demo: false,
    succeeded: true,
    incomplete_metrics: false,
    started_at_utc_ms: startedAt,
    duration_ms: 50,
    input_tokens: 10,
    output_tokens: 5,
    ...overrides,
  };
}

function makeMessage(
  id: string,
  convId: string,
  threadId: string,
  sender: string,
  recipient: string,
  kind: 'question' | 'answer',
  createdAt: number,
  invocationId?: string,
): AgentMessageRecord {
  return {
    id,
    conversation_id: convId,
    thread_id: threadId,
    sender,
    recipient,
    kind,
    content: `${kind} ${id}`,
    created_at_utc_ms: createdAt,
    ...(invocationId !== undefined ? { invocation_id: invocationId } : {}),
  };
}

function makePipelinePiece(
  id: string,
  parent: string | null,
  nodeId: string | null,
  status: SessionStatus,
  cardCode?: string,
): SessionPipelineNodeSummary {
  return {
    session: {
      session_id: id,
      parent_session_id: parent,
      parent_node_id: nodeId,
      depth: parent === null ? 0 : 1,
      title: id,
      status,
      waiting_count: 0,
      cards_count: 0,
      tokens: { input_tokens: 0, output_tokens: 0 },
      active_ms: 0,
    },
    ...(cardCode !== undefined ? { card_code: cardCode } : {}),
    active_node_ids: [],
    waiting_node_ids: [],
    summary: status,
    started_at_utc_ms: 1,
  };
}

function makeAssetRecord(id: string, sessionId: string): AssetCatalogRecord {
  const file: AssetHandle = {
    hash: `h_${id}`,
    kind: 'Image',
    mime: 'image/png',
    size_bytes: 1024,
    filename: `${id}.png`,
    producer_node: 'painter',
  };
  return {
    id,
    session_id: sessionId,
    run_id: 'run_1',
    node_id: 'painter',
    iteration: 1,
    folder_id: 'fld_1',
    relative_path: `${id}.png`,
    file,
    made_by: { by: 'not_reported' },
    version: 1,
    collected_at_utc_ms: 100,
  };
}

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  vi.restoreAllMocks();
});

describe('PERF-005: BoardView pre-indexed dependencies, hover marks & prereqs', () => {
  it('matches getUnmetCardDependencies, hoverMarks, and brute-force unchosenPrereqs identically on 100-card and 1,000-card boards', () => {
    // 1. Exact exhaustive parity on a 60-card multi-hop DAG (including a duplicate-code edge case).
    const smallCards = buildSeededCards(60, 20261229);
    smallCards.push(
      makeCard({
        id: 'crd_dup_done',
        session_id: 'ses_perf',
        code: 'C-5',
        column: 'Done',
        depends_on_codes: [],
      }),
    );
    const smallIndex = buildBoardCardIndex(smallCards);

    for (const card of smallCards) {
      expect(smallIndex.unmetDepsByCardId.get(card.id)).toEqual(
        getUnmetCardDependencies(card, smallCards),
      );
    }

    const oracleEdges = cardEdges(smallCards);
    expect(computeHoverMarksFromIndex(smallIndex, null)('C-1')).toBeUndefined();
    for (const hoveredCard of smallCards.slice(0, 20)) {
      const fastHover = computeHoverMarksFromIndex(smallIndex, hoveredCard.code);
      const oracleHover = hoverMarks(oracleEdges, hoveredCard.code);
      for (const target of smallCards) {
        expect(fastHover(target.code)).toBe(oracleHover(target.code));
      }
    }

    const chosenIds = smallCards.filter((_, idx) => idx % 3 === 0).map((c) => c.id);
    expect(
      computeUnchosenPrereqs(smallCards, smallIndex.cardsByCode, new Set(chosenIds)),
    ).toEqual(bruteForceUnchosenPrereqs(smallCards, chosenIds));

    // 2. 1,000-card stress board: exact parity on unmet deps, prereqs, and deep chain hover.
    const largeCards = buildSeededCards(1000, 987654321);
    const largeIndex = buildBoardCardIndex(largeCards);
    expect(largeIndex.cardByCode.size).toBe(1000);
    for (let i = 0; i < largeCards.length; i += 25) {
      const card = largeCards[i];
      if (card === undefined) continue;
      expect(largeIndex.unmetDepsByCardId.get(card.id)).toEqual(
        getUnmetCardDependencies(card, largeCards),
      );
    }

    // Check transitive chain hover on the 1,000-card board against oracle.
    const probeCode = 'C-500';
    const fastLargeHover = computeHoverMarksFromIndex(largeIndex, probeCode);
    const oracleLargeHover = hoverMarks(largeIndex.dependencyEdges, probeCode);
    for (let i = 450; i < 550; i += 1) {
      const code = `C-${String(i + 1)}`;
      expect(fastLargeHover(code)).toBe(oracleLargeHover(code));
    }

    const largeChosen = largeCards.filter((_, idx) => idx % 5 === 0).map((c) => c.id);
    expect(
      computeUnchosenPrereqs(largeCards, largeIndex.cardsByCode, new Set(largeChosen)),
    ).toEqual(bruteForceUnchosenPrereqs(largeCards, largeChosen));
  });

  it('renders BoardView with indexed unmet deps, select-gate prereq warnings, review gates, and hover highlighting', () => {
    const c1 = makeCard({ id: 'crd_1', session_id: 'ses_b', code: 'C-1', title: 'Base', column: 'Backlog' });
    const c2 = makeCard({ id: 'crd_2', session_id: 'ses_b', code: 'C-2', title: 'Depends on C-1', column: 'Backlog', depends_on_codes: ['C-1'] });
    const c3 = makeCard({ id: 'crd_3', session_id: 'ses_b', code: 'C-3', title: 'Independent', column: 'HumanReview' });
    const session = makeSession({ id: 'ses_b', status: 'NeedsYou', cards: [c1, c2, c3] });

    const selectGate: OpenGate = {
      gate_id: 'gat_sel',
      session_id: 'ses_b',
      kind: 'select_items',
      version: 1,
      prompt: 'Pick cards for this round',
      opened_at_utc_ms: 100,
    };
    const reviewGate: OpenGate = {
      gate_id: 'gat_rev',
      session_id: 'ses_b',
      card_id: 'crd_3',
      kind: 'approve_output',
      version: 1,
      prompt: 'Approve C-3?',
      opened_at_utc_ms: 101,
    };
    useSessionStore.setState({ sessions: [session], gates: [selectGate, reviewGate] });

    render(
      <BoardView
        session={session}
        agents={[]}
        flows={[]}
        selectedTurnId={null}
        visibleViewIds={['board']}
        onSelectTurn={vi.fn()}
        onAddTurn={vi.fn()}
        onOpenView={vi.fn()}
      />,
    );

    // Unmet dependency badge shown on C-2 only.
    expect(screen.getByTestId('board-card-blocked-deps-C-2').textContent).toContain('C-1');
    expect(screen.queryByTestId('board-card-blocked-deps-C-1')).toBeNull();

    // Selecting C-2 without C-1 shows prereq warning; selecting C-1 clears it.
    fireEvent.click(screen.getByTestId('board-choose-C-2'));
    expect(screen.getByTestId('board-select-gate-warning').textContent).toContain('C-2');
    expect(screen.getByTestId('board-select-gate-warning').textContent).toContain('C-1');
    fireEvent.click(screen.getByTestId('board-choose-C-1'));
    expect(screen.queryByTestId('board-select-gate-warning')).toBeNull();

    // Hovering a card marks nothing; pointing at C-2's "waits on" chip highlights C-1 & C-2 as related and dims C-3.
    fireEvent.mouseEnter(screen.getByTestId('board-card-C-2'));
    expect(screen.getByTestId('board-card-C-3').getAttribute('data-hover')).toBeNull();
    fireEvent.pointerEnter(screen.getByTestId('board-card-blocked-deps-C-2'));
    expect(screen.getByTestId('board-card-C-2').getAttribute('data-hover')).toBe('related');
    expect(screen.getByTestId('board-card-C-1').getAttribute('data-hover')).toBe('related');
    expect(screen.getByTestId('board-card-C-3').getAttribute('data-hover')).toBe('dimmed');

    fireEvent.pointerLeave(screen.getByTestId('board-card-blocked-deps-C-2'));
    expect(screen.getByTestId('board-card-C-3').getAttribute('data-hover')).toBeNull();
  });
});

describe('PERF-008: SessionGraphView pre-indexed topology, consults & nested pipeline counts', () => {
  it('preserves exact invocation precedence, subAgentCount, consult counts, queue/active/off-round, and talk edges', () => {
    const t1 = makeTurn({
      id: 'trn_1',
      session_id: 'ses_graph',
      step_id: 'step_1',
      order_index: 0,
      round: 1,
      status: 'Running',
      agents: [
        makeExec({ agent_id: 'ag_dev', agent_name: 'Dev', status: 'Running', consult_targets: ['Reviewer'] }),
        makeExec({ agent_id: 'ag_idle', agent_name: 'IdleDev', status: 'Pending' }),
      ],
    });
    const t2 = makeTurn({
      id: 'trn_2',
      session_id: 'ses_graph',
      step_id: 'step_2',
      order_index: 1,
      round: 1,
      status: 'Running',
      agents: [
        makeExec({ agent_id: 'ag_rev', agent_name: 'Reviewer', status: 'Running' }),
      ],
    });

    const c1 = makeCard({ id: 'crd_1', session_id: 'ses_graph', code: 'C-1' });
    const c2 = makeCard({ id: 'crd_2', session_id: 'ses_graph', code: 'C-2' });

    const session = makeSession({
      id: 'ses_graph',
      status: 'Running',
      current_round: 1,
      turns: [t1, t2],
      cards: [c1, c2],
      active_nodes: [{ node_id: 'node_dev', card_ids: ['crd_2', 'crd_1'], active_count: 2 }],
      round_team: { round: 1, members: [], off_round_node_ids: ['node_idle'] },
      launch_snapshot: {
        flow: {
          schema_version: 1,
          flow_id: 'flw_1',
          name: 'Flow',
          description: '',
          is_template: false,
          engine_class: 'turn_round_v1',
          start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
          end_node: { node_id: 'end', label: 'End', position: { x: 400, y: 0 } },
          turns: [],
          inputs: [],
          agents: [
            { node_id: 'node_dev', agent_id: 'ag_dev', label: 'Dev', turn_id: 'step_1', position: { x: 0, y: 0 } },
            { node_id: 'node_idle', agent_id: 'ag_idle', label: 'IdleDev', turn_id: 'step_1', position: { x: 100, y: 0 } },
            { node_id: 'node_rev', agent_id: 'ag_rev', label: 'Reviewer', turn_id: 'step_2', position: { x: 200, y: 0 } },
          ],
          loops: [],
          connections: [],
        },
        skipped_step_ids: [],
        launched_at_utc_ms: 1,
      },
    });

    const conversations: readonly ConversationRecord[] = [
      {
        id: 'conv_1',
        run_id: 'run_1',
        session_id: 'ses_graph',
        talk_line_id: 'tl_1',
        from_node: 'node_dev',
        to_node: 'node_rev',
        from_agent_id: 'ag_dev',
        to_agent_id: 'ag_rev',
        step_id: 'step_1',
        max_messages: 10,
        used: 2,
        created_at_utc_ms: 100,
      },
    ];
    // Deliberately unsorted timestamps to verify sorting + latest-wins order tie-breaking.
    const consultMessages: readonly AgentMessageRecord[] = [
      makeMessage('m_late', 'conv_1', 'th_1', 'node_dev', 'node_rev', 'question', 300, 'inv_from_msg_late'),
      makeMessage('m_early', 'conv_1', 'th_0', 'ag_dev', 'node_rev', 'question', 100, 'inv_from_msg_early'),
      makeMessage('m_ans', 'conv_1', 'th_0', 'node_rev', 'node_dev', 'answer', 150, 'inv_rev_msg'),
    ];
    // Deliberately unsorted invocations: mix of turn_id=null and turn_id='trn_1'/'trn_2'.
    const invocations: readonly InvocationRecord[] = [
      makeInvocation('inv_dev_newest', 'node_dev', 'ag_dev', 500, { turn_id: 'trn_1', sub_agent_count: 3 }),
      makeInvocation('inv_dev_older', 'node_dev', 'ag_dev', 200, { turn_id: null, sub_agent_count: 1 }),
      makeInvocation('inv_rev_stored', 'node_rev', 'ag_rev', 400, { turn_id: 'trn_2', sub_agent_count: 2 }),
      makeInvocation('inv_rev_consult', 'node_rev', 'ag_rev', 600, { turn_id: 'trn_2', sub_agent_count: 4 }),
    ];

    const running: readonly RunningInvocation[] = [
      { invocationId: 'inv_rev_consult', turnId: 'trn_2', cardId: null, agentId: 'ag_rev', nodeId: 'node_rev', kind: 'consult' },
    ];
    // th_1 is unanswered and node_rev is running a consult -> detected by consultsAskedNow.
    const activeConsults = consultsAskedNow(consultMessages, running);
    expect(activeConsults).toHaveLength(1);
    expect(activeConsults[0]?.consultInvocationId).toBe('inv_rev_consult');

    const gates: readonly OpenGate[] = [
      { gate_id: 'gat_t2', session_id: 'ses_graph', turn_id: 'trn_2', kind: 'approve_output', version: 1, prompt: 'Check', opened_at_utc_ms: 1 },
    ];

    const topo = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: null,
      heatMode: 'none',
      showTalkLines: true,
      selectedTurnConversations: conversations,
      consultMessages,
      activeConsults,
      invocations,
      liveInvocationIdsByRef: { node_dev: 'inv_dev_live', node_idle: 'inv_idle_live' },
      running,
      gates,
      queued: [{ runId: 'run_1', nodeId: 'node_dev', position: 3 }],
      onInspect: vi.fn(),
      onInspectAgent: vi.fn(),
    });

    const turn1Node = topo.nodes.find((n) => n.id === 'graph-turn-trn_1');
    const turn2Node = topo.nodes.find((n) => n.id === 'graph-turn-trn_2');
    expect(turn1Node?.type).toBe('graph-turn');
    expect(turn2Node?.type).toBe('graph-turn');
    const d1 = turn1Node?.type === 'graph-turn' ? turn1Node.data : undefined;
    const d2 = turn2Node?.type === 'graph-turn' ? turn2Node.data : undefined;

    // Tier 4 activeConsults.fromInvocationId wins on Dev (from m_late -> 'inv_from_msg_late'),
    // while IdleDev falls back to liveInvocationIdsByRef ('inv_idle_live'),
    // and Reviewer gets activeConsults.consultInvocationId ('inv_rev_consult', subAgentCount: 4).
    expect(d1?.agentConsults?.['ag_dev']?.invocationId).toBe('inv_from_msg_late');
    expect(d1?.agentConsults?.['ag_dev']?.asked).toBe(2);
    expect(d1?.agentConsults?.['ag_dev']?.active).toBe(true);
    expect(d1?.agentConsults?.['ag_dev']?.activeTargets).toEqual(['Reviewer']);
    expect(d1?.agentConsults?.['ag_idle']?.invocationId).toBe('inv_idle_live');

    expect(d2?.agentConsults?.['ag_rev']?.invocationId).toBe('inv_rev_consult');
    expect(d2?.agentConsults?.['ag_rev']?.subAgentCount).toBe(4);
    expect(d2?.agentConsults?.['ag_rev']?.answered).toBe(1);
    expect(d2?.needsYou).toBe(true);
    expect(d1?.needsYou).toBe(false);

    // Queue, active cards (preserving session.cards order), and off-round agents match exactly.
    expect(computeQueueAhead(session, t1, [{ runId: 'run_1', nodeId: 'node_dev', position: 3 }])).toEqual({ ag_dev: 2 });
    expect(computeActiveCards(session, t1)?.['ag_dev']?.cards.map((c) => c.id)).toEqual(['crd_1', 'crd_2']);
    expect(computeOffRoundAgentKeys(session, t1)).toEqual(new Set(['ag_idle']));
    expect(topo.edges.some((e) => e.id === 'talk-trn_1-trn_2' && e.animated === true)).toBe(true);
  });

  it('handles multi-turn stress topology (20 turns × 5 agents, 500 invocations, 500 messages) cleanly', () => {
    const turns = Array.from({ length: 20 }, (_turnSlot, tIdx) =>
      makeTurn({
        id: `trn_${String(tIdx)}`,
        session_id: 'ses_stress',
        step_id: `step_${String(tIdx)}`,
        order_index: tIdx,
        round: 1,
        status: 'Running',
        agents: Array.from({ length: 5 }, (_agentSlot, aIdx) =>
          makeExec({
            agent_id: `ag_${String(tIdx)}_${String(aIdx)}`,
            agent_name: `Agent_${String(tIdx)}_${String(aIdx)}`,
            status: 'Running',
            consult_targets: tIdx < 19 ? [`Agent_${String(tIdx + 1)}_${String(aIdx)}`] : [],
          }),
        ),
      }),
    );
    const session = makeSession({ id: 'ses_stress', status: 'Running', turns });

    const invocations: InvocationRecord[] = [];
    for (let i = 0; i < 500; i += 1) {
      const tIdx = i % 20;
      const aIdx = Math.floor(i / 20) % 5;
      invocations.push(
        makeInvocation(
          `inv_${String(i)}`,
          `ag_${String(tIdx)}_${String(aIdx)}`,
          `ag_${String(tIdx)}_${String(aIdx)}`,
          1000 + i,
          { turn_id: `trn_${String(tIdx)}`, sub_agent_count: i % 7 },
        ),
      );
    }

    const consultMessages: AgentMessageRecord[] = [];
    for (let i = 0; i < 500; i += 1) {
      const tIdx = i % 19;
      const aIdx = i % 5;
      consultMessages.push(
        makeMessage(
          `msg_${String(i)}`,
          `conv_${String(tIdx)}`,
          `th_${String(i)}`,
          `ag_${String(tIdx)}_${String(aIdx)}`,
          `ag_${String(tIdx + 1)}_${String(aIdx)}`,
          i % 2 === 0 ? 'question' : 'answer',
          2000 + i,
        ),
      );
    }

    const topo = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: null,
      heatMode: 'tokens',
      showTalkLines: true,
      consultMessages,
      invocations,
      onInspect: vi.fn(),
      onInspectAgent: vi.fn(),
    });

    // 20 turn nodes + start + end = 22 nodes; last invocation for ag_19_4 is inv_499 (sub_agent_count: 499 % 7 = 2).
    expect(topo.nodes).toHaveLength(22);
    const lastTurn = topo.nodes.find((n) => n.id === 'graph-turn-trn_19');
    expect(lastTurn?.type).toBe('graph-turn');
    if (lastTurn?.type === 'graph-turn') {
      expect(lastTurn.data.agentConsults?.['ag_19_4']?.invocationId).toBe('inv_499');
      expect(lastTurn.data.agentConsults?.['ag_19_4']?.subAgentCount).toBe(499 % 7);
    }
  });

  it('countFrameAssets aggregates nested pipeline asset counts and honors cardFocus via indexed lookup', () => {
    const childFlow: FlowGraph = {
      id: 'flw_child',
      name: 'Child Flow',
      description: '',
      nodes: [
        { id: 'c_start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [] },
        { id: 'c_end', label: 'End', position: { x: 200, y: 0 }, kind: { End: {} }, inputs: [], outputs: [] },
      ],
      edges: [],
    };
    const topFlow: FlowGraph = {
      id: 'flw_top',
      name: 'Top Flow',
      description: '',
      nodes: [
        { id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [] },
        {
          id: 'sub_art',
          label: 'Art Factory',
          position: { x: 200, y: 0 },
          kind: { SubFlow: { flow_id: 'flw_child', pinned_version: 1, output_kind: 'Asset', yolo: 'AsSession' } },
          inputs: [],
          outputs: [],
        },
        { id: 'end', label: 'End', position: { x: 500, y: 0 }, kind: { End: {} }, inputs: [], outputs: [] },
      ],
      edges: [],
    };
    const composed = composeExpandedPipeline(topFlow, {
      loadFlow: (id) => (id === 'flw_child' ? childFlow : undefined),
    });
    const frameNode = composed.nodes.find((n) => n.kind !== 'node' && n.instance.logicalNodeId === 'sub_art');
    expect(frameNode).toBeDefined();

    const pipeline: SessionPipelineResponse = {
      top_session_id: 'ses_top',
      tree_flows: [],
      nodes: [
        makePipelinePiece('ses_top', null, null, 'Running'),
        makePipelinePiece('ses_child_c1', 'ses_top', 'sub_art', 'Completed', 'C-1'),
        makePipelinePiece('ses_child_c2', 'ses_top', 'sub_art', 'Running', 'C-2'),
        makePipelinePiece('ses_grandchild_c1', 'ses_child_c1', 'sub_leaf', 'Completed'),
      ],
    };
    const records: readonly AssetCatalogRecord[] = [
      makeAssetRecord('a1', 'ses_child_c1'),
      makeAssetRecord('a2', 'ses_grandchild_c1'),
      makeAssetRecord('a3', 'ses_grandchild_c1'),
      makeAssetRecord('a4', 'ses_child_c2'),
    ];

    // Without cardFocus -> picks last candidate (ses_child_c2: 1 asset).
    const defaultCounts = countFrameAssets(composed, 'ses_top', pipeline, {}, records);
    expect(frameNode !== undefined ? defaultCounts.get(frameNode.id) : undefined).toBe(1);

    // With cardFocus='C-1' -> picks ses_child_c1 (1 direct + 2 from grandchild = 3 assets).
    const focusedCounts = countFrameAssets(composed, 'ses_top', pipeline, { ses_top: 'C-1' }, records);
    expect(frameNode !== undefined ? focusedCounts.get(frameNode.id) : undefined).toBe(3);
  });
});
