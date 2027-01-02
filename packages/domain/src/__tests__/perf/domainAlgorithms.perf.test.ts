import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  stepLastNodes,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  NodeId,
  NodeKind,
  SessionCard,
  StepId,
  ValidateFlowResponse,
} from '@prometheon/contracts';
import { ESTIMATED_NODE_CARD_HEIGHT } from '../../loopGroups';
import {
  getNodeCardDimensions,
  hasNodeCardOverlap,
  turnRoundFlowEngine,
} from '../../flowEngineClass';
import { isFlowNodeDisabled, useFlowGraphStore } from '../../flowGraphStore';
import {
  buildUnmetCardDependenciesIndex,
  getUnmetCardDependencies,
} from '../../kanbanRules';
import {
  validateFlowAll,
  validateFlowDiagnostics,
  validateFlowFindings,
  validateFlowGraph,
} from '../../validation';
import type { SemanticValidationContext } from '../../validation';
import { makeCard } from '../../testing/sessionFixtures';

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function makeAgentProfile(id: string, idx: number): AgentProfile {
  return {
    id,
    project_id: null,
    name: `Agent ${String(idx)}`,
    role: 'Engineer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: idx % 5 === 0 ? 'text-only-model' : 'claude-sonnet-4-6',
      effort: null,
      system_prompt: '',
      main_prompt: '',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract:
      idx % 4 === 0
        ? {
            kind: 'data',
            fields: [
              { name: 'summary', field_type: 'text', required: true },
              { name: 'score', field_type: 'number', required: false },
            ],
          }
        : idx % 7 === 0
          ? { kind: 'asset', accepted_mimes: ['image/png'] }
          : { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 120, max_turns: null, max_consults: null },
    created_at_utc_ms: 0,
    updated_at_utc_ms: 0,
  };
}

function makeAgentNode(
  id: NodeId,
  turnId: StepId | null,
  x: number,
  y: number,
  agentId: string = 'agt_0',
  disabled: boolean = false,
): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: agentId,
      overrides: null,
      output_globs: [],
      required_output: null,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x, y },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: turnId,
      round_id: null,
      parent_loop_id: null,
      gate_role: null,
      consult_agent_names: null,
      input_media_kind: null,
      loop_member_ids: null,
      ...(disabled ? { enabled: false } : {}),
    },
  };
}

function makeRouterNode(id: NodeId, turnId: StepId, x: number, y: number): FlowNode {
  const kind: NodeKind = {
    Router: {
      routes: [
        { id: `${id}-default`, label: 'default', when: '', is_default: true, target_port: CANONICAL_PORTS.ROUTER_OUT },
      ],
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x, y },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: turnId, round_id: null, parent_loop_id: null },
  };
}

function buildStressFlow(
  nodeCount: number,
  seed: number = 42,
): { readonly graph: FlowGraph; readonly context: SemanticValidationContext } {
  const stepCount = Math.max(5, Math.min(200, Math.floor(nodeCount / 10)));
  const emptySteps = Math.max(2, Math.floor(stepCount * 0.15));
  const populatedSteps = stepCount - emptySteps;

  const startPorts = createDefaultPortsForKind({ Start: {} });
  const endPorts = createDefaultPortsForKind({ End: {} });
  const agentPorts = createDefaultPortsForKind({
    Agent: { agent_id: 'agt_0', overrides: null, output_globs: [], required_output: null },
  });

  const agentCount = Math.min(40, Math.max(10, Math.floor(nodeCount / 5)));
  const agents: AgentProfile[] = [];
  for (let i = 0; i < agentCount; i += 1) {
    agents.push(makeAgentProfile(`agt_${String(i)}`, i));
  }

  const turns: FlowTurnDef[] = [];
  for (let s = 0; s < stepCount; s += 1) {
    turns.push({
      id: `step_${String(s + 1)}`,
      order_index: s + 1,
      title: `Step ${String(s + 1)}`,
      description: `Description ${String(s + 1)}`,
      output_name: `out_${String(s + 1)}`,
      output_kind: s % 4 === 0 ? 'Data' : 'Text',
      conversation_turns: null,
      inputs: [],
    });
  }

  const nodes: FlowNode[] = [
    {
      id: 'node-start',
      label: 'Start',
      position: { x: 20, y: 200 },
      kind: { Start: {} },
      inputs: startPorts.inputs,
      outputs: startPorts.outputs,
    },
  ];
  const edges: FlowEdge[] = [];
  const nodesPerStep: FlowNode[][] = Array.from({ length: populatedSteps }, () => []);

  const rand = mulberry32(seed + nodeCount * 31);
  for (let i = 0; i < nodeCount; i += 1) {
    const stepIdx = i % populatedSteps;
    const stepBucket = nodesPerStep[stepIdx];
    if (stepBucket === undefined) continue;
    const slotInStep = stepBucket.length;
    const col = stepIdx % 10;
    const row = Math.floor(stepIdx / 10);
    const node: FlowNode = {
      id: `agent_${String(i)}`,
      label: `Node ${String(i)}`,
      position: {
        x: 320 + col * 620 + (slotInStep % 2) * 280,
        y: 120 + row * 1800 + Math.floor(slotInStep / 2) * 240,
      },
      kind: {
        Agent: {
          agent_id: `agt_${String(i % agentCount)}`,
          overrides: null,
          output_globs: [],
          required_output: null,
        },
      },
      inputs: agentPorts.inputs,
      outputs: agentPorts.outputs,
      ui_meta: {
        turn_id: `step_${String(stepIdx + 1)}`,
        round_id: null,
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: i % 11 === 0 ? [`Agent ${String((i + 1) % agentCount)}`] : null,
        input_media_kind: null,
        loop_member_ids: null,
      },
    };
    nodes.push(node);
    stepBucket.push(node);
  }

  nodes.push({
    id: 'node-end',
    label: 'End',
    position: { x: 8000, y: 200 },
    kind: { End: {} },
    inputs: endPorts.inputs,
    outputs: endPorts.outputs,
  });

  const firstNode = nodesPerStep[0]?.[0];
  if (firstNode !== undefined) {
    edges.push({
      id: 'edge_start',
      source_node: 'node-start',
      source_port: CANONICAL_PORTS.START_OUT,
      target_node: firstNode.id,
      target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
      interaction: 'OutputHandoff',
    });
  }

  let edgeSeq = 0;
  for (let s = 0; s < populatedSteps; s += 1) {
    const stepNodes = nodesPerStep[s] ?? [];
    for (let k = 0; k + 1 < stepNodes.length; k += 1) {
      const from = stepNodes[k];
      const to = stepNodes[k + 1];
      if (from === undefined || to === undefined) continue;
      edgeSeq += 1;
      edges.push({
        id: `e_${String(edgeSeq)}`,
        source_node: from.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: to.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
    }
    const prevNodes = s > 0 ? nodesPerStep[s - 1] : undefined;
    const prevTail = prevNodes !== undefined ? prevNodes[prevNodes.length - 1] : undefined;
    const currHead = stepNodes[0];
    const currTurn = turns[s];
    if (prevTail !== undefined && currHead !== undefined && currTurn !== undefined) {
      edgeSeq += 1;
      edges.push({
        id: `e_${String(edgeSeq)}`,
        source_node: prevTail.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: currHead.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
      turns[s] = {
        ...currTurn,
        inputs: [{ source: prevTail.id, mode: 'selected_fields', fields: ['summary'] }],
      };
      if (s % 2 === 0 && rand() >= 0) {
        edgeSeq += 1;
        edges.push({
          id: `e_talk_${String(edgeSeq)}`,
          source_node: currHead.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target_node: prevTail.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'Forward',
          interaction: 'Conversation',
        });
      }
    }
  }

  const graph: FlowGraph = {
    id: `flw_perf_${String(nodeCount)}`,
    name: `Perf ${String(nodeCount)}`,
    description: 'Perf test graph',
    nodes,
    edges,
    ui_meta: {
      turns,
      is_template: false,
      template_badge: null,
      rounds: null,
      active_round_id: null,
      engine_class: 'TurnRoundFlowEngine',
      config_file_path: null,
    },
  };

  const context: SemanticValidationContext = {
    agents,
    installedHarnesses: new Set(['ClaudeCode', 'Codex', 'Antigravity', 'OpenCode', 'Pi']),
    harnesses: [
      {
        harness_id: 'ClaudeCode',
        harness_class: 'claude_code',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: {
          structured_stream: true,
          resume: true,
          system_prompt: true,
        },
        models: [
          { id: 'claude-sonnet-4-6', label: 'Sonnet 4.6', efforts: [], supports_vision: true },
          { id: 'text-only-model', label: 'Text Only', efforts: [], supports_vision: false },
        ],
        commands: [],
        checked_versions: null,
      },
    ],
  };

  return { graph, context };
}

/** Brute-force O(N^2) reference oracle matching the exact rectangle overlap contract of `hasNodeCardOverlap`. */
function bruteForceNodeCardOverlap(graph: FlowGraph): boolean {
  const TOLERANCE = 16;
  const rects: Array<{ readonly x1: number; readonly y1: number; readonly x2: number; readonly y2: number }> = [];
  for (const node of graph.nodes) {
    const dims = getNodeCardDimensions(node);
    rects.push({
      x1: node.position.x,
      y1: node.position.y,
      x2: node.position.x + dims.width,
      y2: node.position.y + dims.height,
    });
  }
  for (let i = 0; i < rects.length; i += 1) {
    const a = rects[i];
    if (a === undefined) continue;
    for (let j = i + 1; j < rects.length; j += 1) {
      const b = rects[j];
      if (b === undefined) continue;
      const overlapX = Math.min(a.x2, b.x2) - Math.max(a.x1, b.x1);
      const overlapY = Math.min(a.y2, b.y2) - Math.max(a.y1, b.y1);
      if (overlapX > TOLERANCE && overlapY > TOLERANCE) {
        return true;
      }
    }
  }
  return false;
}

function makeOverlapGraph(nodes: readonly FlowNode[]): FlowGraph {
  return {
    id: 'flw_overlap',
    name: 'Overlap',
    description: '',
    nodes: [...nodes],
    edges: [],
  };
}

describe('P10-DOMAIN-ALGORITHMS: PERF-001 flowGraphStore drag bypass & single-pass validation', () => {
  beforeEach(() => {
    const { graph, context } = buildStressFlow(60);
    useFlowGraphStore.getState().setValidationContext(context);
    useFlowGraphStore.getState().loadFlow(graph, 1);
  });

  it('keeps validation references strictly identical (zero re-validation) across 60Hz position drags and preserves pending syncDraftValidation', async () => {
    const before = useFlowGraphStore.getState();
    const initialErrorsRef = before.validationErrors;
    const initialDiagnosticsRef = before.validationDiagnostics;
    const initialWarningsRef = before.validationWarnings;
    const initialFindingsRef = before.validationFindings;
    const initialErrorCount = before.validationErrorCount;

    let resolveDraft: ((value: ValidateFlowResponse) => void) | undefined;
    const validateFlowDraft = vi.fn(
      (): Promise<ValidateFlowResponse> =>
        new Promise<ValidateFlowResponse>((resolve) => {
          resolveDraft = resolve;
        }),
    );
    const draftPromise = useFlowGraphStore.getState().syncDraftValidation({
      validateFlowDraft,
    });

    for (let frame = 1; frame <= 60; frame += 1) {
      useFlowGraphStore.getState().updateNodePosition('agent_0', { x: 320 + frame * 2, y: 120 + frame });
      useFlowGraphStore.getState().updateNodePositions([
        { nodeId: 'agent_1', position: { x: 940 + frame, y: 120 + frame * 2 } },
      ]);
    }
    useFlowGraphStore.getState().moveTurnNodes('step_1', 40, 20);

    const duringDrag = useFlowGraphStore.getState();
    expect(duringDrag.isDirty).toBe(true);
    expect(duringDrag.validationErrors).toBe(initialErrorsRef);
    expect(duringDrag.validationDiagnostics).toBe(initialDiagnosticsRef);
    expect(duringDrag.validationWarnings).toBe(initialWarningsRef);
    expect(duringDrag.validationFindings).toBe(initialFindingsRef);
    expect(duringDrag.validationErrorCount).toBe(initialErrorCount);

    // Position-only drags must NOT bump draftValidationSeq and cancel in-flight draft validation.
    resolveDraft?.({ valid: true, errors: [], warnings: [] });
    const synced = await draftPromise;
    expect(synced).toEqual({ valid: true, errors: [], warnings: [] });
    expect(useFlowGraphStore.getState().isValidatingDraft).toBe(false);
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(0);
  });

  it('maintains exact validation parity across bulk removeNodes, edge mode changes, session defaults, and undo/redo', () => {
    const assertParity = (label: string): void => {
      const s = useFlowGraphStore.getState();
      const graph = s.toFlowGraph();
      const expectedAll = validateFlowAll(graph, s.validationContext ?? undefined);
      const expectedDiag = validateFlowDiagnostics(graph, s.validationContext ?? undefined);
      expect(s.validationErrors, `${label}: validationErrors`).toEqual(expectedAll.baseErrors);
      expect(s.validationDiagnostics, `${label}: validationDiagnostics`).toEqual([
        ...expectedDiag.errors,
        ...expectedDiag.warnings,
      ]);
      expect(s.validationWarnings, `${label}: validationWarnings`).toEqual(expectedDiag.warnings);
      expect(s.validationErrorCount, `${label}: validationErrorCount`).toBe(expectedDiag.errors.length);
    };

    assertParity('loaded');

    // No-op session defaults must not mark dirty (structural equality without JSON.stringify).
    useFlowGraphStore.getState().setSessionDefaults({ default_responder_agent_id: null });
    expect(useFlowGraphStore.getState().isDirty).toBe(false);
    useFlowGraphStore.getState().setSessionDefaults({
      default_pins: [{ name: 'score', source: { kind: 'kpi', kpi_name: 'score' } }],
    });
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    const undoLenAfterSet = useFlowGraphStore.getState().undoStack.length;
    useFlowGraphStore.getState().setSessionDefaults({
      default_pins: [{ name: ' score ', source: { kind: 'kpi', kpi_name: ' score ' } }],
    });
    expect(useFlowGraphStore.getState().undoStack.length).toBe(undoLenAfterSet);
    assertParity('setSessionDefaults');

    // Edge mode change rollback guard (validationErrorKey without JSON.stringify).
    const firstEdge = useFlowGraphStore.getState().edges[1];
    expect(firstEdge).toBeDefined();
    if (firstEdge !== undefined) {
      const invalidLoopBack = useFlowGraphStore.getState().updateEdgeModeAndInteraction(firstEdge.id, 'LoopBack');
      expect(invalidLoopBack.ok).toBe(false);
      expect(invalidLoopBack.errors.length).toBeGreaterThan(0);
    }
    assertParity('rejected updateEdgeModeAndInteraction');

    // Bulk removeNodes O(N + K) path.
    const toRemove = Array.from({ length: 15 }, (_, i) => `agent_${String(i * 3)}`);
    const removedCount = useFlowGraphStore.getState().removeNodes(toRemove);
    expect(removedCount).toBe(15);
    assertParity('removeNodes');

    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    assertParity('undoGraphMutation');
    expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(true);
    assertParity('redoGraphMutation');
  });

  it('handles 60 drag frames on a 2,000-node flow well within interactive budget', () => {
    const { graph, context } = buildStressFlow(2000);
    useFlowGraphStore.getState().setValidationContext(context);
    useFlowGraphStore.getState().loadFlow(graph, 1);

    const beforeDiag = useFlowGraphStore.getState().validationDiagnostics;
    const t0 = performance.now();
    for (let frame = 0; frame < 60; frame += 1) {
      useFlowGraphStore.getState().updateNodePosition('agent_0', { x: 400 + frame, y: 200 + frame });
    }
    const elapsedMs = performance.now() - t0;

    expect(useFlowGraphStore.getState().validationDiagnostics).toBe(beforeDiag);
    expect(elapsedMs).toBeLessThan(150);
  });
});

describe('P10-DOMAIN-ALGORITHMS: PERF-004 validation index & 2-witness stepLastNodes parity', () => {
  it('matches reference stepLastNodes on 25 seeded random step subgraphs containing routers, cycles, and disabled nodes', () => {
    for (let seed = 1; seed <= 25; seed += 1) {
      const rand = mulberry32(seed * 997);
      const count = 4 + Math.floor(rand() * 10);
      const nodes: FlowNode[] = [];
      for (let i = 0; i < count; i += 1) {
        const isRouter = rand() < 0.45;
        const isDisabled = rand() < 0.2;
        if (isRouter) {
          const r = makeRouterNode(`n_${String(i)}`, 'step_1', i * 260, 120);
          nodes.push(isDisabled ? { ...r, ui_meta: { ...r.ui_meta, enabled: false } } : r);
        } else {
          nodes.push(makeAgentNode(`n_${String(i)}`, 'step_1', i * 260, 120, 'agt_0', isDisabled));
        }
      }
      const edges: FlowEdge[] = [];
      for (let i = 0; i < count; i += 1) {
        for (let j = 0; j < count; j += 1) {
          if (rand() < 0.22) {
            edges.push({
              id: `e_${String(i)}_${String(j)}`,
              source_node: `n_${String(i)}`,
              source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
              target_node: `n_${String(j)}`,
              target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
              kind: 'Forward',
              interaction: rand() < 0.15 ? 'NextRound' : rand() < 0.3 ? 'Conversation' : 'OutputHandoff',
            });
          }
        }
      }

      const startPorts = createDefaultPortsForKind({ Start: {} });
      const graph: FlowGraph = {
        id: `flw_rand_${String(seed)}`,
        name: 'Rand',
        description: '',
        nodes: [
          {
            id: 'start',
            label: 'Start',
            position: { x: 0, y: 0 },
            kind: { Start: {} },
            inputs: startPorts.inputs,
            outputs: startPorts.outputs,
          },
          ...nodes,
        ],
        edges,
        ui_meta: {
          turns: [
            {
              id: 'step_1',
              order_index: 1,
              title: 'Step 1',
              description: '',
              output_name: 'out_1',
              output_kind: 'Text',
              conversation_turns: null,
            },
          ],
          is_template: false,
          template_badge: null,
          rounds: null,
          active_round_id: null,
          engine_class: null,
          config_file_path: null,
        },
      };

      const expectedLast = stepLastNodes(graph, 'step_1', isFlowNodeDisabled);
      const result = validateFlowAll(graph);
      const hasMissingActive = result.findings.errors.some(
        (f) => f.diagnostic.code === 'turn_missing_active_node',
      );
      expect(hasMissingActive, `seed=${String(seed)}`).toBe(expectedLast.length === 0);
      expect(result.baseErrors, `seed=${String(seed)}`).toEqual(validateFlowGraph(graph));
      expect(result.findings, `seed=${String(seed)}`).toEqual(validateFlowFindings(graph));
    }
  });

  it('validates a 2,000-node / 200-step flow in linear time well under 250ms with exact validateFlowAll parity', () => {
    const { graph, context } = buildStressFlow(2000);
    const t0 = performance.now();
    const all = validateFlowAll(graph, context);
    const elapsedMs = performance.now() - t0;

    expect(all.baseErrors).toEqual(validateFlowGraph(graph));
    expect(all.findings).toEqual(validateFlowFindings(graph, context));
    expect(elapsedMs).toBeLessThan(250);
  });
});

describe('P10-DOMAIN-ALGORITHMS: PERF-014 sweep-line overlap & turn container layout', () => {
  it('matches O(N^2) brute-force overlap oracle across 40 seeded random layouts and boundary tolerances', () => {
    // Exact boundary cases around CARD_OVERLAP_TOLERANCE_PX = 16 (agent card width 212, height ESTIMATED_NODE_CARD_HEIGHT).
    const boundaryJustTouching = makeOverlapGraph([
      makeAgentNode('a', 'step_1', 100, 100),
      makeAgentNode('b', 'step_1', 100 + 212 - 16, 100),
    ]);
    expect(hasNodeCardOverlap(boundaryJustTouching)).toBe(false);
    expect(hasNodeCardOverlap(boundaryJustTouching)).toBe(bruteForceNodeCardOverlap(boundaryJustTouching));

    const boundaryOverlappingBy1px = makeOverlapGraph([
      makeAgentNode('a', 'step_1', 100, 100),
      makeAgentNode('b', 'step_1', 100 + 212 - 17, 100),
    ]);
    expect(hasNodeCardOverlap(boundaryOverlappingBy1px)).toBe(true);
    expect(hasNodeCardOverlap(boundaryOverlappingBy1px)).toBe(bruteForceNodeCardOverlap(boundaryOverlappingBy1px));

    // Exact Y-axis boundary (an agent card's height, tolerance 16).
    const boundaryYJustTouching = makeOverlapGraph([
      makeAgentNode('a', 'step_1', 100, 100),
      makeAgentNode('b', 'step_1', 100, 100 + ESTIMATED_NODE_CARD_HEIGHT - 16),
    ]);
    expect(hasNodeCardOverlap(boundaryYJustTouching)).toBe(false);
    expect(hasNodeCardOverlap(boundaryYJustTouching)).toBe(bruteForceNodeCardOverlap(boundaryYJustTouching));

    // 40 seeded random spatial distributions (both sparse and dense).
    for (let seed = 1; seed <= 40; seed += 1) {
      const rand = mulberry32(seed * 131 + 7);
      const count = 10 + Math.floor(rand() * 50);
      const spread = seed % 2 === 0 ? 4000 : 800;
      const nodes: FlowNode[] = [];
      for (let i = 0; i < count; i += 1) {
        nodes.push(
          makeAgentNode(
            `n_${String(i)}`,
            'step_1',
            Math.floor(rand() * spread),
            Math.floor(rand() * spread),
            'agt_0',
            rand() < 0.1,
          ),
        );
      }
      const g = makeOverlapGraph(nodes);
      expect(hasNodeCardOverlap(g), `seed=${String(seed)}`).toBe(bruteForceNodeCardOverlap(g));
    }
  });

  it('computes turn group containers and overlap checks on 2,000 nodes rapidly', () => {
    const { graph } = buildStressFlow(2000);

    const tOverlap = performance.now();
    const overlap = hasNodeCardOverlap(graph);
    const overlapMs = performance.now() - tOverlap;
    expect(overlap).toBe(false);
    expect(overlapMs).toBeLessThan(100);

    const tContainers = performance.now();
    const containers = turnRoundFlowEngine.computeTurnGroupContainers(graph);
    const containersMs = performance.now() - tContainers;
    expect(containers.length).toBe(graph.ui_meta?.turns.length ?? 0);
    expect(containersMs).toBeLessThan(150);
  });
});

describe('P10-DOMAIN-ALGORITHMS: PERF-005 buildUnmetCardDependenciesIndex', () => {
  it('matches getUnmetCardDependencies across 40 seeded random card graphs including duplicates, Done cards, and missing refs', () => {
    const cols: readonly SessionCard['column'][] = ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Blocked', 'Done'];
    for (let seed = 1; seed <= 40; seed += 1) {
      const rand = mulberry32(seed * 521 + 19);
      const count = 5 + Math.floor(rand() * 60);
      const cards: SessionCard[] = [];
      for (let i = 0; i < count; i += 1) {
        // Occasionally duplicate an earlier card_code to test last-wins parity.
        const codeIndex = i > 3 && rand() < 0.1 ? Math.floor(rand() * i) : i;
        const code = `C-${String(codeIndex + 1)}`;
        const depCount = Math.floor(rand() * 5);
        const deps: string[] = [];
        for (let d = 0; d < depCount; d += 1) {
          if (rand() < 0.15) {
            deps.push(`MISSING-${String(d)}`);
          } else {
            deps.push(`C-${String(Math.floor(rand() * count) + 1)}`);
          }
        }
        const col = cols[Math.floor(rand() * cols.length)] ?? 'Backlog';
        cards.push(
          makeCard({
            id: `card_${String(i)}`,
            code,
            column: col,
            depends_on_codes: deps,
          }),
        );
      }

      const index = buildUnmetCardDependenciesIndex(cards);
      expect(index.size).toBe(cards.length);
      for (const card of cards) {
        expect(index.get(card.id), `seed=${String(seed)} card=${card.id}`).toEqual(
          getUnmetCardDependencies(card, cards),
        );
      }
    }
  });

  it('indexes 5,000 cards in linear time well under 150ms', () => {
    const cols: readonly SessionCard['column'][] = ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Blocked', 'Done'];
    const rand = mulberry32(99 + 5000 * 17);
    const cards: SessionCard[] = [];
    for (let i = 0; i < 5000; i += 1) {
      const depCount = i === 0 ? 0 : Math.min(4, Math.floor(rand() * 5));
      const deps: string[] = [];
      for (let d = 0; d < depCount; d += 1) {
        deps.push(`C-${String(Math.floor(rand() * i) + 1)}`);
      }
      cards.push(
        makeCard({
          id: `card_${String(i)}`,
          code: `C-${String(i + 1)}`,
          column: cols[Math.floor(rand() * cols.length)] ?? 'Backlog',
          depends_on_codes: deps,
        }),
      );
    }

    const t0 = performance.now();
    const index = buildUnmetCardDependenciesIndex(cards);
    const elapsedMs = performance.now() - t0;

    expect(index.size).toBe(5000);
    // Spot-check parity on first, middle, and last cards.
    for (const sampleIdx of [0, 1, 42, 2500, 4999]) {
      const card = cards[sampleIdx];
      if (card !== undefined) {
        expect(index.get(card.id)).toEqual(getUnmetCardDependencies(card, cards));
      }
    }
    expect(elapsedMs).toBeLessThan(150);
  });
});
