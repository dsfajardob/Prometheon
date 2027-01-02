import { describe, expect, it } from 'vitest';
import {
  CANONICAL_PORTS,
  FLOW_INPUT_SOURCE,
  createDefaultPortsForKind,
  isPortCompatible,
  nodeInStep,
  stepIdProblem,
  stepLastNodes,
  stepNameError,
  trimStepText,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  CatalogModelEntry,
  EdgeInteraction,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  HarnessDescriptor,
  NodeId,
  NodeKind,
  OutputContract,
  PortDataType,
  StepId,
  StepInputDef,
  ValidationDiagnostic,
} from '@prometheon/contracts';
import {
  REVIEWER_MODEL_LACKS_VISION_CODE,
  modelSupportsVision,
  validateFlowDiagnostics,
  validateFlowFindings,
  validateFlowGraph,
  validateProposedEdge,
} from '../../validation';

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function makeNode(
  id: NodeId,
  kind: NodeKind,
  opts: {
    readonly label?: string;
    readonly turnId?: StepId | null;
    readonly enabled?: boolean;
    readonly parentLoopId?: NodeId | null;
    readonly loopMemberIds?: readonly NodeId[] | null;
    readonly stopsYolo?: boolean;
    readonly consultAgentNames?: readonly string[] | null;
    readonly turnTasks?: NonNullable<NonNullable<FlowNode['ui_meta']>['turn_tasks']>;
  } = {},
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: opts.label ?? id,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: opts.turnId ?? null,
      parent_loop_id: opts.parentLoopId ?? null,
      loop_member_ids: opts.loopMemberIds ? [...opts.loopMemberIds] : null,
      consult_agent_names: opts.consultAgentNames ? [...opts.consultAgentNames] : null,
      ...(opts.enabled !== undefined ? { enabled: opts.enabled } : {}),
      ...(opts.stopsYolo !== undefined ? { stops_yolo: opts.stopsYolo } : {}),
      ...(opts.turnTasks !== undefined ? { turn_tasks: opts.turnTasks } : {}),
    },
  };
}

function makeAgentProfile(
  id: AgentId,
  opts: {
    readonly name?: string;
    readonly provider?: string;
    readonly model?: string;
    readonly outputContract?: OutputContract;
    readonly assetWorker?: { readonly maxTries?: number; readonly candidateCount?: number };
  } = {},
): AgentProfile {
  return {
    id,
    project_id: null,
    name: opts.name ?? id,
    role: 'Role',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: opts.provider ?? 'OpenCode',
      model: opts.model ?? 'text-only-model',
      effort: null,
      system_prompt: '',
      main_prompt: '',
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      ...(opts.assetWorker !== undefined
        ? {
            asset_worker: {
              ways: ['code'],
              output_path: 'assets',
              ...(opts.assetWorker.maxTries !== undefined ? { max_tries: opts.assetWorker.maxTries } : {}),
              ...(opts.assetWorker.candidateCount !== undefined
                ? { candidate_count: opts.assetWorker.candidateCount }
                : {}),
            },
          }
        : {}),
    },
    output_contract: opts.outputContract ?? { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 120, max_turns: null, max_consults: null },
    created_at_utc_ms: 0,
    updated_at_utc_ms: 0,
  };
}

function makeGraph(
  nodes: readonly FlowNode[],
  edges: readonly FlowEdge[],
  turns: readonly FlowTurnDef[] = [],
  extraUiMeta: Partial<NonNullable<FlowGraph['ui_meta']>> = {},
): FlowGraph {
  return {
    id: 'flw_char',
    name: 'Characterization Flow',
    description: '',
    nodes: [...nodes],
    edges: [...edges],
    ui_meta: {
      turns: [...turns],
      is_template: false,
      ...extraUiMeta,
    },
  };
}

function makeForwardEdge(
  id: string,
  sourceNode: NodeId,
  targetNode: NodeId,
  opts: {
    readonly sourcePort?: string;
    readonly targetPort?: string;
    readonly interaction?: EdgeInteraction | null;
    readonly fanOut?: boolean;
    readonly when?: string | null;
    readonly isDefault?: boolean;
  } = {},
): FlowEdge {
  return {
    id,
    source_node: sourceNode,
    source_port: opts.sourcePort ?? CANONICAL_PORTS.HARNESS_OUT_TEXT,
    target_node: targetNode,
    target_port: opts.targetPort ?? CANONICAL_PORTS.HARNESS_IN_PROMPT,
    kind: 'Forward',
    ...(opts.interaction !== undefined ? { interaction: opts.interaction } : {}),
    ...(opts.fanOut !== undefined ? { fan_out: opts.fanOut } : {}),
    ...(opts.when !== undefined ? { when: opts.when } : {}),
    ...(opts.isDefault !== undefined ? { is_default: opts.isDefault } : {}),
  };
}

function makeLoopNode(
  id: NodeId,
  turnId: StepId | null,
  memberIds: readonly NodeId[],
  maxIterations: number = 3,
): FlowNode {
  return makeNode(
    id,
    {
      LoopController: {
        policy: {
          max_iterations: maxIterations,
          max_duration_ms: null,
          max_loop_tokens: null,
          max_run_tokens: null,
          break_on_quota_warning: true,
          until_data: [],
        },
      },
    },
    { turnId, loopMemberIds: memberIds },
  );
}

describe('Start/End visual-only invariants and boundary rules', () => {
  it('refuses every edge touching an End node regardless of direction, kind, or interaction', () => {
    const start = makeNode('start', { Start: {} });
    const end = makeNode('end', { End: {} });
    const agent = makeNode('a1', { Agent: { agent_id: 'agt_1', output_globs: [] } }, { turnId: 'step_1' });
    const turns: readonly FlowTurnDef[] = [{ id: 'step_1', order_index: 1, title: 'Work', description: '' }];
    const base = makeGraph([start, agent, end], [], turns);

    const forbiddenEdges: readonly FlowEdge[] = [
      makeForwardEdge('e_to_end', 'a1', 'end', { targetPort: CANONICAL_PORTS.END_IN }),
      makeForwardEdge('e_from_end', 'end', 'a1', { sourcePort: CANONICAL_PORTS.START_OUT }),
      makeForwardEdge('e_talk_end', 'a1', 'end', { interaction: 'Conversation', targetPort: CANONICAL_PORTS.END_IN }),
      makeForwardEdge('e_next_end', 'a1', 'end', { interaction: 'NextRound', targetPort: CANONICAL_PORTS.END_IN }),
      {
        id: 'e_loopback_end',
        source_node: 'a1',
        source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        target_node: 'end',
        target_port: CANONICAL_PORTS.END_IN,
        kind: 'LoopBack',
      },
    ];

    for (const edge of forbiddenEdges) {
      expect(validateProposedEdge(base, edge), edge.id).toEqual([
        { InvalidEndConnection: { edge_id: edge.id, node_id: 'end' } },
      ]);
      const diag = validateFlowDiagnostics({ ...base, edges: [edge] });
      expect(diag.valid, edge.id).toBe(false);
      expect(diag.errors.some((d) => d.code === 'invalid_end_connection' && d.edge_id === edge.id), edge.id).toBe(true);
    }
  });

  it('enforces exactly one Start node and disallows edges targeting Start', () => {
    const agent = makeNode('a1', { Agent: { agent_id: 'agt_1', output_globs: [] } }, { turnId: 's1' });
    const turn: FlowTurnDef = { id: 's1', order_index: 1, title: 'One', description: '' };

    const missingStart = validateFlowDiagnostics(makeGraph([agent], [], [turn]));
    expect(missingStart.errors.map((e) => e.code)).toContain('missing_start_node');

    const twoStarts = validateFlowDiagnostics(
      makeGraph([makeNode('start_1', { Start: {} }), makeNode('start_2', { Start: {} }), agent], [], [turn]),
    );
    expect(twoStarts.errors.filter((e) => e.code === 'multiple_start_nodes')).toEqual([
      expect.objectContaining({ code: 'multiple_start_nodes', node_id: 'start_2' }),
    ]);

    const intoStart = validateFlowDiagnostics(
      makeGraph(
        [makeNode('start_1', { Start: {} }), agent],
        [makeForwardEdge('e_to_start', 'a1', 'start_1', { targetPort: 'in' })],
        [turn],
      ),
    );
    expect(intoStart.errors.some((e) => e.code === 'invalid_start_connection' && e.edge_id === 'e_to_start')).toBe(true);
  });
});

describe('Port compatibility and cycle detection (seeded property-style invariants)', () => {
  it('matches isPortCompatible across all 25 PortDataType combinations in validateFlowGraph and validateProposedEdge', () => {
    const types: readonly PortDataType[] = ['Text', 'Json', 'Asset', 'Workspace', 'Any'];
    for (const srcType of types) {
      for (const dstType of types) {
        const src: FlowNode = {
          id: 'src',
          label: 'Source',
          position: { x: 0, y: 0 },
          kind: { Agent: { agent_id: null, output_globs: [] } },
          inputs: [],
          outputs: [{ id: 'o', label: 'Out', data_type: srcType, required: false, is_loop_feedback: false }],
        };
        const dst: FlowNode = {
          id: 'dst',
          label: 'Target',
          position: { x: 200, y: 0 },
          kind: { Agent: { agent_id: null, output_globs: [] } },
          inputs: [{ id: 'i', label: 'In', data_type: dstType, required: false, is_loop_feedback: false }],
          outputs: [],
        };
        const edge: FlowEdge = {
          id: `e_${srcType}_${dstType}`,
          source_node: 'src',
          source_port: 'o',
          target_node: 'dst',
          target_port: 'i',
          kind: 'Forward',
        };
        const base = makeGraph([src, dst], []);
        const expected = isPortCompatible(srcType, dstType)
          ? []
          : [{ IncompatiblePortTypes: { edge_id: edge.id, source_type: srcType, target_type: dstType } }];

        expect(validateProposedEdge(base, edge), `${srcType}->${dstType}`).toEqual(expected);
        expect(validateFlowGraph({ ...base, edges: [edge] }), `${srcType}->${dstType}`).toEqual(expected);
      }
    }
  });

  it('detects unguarded Forward OutputHandoff cycles across seeded random DAGs and ignores Conversation/NextRound back-edges', () => {
    for (let seed = 1; seed <= 30; seed += 1) {
      const rand = mulberry32(seed * 104729);
      const n = 6 + Math.floor(rand() * 20);
      const nodes: FlowNode[] = Array.from({ length: n }, (_, i) =>
        makeNode(`n_${String(i).padStart(2, '0')}`, { Agent: { agent_id: 'agt_1', output_globs: [] } }, { turnId: 's1' }),
      );

      // Build a guaranteed DAG with forward edges i -> j (i < j), keeping a spanning chain so ancestors reach descendants.
      const dagEdges: FlowEdge[] = [];
      let seq = 0;
      for (let i = 0; i < n - 1; i += 1) {
        const fromNode = nodes[i];
        const toNode = nodes[i + 1];
        if (fromNode !== undefined && toNode !== undefined) {
          seq += 1;
          dagEdges.push(makeForwardEdge(`chain_${String(seq)}`, fromNode.id, toNode.id));
        }
      }
      for (let i = 0; i < n; i += 1) {
        const fromNode = nodes[i];
        if (fromNode === undefined) continue;
        for (let j = i + 2; j < n; j += 1) {
          const toNode = nodes[j];
          if (toNode !== undefined && rand() < 0.15) {
            seq += 1;
            dagEdges.push(makeForwardEdge(`fwd_${String(seq)}`, fromNode.id, toNode.id));
          }
        }
      }

      const dagGraph = makeGraph(nodes, dagEdges);
      expect(validateFlowGraph(dagGraph), `DAG seed=${String(seed)}`).toEqual([]);

      // Adding Conversation and NextRound back-edges or self-loops MUST NOT create UnguardedCycle.
      const hi = 1 + Math.floor(rand() * (n - 1));
      const lo = Math.floor(rand() * hi);
      const hiNode = nodes[hi];
      const loNode = nodes[lo];
      if (hiNode === undefined || loNode === undefined) continue;
      const nonCycleBackEdges: readonly FlowEdge[] = [
        makeForwardEdge('conv_back', hiNode.id, loNode.id, { interaction: 'Conversation' }),
        makeForwardEdge('next_back', hiNode.id, loNode.id, { interaction: 'NextRound' }),
        makeForwardEdge('next_self', hiNode.id, hiNode.id, { interaction: 'NextRound' }),
      ];
      expect(
        validateFlowGraph(makeGraph(nodes, [...dagEdges, ...nonCycleBackEdges])),
        `non-cycle back edges seed=${String(seed)}`,
      ).toEqual([]);

      // Injecting a Forward OutputHandoff back-edge hi -> lo closes an SCC containing nodes[lo..hi].
      const cycleBackEdge = makeForwardEdge('cycle_back', hiNode.id, loNode.id, {
        interaction: 'OutputHandoff',
      });
      const cycleErrors = validateFlowGraph(makeGraph(nodes, [...dagEdges, cycleBackEdge]));
      const expectedScc = nodes
        .slice(lo, hi + 1)
        .map((node) => node.id)
        .sort();
      expect(cycleErrors, `injected cycle seed=${String(seed)}`).toEqual([{ UnguardedCycle: { nodes: expectedScc } }]);
      expect(validateProposedEdge(dagGraph, cycleBackEdge), `proposed cycle seed=${String(seed)}`).toEqual(cycleErrors);
    }
  });
});

describe('stepProblems characterization (pins PERF-004 hotspot)', () => {
  it('detects step_name_invalid, step_name_taken, step_id_invalid, turn_missing_active_node, step_input_*, and step_takes_later_output', () => {
    const start = makeNode('start', { Start: {} });
    const a1 = makeNode('a1', { Agent: { agent_id: 'agt_1', output_globs: [] } }, { turnId: 'step_a' });
    const a2 = makeNode('a2', { Agent: { agent_id: 'agt_2', output_globs: [] } }, { turnId: 'step_b' });
    const aDisabled = makeNode('a_off', { Agent: { agent_id: 'agt_3', output_globs: [] } }, { turnId: 'step_empty', enabled: false });

    const turns: readonly FlowTurnDef[] = [
      {
        id: 'step_a',
        order_index: 1,
        title: 'Plan',
        description: '',
        inputs: [
          { source: FLOW_INPUT_SOURCE, mode: 'whole' },
          { source: 'a2', mode: 'selected_fields', fields: [] },
          { source: 'a2', mode: 'whole' },
          { source: 'ghost_node', mode: 'whole' },
        ],
      },
      {
        id: 'step_b',
        order_index: 2,
        title: 'plan', // case-insensitive duplicate of 'Plan'
        description: '',
      },
      {
        id: 'input', // reserved step id
        order_index: 3,
        title: 'Bad/Name', // invalid character warning + no enabled agent
        description: '',
      },
      {
        id: 'step_empty',
        order_index: 4,
        title: 'Empty',
        description: '',
      },
    ];

    // a2 (order 2) hands output back to a1 (order 1) via Forward OutputHandoff -> step_takes_later_output AND satisfies inReach for step_a's input 'a2'.
    const edges: readonly FlowEdge[] = [makeForwardEdge('later_to_earlier', 'a2', 'a1')];
    const graph = makeGraph([start, a1, a2, aDisabled], edges, turns);

    const resp = validateFlowDiagnostics(graph);
    const errorCodes = resp.errors.map((d) => ({ code: d.code, turn_id: d.turn_id }));
    const warningCodes = resp.warnings.map((d) => ({ code: d.code, turn_id: d.turn_id }));

    expect(errorCodes).toContainEqual({ code: 'step_input_no_fields', turn_id: 'step_a' });
    expect(errorCodes).toContainEqual({ code: 'step_input_duplicate', turn_id: 'step_a' });
    expect(errorCodes).toContainEqual({ code: 'step_takes_later_output', turn_id: 'step_a' });
    expect(errorCodes).toContainEqual({ code: 'step_name_taken', turn_id: 'step_b' });
    expect(errorCodes).toContainEqual({ code: 'step_id_invalid', turn_id: 'input' });
    expect(errorCodes).toContainEqual({ code: 'turn_missing_active_node', turn_id: 'input' });
    expect(errorCodes).toContainEqual({ code: 'turn_missing_active_node', turn_id: 'step_empty' });

    expect(warningCodes).toContainEqual({ code: 'step_input_unused', turn_id: 'step_a' });
    expect(warningCodes).toContainEqual({ code: 'step_name_invalid', turn_id: 'input' });
    // 'a2' is handed into step_a via Forward edge so it MUST NOT trigger step_input_unused; only 'ghost_node' does.
    const unusedStepA = resp.warnings.filter((d) => d.code === 'step_input_unused' && d.turn_id === 'step_a');
    expect(unusedStepA).toHaveLength(1);
    expect(unusedStepA[0]?.message).toContain('ghost_node');
  });

  it('distinguishes NextRound vs OutputHandoff vs Conversation for step.inputs reachability and laterSources', () => {
    const start = makeNode('start', { Start: {} });
    const a1 = makeNode('a1', { Agent: { agent_id: 'agt_1', output_globs: [] } }, { turnId: 'step_1' });
    const a2 = makeNode('a2', { Agent: { agent_id: 'agt_2', output_globs: [] } }, { turnId: 'step_1' });
    const b1 = makeNode('b1', { Agent: { agent_id: 'agt_3', output_globs: [] } }, { turnId: 'step_2' });
    const turns: readonly FlowTurnDef[] = [
      {
        id: 'step_1',
        order_index: 1,
        title: 'One',
        description: '',
        inputs: [
          { source: 'a1', mode: 'whole' }, // intra-step NextRound IS in reach
          { source: 'a2', mode: 'whole' }, // intra-step OutputHandoff is NOT in reach
          { source: 'b1', mode: 'whole' }, // Conversation from step_2 is NOT in reach and NOT a laterSource
        ],
      },
      { id: 'step_2', order_index: 2, title: 'Two', description: '' },
    ];
    const edges: readonly FlowEdge[] = [
      makeForwardEdge('e_next_intra', 'a1', 'a2', { interaction: 'NextRound' }),
      makeForwardEdge('e_handoff_intra', 'a2', 'a1', { interaction: 'OutputHandoff' }),
      makeForwardEdge('e_conv_later', 'b1', 'a1', { interaction: 'Conversation' }),
      makeForwardEdge('e_next_later', 'b1', 'a2', { interaction: 'NextRound' }),
    ];

    const resp = validateFlowDiagnostics(makeGraph([start, a1, a2, b1], edges, turns));
    // Neither Conversation nor NextRound from step_2 triggers step_takes_later_output.
    expect(resp.errors.filter((e) => e.code === 'step_takes_later_output')).toEqual([]);
    // Only 'a2' is unused ('a1' reaches via intra-step NextRound; 'b1' reaches via e_next_later NextRound).
    const unused = resp.warnings.filter((w) => w.code === 'step_input_unused');
    expect(unused).toHaveLength(1);
    expect(unused[0]?.message).toContain("'a2'");
  });

  it('matches an independent stepProblems oracle across seeded multi-step graphs (3..12 steps)', () => {
    const STEP_PROBLEM_CODES = new Set([
      'step_name_invalid',
      'step_name_taken',
      'step_id_invalid',
      'turn_missing_active_node',
      'step_input_duplicate',
      'step_input_no_fields',
      'step_input_unused',
      'step_takes_later_output',
    ]);

    for (let seed = 1; seed <= 25; seed += 1) {
      const rand = mulberry32(seed * 31337);
      const stepCount = 3 + Math.floor(rand() * 10);
      const turns: FlowTurnDef[] = [];
      const nodes: FlowNode[] = [makeNode('start', { Start: {} })];

      for (let s = 0; s < stepCount; s += 1) {
        const sid: StepId = `step_${String(s)}`;
        const title = rand() < 0.12 ? 'SharedName' : `Step ${String(s + 1)}`;
        turns.push({
          id: sid,
          order_index: stepCount - s, // intentionally reversed order_index vs array order
          title,
          description: '',
        });
        const nodeCount = Math.floor(rand() * 3); // 0..2 nodes per step
        for (let k = 0; k < nodeCount; k += 1) {
          const nid: NodeId = `n_${String(s)}_${String(k)}`;
          nodes.push(
            makeNode(
              nid,
              { Agent: { agent_id: `agt_${nid}`, output_globs: [] } },
              { label: `Label ${nid}`, turnId: sid, enabled: rand() > 0.25 },
            ),
          );
        }
      }

      const agentNodes = nodes.filter((n) => 'Agent' in n.kind);
      const edges: FlowEdge[] = [];
      let edgeSeq = 0;
      for (const src of agentNodes) {
        for (const dst of agentNodes) {
          if (src.id === dst.id || rand() >= 0.14) continue;
          edgeSeq += 1;
          const roll = rand();
          const interaction: EdgeInteraction =
            roll < 0.6 ? 'OutputHandoff' : roll < 0.8 ? 'NextRound' : 'Conversation';
          edges.push(makeForwardEdge(`e_${String(edgeSeq)}`, src.id, dst.id, { interaction }));
        }
      }

      // Attach random step inputs referencing flow input, real nodes, or unknown nodes.
      const turnsWithInputs: FlowTurnDef[] = turns.map((turn) => {
        const inputCount = Math.floor(rand() * 4);
        const inputs: StepInputDef[] = [];
        for (let i = 0; i < inputCount; i += 1) {
          const srcRoll = rand();
          const pickedAgent = agentNodes[Math.floor(rand() * agentNodes.length)];
          const source =
            srcRoll < 0.2
              ? FLOW_INPUT_SOURCE
              : srcRoll < 0.85 && pickedAgent !== undefined
                ? pickedAgent.id
                : `missing_${String(i)}`;
          if (rand() < 0.35) {
            inputs.push({ source, mode: 'selected_fields', fields: rand() < 0.5 ? [] : ['field_a'] });
          } else {
            inputs.push({ source, mode: 'whole' });
          }
        }
        return inputs.length > 0 ? { ...turn, inputs } : turn;
      });

      const graph = makeGraph(nodes, edges, turnsWithInputs);
      const actual = validateFlowDiagnostics(graph);
      const actualStepDiags = [...actual.errors, ...actual.warnings]
        .filter((d) => STEP_PROBLEM_CODES.has(d.code))
        .map((d) => `${d.severity}:${d.code}:${d.turn_id ?? ''}:${d.message}`);

      // Independent reference oracle mirroring exact specification of stepProblems.
      const off = (n: FlowNode): boolean => n.ui_meta?.enabled === false;
      const orderSorted = [...turnsWithInputs].sort((a, b) => a.order_index - b.order_index);
      const rankByStep = new Map(orderSorted.map((t, idx) => [t.id, idx]));
      const oracle: string[] = [];
      const seenNames = new Set<string>();
      for (const step of turnsWithInputs) {
        const name = trimStepText(step.title);
        const nameErr = stepNameError(name);
        if (nameErr !== null) oracle.push(`warning:step_name_invalid:${step.id}:${nameErr} (step '${name || step.id}')`);
        const folded = name.toLowerCase();
        if (name.length > 0 && seenNames.has(folded)) oracle.push(`error:step_name_taken:${step.id}:Two steps are named '${name}'`);
        if (name.length > 0) seenNames.add(folded);
        const idProb = stepIdProblem(step.id);
        if (idProb === 'no_leading_letter') oracle.push(`error:step_id_invalid:${step.id}:Step '${name}': its id '${step.id}' must start with a letter`);
        if (idProb === 'reserved') oracle.push(`error:step_id_invalid:${step.id}:Step '${name}': '${step.id}' is a reserved name, not a step id`);
        if (stepLastNodes(graph, step.id, off).length === 0) {
          oracle.push(`error:turn_missing_active_node:${step.id}:Step '${name}' has no enabled agent that returns something`);
        }
        const inside = (id: NodeId): boolean => nodes.some((n) => n.id === id && nodeInStep(n, step.id));
        const seenSources = new Set<string>();
        for (const input of step.inputs ?? []) {
          if (seenSources.has(input.source)) {
            oracle.push(`error:step_input_duplicate:${step.id}:Step '${name}' narrows '${input.source}' twice`);
          }
          seenSources.add(input.source);
          if (input.mode === 'selected_fields' && (input.fields.length === 0 || input.fields.some((f) => trimStepText(f).length === 0))) {
            oracle.push(`error:step_input_no_fields:${step.id}:Step '${name}' takes some fields of '${input.source}': name them`);
          }
          const inReach =
            input.source === FLOW_INPUT_SOURCE ||
            edges.some(
              (e) =>
                e.kind === 'Forward' &&
                e.interaction !== 'Conversation' &&
                e.source_node === input.source &&
                (!inside(e.source_node) || e.interaction === 'NextRound') &&
                inside(e.target_node),
            );
          if (!inReach) {
            oracle.push(`warning:step_input_unused:${step.id}:Step '${name}' narrows '${input.source}', which nothing hands to it`);
          }
        }
        const ownRank = rankByStep.get(step.id);
        const laterStepIds = new Set<StepId>();
        if (ownRank !== undefined) {
          for (const e of edges) {
            if (e.kind !== 'Forward' || e.interaction === 'Conversation' || e.interaction === 'NextRound') continue;
            const dstStep = nodes.find((n) => n.id === e.target_node && !off(n))?.ui_meta?.turn_id ?? null;
            if (dstStep !== step.id) continue;
            const srcStep = nodes.find((n) => n.id === e.source_node && !off(n))?.ui_meta?.turn_id ?? null;
            if (srcStep !== null && (rankByStep.get(srcStep) ?? -1) > ownRank) laterStepIds.add(srcStep);
          }
        }
        for (const later of orderSorted.filter((t) => laterStepIds.has(t.id))) {
          oracle.push(
            `error:step_takes_later_output:${step.id}:Step '${name}' takes the output of step '${trimStepText(later.title)}', which runs after it`,
          );
        }
      }

      expect(actualStepDiags.sort(), `seed=${String(seed)}`).toEqual(oracle.sort());

      // Idempotence: validating the same graph twice produces bit-identical diagnostics and findings.
      const second = validateFlowDiagnostics(graph);
      expect(second).toEqual(actual);
    }
  });
});

describe('produces, edgeDeliversAsset, loop policies, and vision warnings (pins PERF-004 recursion)', () => {
  const noVisionHarness: HarnessDescriptor = {
    harness_id: 'OpenCode',
    harness_class: 'OpenCodeHarness',
    display_name: 'OpenCode',
    binary_name: 'opencode',
    capabilities: {},
    commands: [],
    models: [
      { id: 'text-only', label: 'Text Only', efforts: [], supports_vision: false },
      { id: 'vision-ok', label: 'Vision OK', efforts: [], supports_vision: true },
      { id: 'unknown-vision', label: 'Unknown', efforts: [] },
    ],
  };

  it('resolves modelSupportsVision with catalog precedence over descriptor and ignores removed catalog entries', () => {
    const catalog: readonly CatalogModelEntry[] = [
      {
        model: { id: 'text-only', label: 'Text Only (removed)', efforts: [], supports_vision: true },
        provenance: 'shipped',
        removed: true,
      },
      {
        model: { id: 'unknown-vision', label: 'Promoted Vision', efforts: [], supports_vision: false },
        provenance: 'user',
        removed: false,
      },
    ];
    expect(modelSupportsVision('   ', catalog, noVisionHarness.models)).toBeNull();
    // Removed catalog entry is ignored, falling back to descriptor (false).
    expect(modelSupportsVision('text-only', catalog, noVisionHarness.models)).toBe(false);
    // Active catalog entry overrides descriptor unset value.
    expect(modelSupportsVision('unknown-vision', catalog, noVisionHarness.models)).toBe(false);
    expect(modelSupportsVision('vision-ok', catalog, noVisionHarness.models)).toBe(true);
    expect(modelSupportsVision('unlisted-model', catalog, noVisionHarness.models)).toBeNull();
  });

  it('propagates produces(Cards) and produces(Verdict) through LoopControllers and chained Routers and terminates on cycles', () => {
    const start = makeNode('start', { Start: {} });
    const planner = makeNode(
      'planner',
      { Agent: { agent_id: 'agt_cards', output_globs: [], required_output: null } },
      { turnId: 's1' },
    );
    const loop = makeLoopNode('loop_1', 's1', ['planner'], 12); // > 10 triggers loop_max_iterations_high
    const router1 = makeNode('r1', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const router2 = makeNode('r2', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const consumer = makeNode(
      'consumer',
      { Agent: { agent_id: 'agt_text', output_globs: [], required_output: null } },
      { turnId: 's1' },
    );
    const turns: readonly FlowTurnDef[] = [{ id: 's1', order_index: 1, title: 'Work', description: '' }];
    const agents: readonly AgentProfile[] = [
      makeAgentProfile('agt_cards', { name: 'Planner', outputContract: { kind: 'cards' } }),
      makeAgentProfile('agt_text', { name: 'Consumer', outputContract: { kind: 'text', expected_files: [] } }),
    ];

    // planner (Cards) -> loop_1 (member) -> r1 -> r2 -> consumer (fan_out: true) should satisfy produces(r2, 'Cards').
    const validFanOutGraph = makeGraph(
      [start, planner, loop, router1, router2, consumer],
      [
        makeForwardEdge('loop_to_r1', 'loop_1', 'r1', {
          sourcePort: CANONICAL_PORTS.LOOP_EXIT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
        makeForwardEdge('r1_to_r2', 'r1', 'r2', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
        makeForwardEdge('r2_fanout', 'r2', 'consumer', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          fanOut: true,
        }),
      ],
      turns,
    );
    const resp = validateFlowDiagnostics(validFanOutGraph, { agents });
    expect(resp.errors.filter((e) => e.code === 'invalid_fan_out_source')).toEqual([]);
    expect(resp.warnings.map((w) => w.code)).toContain('loop_max_iterations_high');

    // Without a Cards producer (planner produces Text), fan_out through router chain MUST fail with invalid_fan_out_source.
    const textOnlyAgents: readonly AgentProfile[] = [
      makeAgentProfile('agt_cards', { name: 'Planner', outputContract: { kind: 'text', expected_files: [] } }),
      makeAgentProfile('agt_text', { name: 'Consumer', outputContract: { kind: 'text', expected_files: [] } }),
    ];
    const invalidFanOutResp = validateFlowDiagnostics(validFanOutGraph, { agents: textOnlyAgents });
    expect(invalidFanOutResp.errors.some((e) => e.code === 'invalid_fan_out_source' && e.edge_id === 'r2_fanout')).toBe(true);

    // Cyclic routers (r1 <-> r2) with verdict route must terminate cleanly and report invalid_verdict_source.
    const cyclicRouter1 = makeNode(
      'cr1',
      {
        Router: {
          route_field: 'verdict',
          routes: [
            { id: 'ok', label: 'Ok', when: 'verdict == "approved"', is_default: false, target_port: 'ok' },
            { id: 'def', label: 'Else', when: null, is_default: true, target_port: 'def' },
          ],
        },
      },
      { turnId: 's1' },
    );
    const cyclicRouter2 = makeNode('cr2', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const cyclicGraph = makeGraph(
      [start, cyclicRouter1, cyclicRouter2, consumer],
      [
        makeForwardEdge('cr1_to_cr2', 'cr1', 'cr2', { sourcePort: 'ok', targetPort: CANONICAL_PORTS.ROUTER_IN }),
        makeForwardEdge('cr2_to_cr1', 'cr2', 'cr1', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
      ],
      turns,
    );
    const cyclicResp = validateFlowDiagnostics(cyclicGraph, { agents: textOnlyAgents });
    expect(cyclicResp.errors.some((e) => e.code === 'invalid_verdict_source' && e.node_id === 'cr1')).toBe(true);
    expect(cyclicResp.errors.some((e) => e.code === 'unguarded_cycle')).toBe(true);
  });

  it('enforces conditional branch exhaustiveness outside loops and exempts edges inside a loop', () => {
    const start = makeNode('start', { Start: {} });
    const judge = makeNode(
      'judge',
      { Agent: { agent_id: 'agt_judge', output_globs: [], required_output: 'Verdict' } },
      { turnId: 's1' },
    );
    const target = makeNode('target', { Agent: { agent_id: 'agt_t', output_globs: [] } }, { turnId: 's1' });
    const turns: readonly FlowTurnDef[] = [{ id: 's1', order_index: 1, title: 'Review', description: '' }];
    const agents: readonly AgentProfile[] = [
      makeAgentProfile('agt_judge', { name: 'Judge', outputContract: { kind: 'verdict' } }),
      makeAgentProfile('agt_t', { name: 'Target' }),
    ];

    // Outside a loop, a single approved branch without rejected or default is non-exhaustive.
    const partialBranch = makeGraph(
      [start, judge, target],
      [makeForwardEdge('e_ok', 'judge', 'target', { when: 'verdict == "approved"' })],
      turns,
    );
    expect(
      validateFlowDiagnostics(partialBranch, { agents }).errors.some(
        (e) => e.code === 'non_exhaustive_conditional_branches' && e.node_id === 'judge',
      ),
    ).toBe(true);

    // Exhaustive approved + rejected verdict branches satisfy the check without a default.
    const exhaustiveBranches = makeGraph(
      [start, judge, target],
      [
        makeForwardEdge('e_ok', 'judge', 'target', { when: 'verdict == "approved"' }),
        makeForwardEdge('e_no', 'judge', 'target', { when: '"rejected" == output.verdict' }),
      ],
      turns,
    );
    expect(
      validateFlowDiagnostics(exhaustiveBranches, { agents }).errors.filter(
        (e) => e.code === 'non_exhaustive_conditional_branches',
      ),
    ).toEqual([]);

    // Inside a loop, a conditional edge between two loop members requires no default.
    const loop = makeLoopNode('loop_1', 's1', ['judge', 'target']);
    const insideLoopGraph = makeGraph(
      [start, loop, judge, target],
      [makeForwardEdge('e_ok', 'judge', 'target', { when: 'verdict == "approved"' })],
      turns,
    );
    expect(
      validateFlowDiagnostics(insideLoopGraph, { agents }).errors.filter(
        (e) => e.code === 'non_exhaustive_conditional_branches',
      ),
    ).toEqual([]);
  });

  it('pins all asset delivery paths (direct port, Input Asset, LoopController continue/exit, Router chain, step requires/prerequisite_outputs, review adviser, self-reviewing worker)', () => {
    const blindProfile = makeAgentProfile('agt_blind', {
      name: 'Blind Reviewer',
      provider: 'OpenCode',
      model: 'text-only',
      outputContract: { kind: 'verdict' },
    });
    const visionProfile = makeAgentProfile('agt_vision', {
      name: 'Vision Reviewer',
      provider: 'OpenCode',
      model: 'vision-ok',
      outputContract: { kind: 'verdict' },
    });
    const artistProfile = makeAgentProfile('agt_artist', {
      name: 'Artist',
      provider: 'OpenCode',
      model: 'vision-ok',
      outputContract: { kind: 'asset', accepted_mimes: ['image/png'] },
    });
    const selfReviewBlind = makeAgentProfile('agt_self_blind', {
      name: 'Self Blind Artist',
      provider: 'OpenCode',
      model: 'text-only',
      outputContract: { kind: 'asset', accepted_mimes: ['image/png'] },
      assetWorker: { maxTries: 2 },
    });
    const baseCtx = {
      agents: [blindProfile, visionProfile, artistProfile, selfReviewBlind],
      harnesses: [noVisionHarness],
    };
    const start = makeNode('start', { Start: {} });
    const assetInput = makeNode('in_asset', {
      Input: {
        value: {
          Asset: {
            hash: 'b'.repeat(64),
            kind: 'Image',
            mime: 'image/png',
            size_bytes: 42,
            filename: 'a.png',
            producer_node: 'in_asset',
          },
        },
      },
    });
    const s1: FlowTurnDef = { id: 's1', order_index: 1, title: 'Art', description: '', output_name: 'art_out' };
    const s2: FlowTurnDef = { id: 's2', order_index: 2, title: 'Check', description: '' };

    const hasVisionWarning = (graph: FlowGraph, nodeId: NodeId): boolean =>
      validateFlowDiagnostics(graph, baseCtx).warnings.some(
        (w) => w.code === REVIEWER_MODEL_LACKS_VISION_CODE && w.node_id === nodeId,
      );

    // 1. Direct Asset Input -> Router -> LoopController.continue -> Blind Reviewer (via Any ports).
    const router = makeNode('r_asset', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const loop = makeLoopNode('loop_asset', 's1', ['rev_1']);
    const rev1 = makeNode('rev_1', { Agent: { agent_id: 'agt_blind', output_globs: [] } }, { turnId: 's1' });
    const transitiveGraph = makeGraph(
      [start, assetInput, router, loop, rev1],
      [
        makeForwardEdge('e1', 'in_asset', 'r_asset', {
          sourcePort: CANONICAL_PORTS.INPUT_OUT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
        makeForwardEdge('e2', 'r_asset', 'loop_asset', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.LOOP_IN,
        }),
        makeForwardEdge('e3', 'loop_asset', 'rev_1', {
          sourcePort: CANONICAL_PORTS.LOOP_CONTINUE,
          targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(transitiveGraph, 'rev_1')).toBe(true);

    // 1b. LoopController.exit delivers asset when a loop member produces Asset; cyclic router edgeDeliversAsset terminates safely.
    const artistInLoop = makeNode('art_loop', { Agent: { agent_id: 'agt_artist', output_globs: [] } }, { turnId: 's1' });
    const exitLoop = makeLoopNode('loop_exit_asset', 's1', ['art_loop']);
    const revAfterExit = makeNode('rev_exit', { Agent: { agent_id: 'agt_blind', output_globs: [] } }, { turnId: 's1' });
    const exitGraph = makeGraph(
      [start, artistInLoop, exitLoop, revAfterExit],
      [
        makeForwardEdge('e_exit', 'loop_exit_asset', 'rev_exit', {
          sourcePort: CANONICAL_PORTS.LOOP_EXIT,
          targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(exitGraph, 'rev_exit')).toBe(true);

    const cycR1 = makeNode('cyc_r1', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const cycR2 = makeNode('cyc_r2', { Router: { route_field: null, routes: [] } }, { turnId: 's1' });
    const cycAssetGraph = makeGraph(
      [start, cycR1, cycR2, rev1],
      [
        makeForwardEdge('cr_12', 'cyc_r1', 'cyc_r2', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
        makeForwardEdge('cr_21', 'cyc_r2', 'cyc_r1', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.ROUTER_IN,
        }),
        makeForwardEdge('cr_out', 'cyc_r2', 'rev_1', {
          sourcePort: CANONICAL_PORTS.ROUTER_OUT,
          targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(cycAssetGraph, 'rev_1')).toBe(false);

    // 2. Conversation edge or disabled source does NOT deliver asset.
    const artist = makeNode('art_1', { Agent: { agent_id: 'agt_artist', output_globs: [] } }, { turnId: 's1' });
    const convOnlyGraph = makeGraph(
      [start, artist, rev1],
      [
        makeForwardEdge('e_conv', 'art_1', 'rev_1', {
          sourcePort: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          targetPort: CANONICAL_PORTS.HARNESS_IN_ASSET,
          interaction: 'Conversation',
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(convOnlyGraph, 'rev_1')).toBe(false);

    const disabledArtist = makeNode(
      'art_off',
      { Agent: { agent_id: 'agt_artist', output_globs: [] } },
      { turnId: 's1', enabled: false },
    );
    const disabledSourceGraph = makeGraph(
      [start, disabledArtist, rev1],
      [
        makeForwardEdge('e_off', 'art_off', 'rev_1', {
          sourcePort: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          targetPort: CANONICAL_PORTS.HARNESS_IN_ASSET,
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(disabledSourceGraph, 'rev_1')).toBe(false);

    // 3. Step-level asset delivery via step.requires and step.prerequisite_outputs.
    const revInS2 = makeNode('rev_2', { Agent: { agent_id: 'agt_blind', output_globs: [] } }, { turnId: 's2' });
    const viaRequires = makeGraph([start, artist, revInS2], [], [s1, { ...s2, requires: ['s1'] }]);
    expect(hasVisionWarning(viaRequires, 'rev_2')).toBe(true);

    const viaPrereqOutput = makeGraph([start, artist, revInS2], [], [s1, { ...s2, prerequisite_outputs: ['art_out'] }]);
    expect(hasVisionWarning(viaPrereqOutput, 'rev_2')).toBe(true);

    // 4. Review adviser (mayCarryStopsYolo) in an asset-fed per_card_loop + approve_card step.
    const cardStep: FlowTurnDef = {
      id: 's_cards',
      order_index: 2,
      title: 'Cards',
      description: '',
      step_mode: 'per_card_loop',
      gate: { kind: 'approve_card', prompt: null },
    };
    const adviser = makeNode(
      'adv_1',
      { Agent: { agent_id: 'agt_blind', output_globs: [], required_output: 'Verdict' } },
      { turnId: 's_cards' },
    );
    const workerInCardStep = makeNode(
      'art_in_cards',
      { Agent: { agent_id: 'agt_artist', output_globs: [] } },
      { turnId: 's_cards' },
    );
    const adviserGraph = makeGraph([start, workerInCardStep, adviser], [], [cardStep]);
    expect(hasVisionWarning(adviserGraph, 'adv_1')).toBe(true);

    // 5. Self-reviewing asset worker (max_tries > 1) warns even with no incoming asset edge.
    const selfWorkerNode = makeNode(
      'self_1',
      { Agent: { agent_id: 'agt_self_blind', output_globs: [] } },
      { turnId: 's1' },
    );
    expect(hasVisionWarning(makeGraph([start, selfWorkerNode], [], [s1]), 'self_1')).toBe(true);

    // 6. Vision-capable model produces zero vision warnings on the exact same transitive graph.
    const visionRev = makeNode('rev_v', { Agent: { agent_id: 'agt_vision', output_globs: [] } }, { turnId: 's1' });
    const visionGraph = makeGraph(
      [start, assetInput, visionRev],
      [
        makeForwardEdge('e_v', 'in_asset', 'rev_v', {
          sourcePort: CANONICAL_PORTS.INPUT_OUT,
          targetPort: CANONICAL_PORTS.HARNESS_IN_ASSET,
        }),
      ],
      [s1],
    );
    expect(hasVisionWarning(visionGraph, 'rev_v')).toBe(false);
  });

  it('pins duplicate agent name grouping, loop cross-step rules, talk-line endpoints, and findings parity', () => {
    const start = makeNode('start', { Start: {} });
    const turns: readonly FlowTurnDef[] = [
      { id: 's1', order_index: 1, title: 'One', description: '', conversation_turns: 2 },
      { id: 's2', order_index: 2, title: 'Two', description: '' },
    ];
    const agtA = makeAgentProfile('agt_a', { name: 'Builder' });
    const agtB = makeAgentProfile('agt_b', { name: 'builder' }); // different agent_id, same case-folded name

    // Same agent_id in two different steps is ALLOWED.
    const sameAgentAcrossSteps = makeGraph(
      [
        start,
        makeNode('n1', { Agent: { agent_id: 'agt_a', output_globs: [] } }, { label: 'Builder', turnId: 's1' }),
        makeNode('n2', { Agent: { agent_id: 'agt_a', output_globs: [] } }, { label: 'Builder', turnId: 's2' }),
      ],
      [],
      turns,
    );
    expect(
      validateFlowDiagnostics(sameAgentAcrossSteps, { agents: [agtA, agtB] }).errors.filter(
        (e) => e.code === 'duplicate_agent_name',
      ),
    ).toEqual([]);

    // Same agent_id in the SAME step, or different agent_ids with same name across steps, MUST error.
    const dupGraph = makeGraph(
      [
        start,
        makeNode('n1', { Agent: { agent_id: 'agt_a', output_globs: [] } }, { label: 'Builder', turnId: 's1' }),
        makeNode('n2', { Agent: { agent_id: 'agt_b', output_globs: [] } }, { label: 'Builder', turnId: 's2' }),
        makeNode('sub_1', { SubFlow: { flow_id: 'flw_child', output_kind: 'Any' } }, { turnId: 's2' }),
        makeLoopNode('loop_bad', 's1', ['n2']),
      ],
      [],
      turns,
      {
        talk_lines: [
          { id: 't_self', from_node: 'n1', to_node: 'n1', turn_id: 's1' },
          { id: 't_sub', from_node: 'n1', to_node: 'sub_1', turn_id: 's1' },
        ],
      },
    );
    const findings = validateFlowFindings(dupGraph, { agents: [agtA, agtB] });
    const diag = validateFlowDiagnostics(dupGraph, { agents: [agtA, agtB] });

    // validateFlowDiagnostics MUST be an exact projection of validateFlowFindings.
    expect(diag.errors).toEqual(findings.errors.map((f) => f.diagnostic));
    expect(diag.warnings).toEqual(findings.warnings.map((f) => f.diagnostic));
    expect(diag.valid).toBe(diag.errors.length === 0);

    const errCodes: readonly ValidationDiagnostic[] = diag.errors;
    expect(errCodes.filter((e) => e.code === 'duplicate_agent_name').map((e) => e.node_id)).toEqual(['n1', 'n2']);
    expect(errCodes.some((e) => e.code === 'loop_crosses_turns' && e.loop_id === 'loop_bad')).toBe(true);
    expect(errCodes.some((e) => e.code === 'self_talk_line' && e.edge_id === 't_self')).toBe(true);
    expect(errCodes.some((e) => e.code === 'talk_line_into_subflow' && e.edge_id === 't_sub')).toBe(true);
    // Because conversation_turns > 0 and neither n1 nor n2 has a valid talk line, both emit isolated_agent_no_talk_lines.
    expect(diag.warnings.filter((w) => w.code === 'isolated_agent_no_talk_lines').map((w) => w.node_id)).toEqual([
      'n1',
      'n2',
    ]);
  });

  it('integrates LoopBack target rules, repeat/break-rule findings, and invalid_parent_loop in validateFlowDiagnostics', () => {
    const start = makeNode('start', { Start: {} });
    const a1 = makeNode(
      'a1',
      { Agent: { agent_id: 'agt_1', output_globs: [] } },
      { turnId: 's1', parentLoopId: 'not_a_loop' },
    );
    const loop = makeLoopNode('loop_1', 's1', ['a1'], 3);
    const turns: readonly FlowTurnDef[] = [
      { id: 's1', order_index: 1, title: 'Work', description: '', step_mode: 'per_card_loop' },
    ];
    const graph = makeGraph(
      [start, a1, loop],
      [
        {
          id: 'lb_to_agent',
          source_node: 'a1',
          source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: 'a1',
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'LoopBack',
        },
        {
          id: 'lb_to_loop_in',
          source_node: 'a1',
          source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: 'loop_1',
          target_port: CANONICAL_PORTS.LOOP_IN,
          kind: 'LoopBack',
        },
        {
          id: 'lb_valid',
          source_node: 'a1',
          source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: 'loop_1',
          target_port: CANONICAL_PORTS.LOOP_FEEDBACK,
          kind: 'LoopBack',
        },
      ],
      turns,
      {
        repeat: {
          mode: { kind: 'rounds', count: 2 },
          rules: [{ when: 'ghost.text == "ok"', ends: 'session' }],
        },
      },
    );

    const diag = validateFlowDiagnostics(graph);
    const lbErrors = diag.errors.filter((e) => e.code === 'invalid_loop_back_target');
    expect(lbErrors.map((e) => e.edge_id)).toEqual(['lb_to_agent', 'lb_to_loop_in']);
    expect(diag.errors.some((e) => e.code === 'invalid_parent_loop' && e.node_id === 'a1')).toBe(true);
    expect(diag.errors.some((e) => e.code === 'repeat_with_cards')).toBe(true);
    expect(diag.errors.some((e) => e.code === 'break_rule_name')).toBe(true);
  });
});
