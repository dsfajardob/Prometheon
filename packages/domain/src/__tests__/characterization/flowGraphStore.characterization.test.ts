import { beforeEach, describe, expect, it } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGraph,
  FlowNode,
  NodeId,
  NodeKind,
  StepId,
} from '@prometheon/contracts';
import { isFlowNodeDisabled, useFlowGraphStore } from '../../flowGraphStore';
import { createBlankTurnAwareFlow } from '../../flowTemplatesLibrary';
import { validateFlowDiagnostics, validateFlowGraph } from '../../validation';

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function makeAgentProfile(id: string, name: string): AgentProfile {
  return {
    id,
    project_id: null,
    name,
    role: 'Engineer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: null,
      system_prompt: '',
      main_prompt: '',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'text', expected_files: ['docs/out.md'] },
    budgets: { timeout_secs: 120, max_turns: null, max_consults: null },
    created_at_utc_ms: 0,
    updated_at_utc_ms: 0,
  };
}

function makeAgentNode(
  id: NodeId,
  turnId: StepId,
  x: number,
  y: number,
  agentId: string = 'agt_dev',
  requiredOutput: 'Verdict' | null = null,
): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: agentId,
      overrides: null,
      output_globs: [],
      required_output: requiredOutput,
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
    },
  };
}

function makeBaseFlow(): FlowGraph {
  const startPorts = createDefaultPortsForKind({ Start: {} });
  const endPorts = createDefaultPortsForKind({ End: {} });
  return {
    id: 'flw_store_char',
    name: 'Store Characterization',
    description: 'Initial description',
    nodes: [
      {
        id: 'node-start',
        label: 'Start',
        position: { x: 40, y: 200 },
        kind: { Start: {} },
        inputs: startPorts.inputs,
        outputs: startPorts.outputs,
      },
      makeAgentNode('agent-a', 'turn_1', 260, 200, 'agt_a'),
      makeAgentNode('agent-b', 'turn_1', 540, 200, 'agt_b'),
      {
        id: 'node-end',
        label: 'End',
        position: { x: 860, y: 200 },
        kind: { End: {} },
        inputs: endPorts.inputs,
        outputs: endPorts.outputs,
      },
    ],
    edges: [
      {
        id: 'edge:agent-a.text->agent-b.prompt:Forward',
        source_node: 'agent-a',
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: 'agent-b',
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
    ui_meta: {
      turns: [
        {
          id: 'turn_1',
          order_index: 1,
          title: '1 Build',
          description: 'Build step',
          output_name: 'build',
          output_kind: 'Text',
          conversation_turns: null,
        },
        {
          id: 'turn_2',
          order_index: 2,
          title: '2 Review',
          description: 'Review step',
          output_name: 'review',
          output_kind: 'Verdict',
          conversation_turns: null,
        },
      ],
      is_template: false,
      template_badge: null,
      rounds: null,
      active_round_id: null,
      engine_class: 'TurnRoundFlowEngine',
      config_file_path: null,
    },
  };
}

function captureSnapshot(): {
  readonly graph: FlowGraph;
  readonly validationErrors: ReturnType<typeof useFlowGraphStore.getState>['validationErrors'];
  readonly validationDiagnostics: ReturnType<typeof useFlowGraphStore.getState>['validationDiagnostics'];
  readonly validationWarnings: ReturnType<typeof useFlowGraphStore.getState>['validationWarnings'];
} {
  const s = useFlowGraphStore.getState();
  return {
    graph: structuredClone(s.toFlowGraph()),
    validationErrors: structuredClone(s.validationErrors),
    validationDiagnostics: structuredClone(s.validationDiagnostics),
    validationWarnings: structuredClone(s.validationWarnings),
  };
}

beforeEach(() => {
  const store = useFlowGraphStore.getState();
  store.setValidationContext(null);
  store.loadFlow(makeBaseFlow(), 1);
});

describe('flowGraphStore Start/End boundary anchor protection', () => {
  it('forbids deleting, duplicating, disabling, assigning, connecting, or replacing Start/End anchors', () => {
    const store = useFlowGraphStore.getState();
    const initialIds = store.nodes.map((n) => n.id);

    store.removeNode('node-start');
    store.removeNode('node-end');
    expect(store.removeNodes(['node-start', 'node-end'])).toBe(0);
    expect(useFlowGraphStore.getState().nodes.map((n) => n.id)).toEqual(initialIds);

    expect(store.duplicateNode('node-start')).toBeNull();
    expect(store.duplicateNode('node-end')).toBeNull();
    expect(store.quickConnectNewAgent('node-end')).toBeNull();

    store.setNodeEnabled('node-start', false);
    store.setNodeEnabled('node-end', false);
    for (const anchor of useFlowGraphStore.getState().nodes.filter((n) => 'Start' in n.kind || 'End' in n.kind)) {
      expect(isFlowNodeDisabled(anchor)).toBe(false);
    }

    store.assignNodeToTurn('node-start', 'turn_1');
    store.assignNodeToTurn('node-end', 'turn_1');
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'node-start')?.ui_meta?.turn_id ?? null).toBeNull();
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'node-end')?.ui_meta?.turn_id ?? null).toBeNull();

    const toEnd = store.connectEdge({
      sourceNode: 'agent-b',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: 'node-end',
      targetPort: CANONICAL_PORTS.END_IN,
      kind: 'Forward',
    });
    expect(toEnd.ok).toBe(false);
    expect(toEnd.errors).toHaveLength(1);
    expect(toEnd.errors[0]).toHaveProperty('InvalidEndConnection');
    expect(useFlowGraphStore.getState().lastConnectionError).toContain('End');
    expect(useFlowGraphStore.getState().edges).toHaveLength(1);

    const wirelessToEnd = store.toggleWirelessDataLink('agent-b', 'node-end');
    expect(wirelessToEnd).toEqual({ ok: false, errors: [] });

    const replaceStart = store.applyNodeReplacement(makeAgentNode('node-start', 'turn_1', 0, 0), []);
    expect(replaceStart.ok).toBe(false);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain('Start and End');
  });

  it('ensureStartAndEndNodes restores missing anchors with End having zero ports', () => {
    const withoutAnchors: FlowGraph = {
      ...makeBaseFlow(),
      nodes: [makeAgentNode('agent-a', 'turn_1', 300, 200)],
      edges: [],
    };
    const store = useFlowGraphStore.getState();
    store.loadFlow(withoutAnchors);
    store.ensureStartAndEndNodes();

    const next = useFlowGraphStore.getState();
    const start = next.nodes.find((n) => 'Start' in n.kind);
    const end = next.nodes.find((n) => 'End' in n.kind);
    expect(start).toBeDefined();
    expect(end).toBeDefined();
    expect(end?.inputs).toEqual([]);
    expect(end?.outputs).toEqual([]);
    expect(next.isDirty).toBe(true);
  });
});

describe('flowGraphStore position updates (pins PERF-001 drag invariants)', () => {
  it('updates coordinates and isDirty while keeping validation errors, diagnostics, and warnings strictly invariant', () => {
    const before = captureSnapshot();
    expect(useFlowGraphStore.getState().isDirty).toBe(false);

    // No-op position updates leave state clean and unchanged.
    useFlowGraphStore.getState().updateNodePosition('agent-a', { x: 260, y: 200 });
    useFlowGraphStore.getState().updateNodePosition('unknown-node', { x: 10, y: 10 });
    useFlowGraphStore.getState().updateNodePositions([]);
    useFlowGraphStore.getState().updateNodePositions([{ nodeId: 'agent-a', position: { x: 260, y: 200 } }]);
    expect(useFlowGraphStore.getState().isDirty).toBe(false);

    // Simulate 60 drag frames on single and multiple nodes.
    for (let step = 1; step <= 60; step += 1) {
      useFlowGraphStore.getState().updateNodePosition('agent-a', { x: 260 + step * 3, y: 200 + step });
      useFlowGraphStore.getState().updateNodePositions([
        { nodeId: 'agent-b', position: { x: 540 + step * 2, y: 200 - step } },
      ]);
    }

    const after = useFlowGraphStore.getState();
    expect(after.isDirty).toBe(true);
    expect(after.nodes.find((n) => n.id === 'agent-a')?.position).toEqual({ x: 440, y: 260 });
    expect(after.nodes.find((n) => n.id === 'agent-b')?.position).toEqual({ x: 660, y: 140 });
    expect(after.validationErrors).toEqual(before.validationErrors);
    expect(after.validationDiagnostics).toEqual(before.validationDiagnostics);
    expect(after.validationWarnings).toEqual(before.validationWarnings);
  });

  it('keeps validationErrors, validationDiagnostics, and validationWarnings synchronized with pure validators across mutations', () => {
    const assertValidationParity = (label: string): void => {
      const s = useFlowGraphStore.getState();
      const graph = s.toFlowGraph();
      const expectedBase = validateFlowGraph(graph);
      const expectedDiag = validateFlowDiagnostics(graph, s.validationContext ?? undefined);
      expect(s.validationErrors, `${label}: validationErrors`).toEqual(expectedBase);
      expect(s.validationDiagnostics, `${label}: validationDiagnostics`).toEqual([
        ...expectedDiag.errors,
        ...expectedDiag.warnings,
      ]);
      expect(s.validationWarnings, `${label}: validationWarnings`).toEqual(expectedDiag.warnings);
    };

    assertValidationParity('initial');
    useFlowGraphStore.getState().addNode(makeAgentNode('agent-orphan', 'turn_missing', 400, 380, 'agt_c'));
    assertValidationParity('addNode with unknown turn');
    useFlowGraphStore.getState().updateNodePosition('agent-orphan', { x: 480, y: 420 });
    assertValidationParity('updateNodePosition');
    useFlowGraphStore.getState().assignNodeToTurn('agent-orphan', 'turn_2');
    assertValidationParity('assignNodeToTurn');
    useFlowGraphStore.getState().connectEdge({
      sourceNode: 'agent-b',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: 'agent-orphan',
      targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
    });
    assertValidationParity('connectEdge');
    useFlowGraphStore.getState().removeNode('agent-orphan');
    assertValidationParity('removeNode');
    useFlowGraphStore.getState().undoGraphMutation();
    assertValidationParity('undoGraphMutation');
    useFlowGraphStore.getState().redoGraphMutation();
    assertValidationParity('redoGraphMutation');
  });
});

describe('flowGraphStore node, edge, step, and loop mutations', () => {
  it('validates connectEdge and updateEdgeModeAndInteraction, preserving handoff_mode and rejecting cycles', () => {
    const store = useFlowGraphStore.getState();

    // Closing an unguarded cycle agent-b -> agent-a is rejected without mutating edges.
    const cycleRes = store.connectEdge({
      sourceNode: 'agent-b',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: 'agent-a',
      targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
      interaction: 'OutputHandoff',
    });
    expect(cycleRes.ok).toBe(false);
    expect(cycleRes.errors).toEqual([{ UnguardedCycle: { nodes: ['agent-a', 'agent-b'] } }]);
    expect(useFlowGraphStore.getState().edges).toHaveLength(1);

    // Connecting agent-b -> agent-a as NextRound succeeds (no cycle).
    const nextRoundRes = store.connectEdge({
      sourceNode: 'agent-b',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: 'agent-a',
      targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
      interaction: 'NextRound',
    });
    expect(nextRoundRes).toEqual({ ok: true, errors: [] });
    const nextRoundEdge = useFlowGraphStore.getState().edges[1];
    expect(nextRoundEdge).toBeDefined();
    if (nextRoundEdge === undefined) return;

    store.setEdgesHandoffMode([nextRoundEdge.id], 'summary');
    expect(useFlowGraphStore.getState().edges.find((e) => e.id === nextRoundEdge.id)?.handoff_mode).toBe('summary');

    // Converting NextRound edge to OutputHandoff would close a cycle -> rejected; edge stays NextRound + summary.
    const convertFail = store.updateEdgeModeAndInteraction(nextRoundEdge.id, 'Forward', 'OutputHandoff');
    expect(convertFail.ok).toBe(false);
    expect(convertFail.errors).toEqual([{ UnguardedCycle: { nodes: ['agent-a', 'agent-b'] } }]);
    expect(useFlowGraphStore.getState().edges.find((e) => e.id === nextRoundEdge.id)?.interaction).toBe('NextRound');

    // Converting NextRound edge to Conversation succeeds and preserves handoff_mode.
    const convertOk = store.updateEdgeModeAndInteraction(nextRoundEdge.id, 'Forward', 'Conversation');
    expect(convertOk).toEqual({ ok: true, errors: [] });
    const updatedEdge = useFlowGraphStore.getState().edges.find((e) => e.id === nextRoundEdge.id);
    expect(updatedEdge?.interaction).toBe('Conversation');
    expect(updatedEdge?.handoff_mode).toBe('summary');
  });

  it('auto-wires first agent added to a step from the previous step last nodes and supports addStepInsideLoop', () => {
    const profile = makeAgentProfile('agt_reviewer', 'Reviewer');
    const added = useFlowGraphStore.getState().addAgentProfileNode(profile, { x: 640, y: 200 }, 'turn_2');
    expect(added.ui_meta?.turn_id).toBe('turn_2');
    // agent-b is the sole last node of turn_1 -> auto-wired agent-b.text -> added.prompt.
    const autoEdge = useFlowGraphStore
      .getState()
      .edges.find((e) => e.source_node === 'agent-b' && e.target_node === added.id);
    expect(autoEdge).toBeDefined();
    expect(autoEdge?.source_port).toBe(CANONICAL_PORTS.HARNESS_OUT_TEXT);
    expect(autoEdge?.target_port).toBe(CANONICAL_PORTS.HARNESS_IN_PROMPT);

    // Group agent-a and agent-b into a loop and add a third step inside that loop.
    const loopId = useFlowGraphStore.getState().groupSelectionAsLoop(['agent-a', 'agent-b'], 'Build Loop');
    expect(loopId).not.toBeNull();
    if (loopId === null) return;

    const innerNode = makeAgentNode('agent-inside', 'turn_1', 0, 0, 'agt_c');
    const insideRes = useFlowGraphStore.getState().addStepInsideLoop(loopId, innerNode);
    expect(insideRes).toEqual({ ok: true, errors: [] });

    const state = useFlowGraphStore.getState();
    expect(state.edges.some((e) => e.kind === 'Forward' && e.source_node === loopId && e.target_node === 'agent-inside')).toBe(true);
    expect(state.edges.some((e) => e.kind === 'LoopBack' && e.source_node === 'agent-inside' && e.target_node === loopId)).toBe(true);
    expect(state.validationErrors).toEqual([]);
  });

  it('strips invalid stops_yolo automatically when step loses approve_card gate', () => {
    const store = useFlowGraphStore.getState();
    store.updateFlowStep('turn_2', {
      step_mode: 'per_card_loop',
      gate: { kind: 'approve_card', prompt: null },
    });
    const adviser = makeAgentNode('adv-1', 'turn_2', 640, 200, 'agt_adv', 'Verdict');
    store.addNode(adviser);
    store.setNodeStopsYolo('adv-1', true);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv-1')?.ui_meta?.stops_yolo).toBe(true);

    // Removing the approve_card gate strips stops_yolo from the adviser node.
    store.updateFlowStep('turn_2', { gate: null });
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv-1')?.ui_meta?.stops_yolo).toBeUndefined();
  });

  it('enforces step rename refusal, step reordering, marked-step auto-placement, and exclusive-node cleanup on removeFlowTurn', () => {
    const store = useFlowGraphStore.getState();
    // Invalid & duplicate rename leave state untouched and return refusal string.
    expect(store.renameFlowTurn('turn_1', 'Bad/Name')).toContain("'/'");
    expect(store.renameFlowTurn('turn_1', '2 Review')).toContain('Two steps');
    expect(useFlowGraphStore.getState().flowUiMeta?.turns[0]?.title).toBe('1 Build');

    expect(store.renameFlowTurn('turn_1', '1 Implement')).toBeNull();
    expect(useFlowGraphStore.getState().flowUiMeta?.turns[0]?.title).toBe('1 Implement');

    // Add a 3rd step, mark turn_2 as per_card_loop, mark turn_3 as before -> auto-placed ahead of turn_2.
    const t3 = store.addFlowTurn('3 Prep');
    store.updateFlowStep('turn_2', { step_mode: 'per_card_loop' });
    store.updateFlowStep(t3.id, { segment: 'before' });
    const orderedIds = [...(useFlowGraphStore.getState().flowUiMeta?.turns ?? [])]
      .sort((a, b) => a.order_index - b.order_index)
      .map((t) => t.id);
    expect(orderedIds.indexOf(t3.id)).toBeLessThan(orderedIds.indexOf('turn_2'));

    // Removing turn_1 deletes its exclusive nodes (agent-a, agent-b) and incident edge while preserving Start/End.
    store.removeFlowTurn('turn_1');
    const afterRemove = useFlowGraphStore.getState();
    expect(afterRemove.flowUiMeta?.turns.some((t) => t.id === 'turn_1')).toBe(false);
    expect(afterRemove.nodes.map((n) => n.id)).toEqual(['node-start', 'node-end']);
    expect(afterRemove.edges).toEqual([]);
  });
});

describe('flowGraphStore undo/redo exact round-trip invariants', () => {
  it('restores exact prior and mutated graph state across every undoable mutation type', () => {
    const runRoundTrip = (label: string, mutate: () => void): void => {
      const before = captureSnapshot();
      mutate();
      const after = captureSnapshot();
      expect(after.graph, `${label}: mutation must change graph`).not.toEqual(before.graph);

      expect(useFlowGraphStore.getState().undoGraphMutation(), `${label}: undo`).toBe(true);
      const undone = captureSnapshot();
      expect(undone, `${label}: undo must restore exact graph and validation state`).toEqual(before);

      expect(useFlowGraphStore.getState().redoGraphMutation(), `${label}: redo`).toBe(true);
      const redone = captureSnapshot();
      expect(redone, `${label}: redo must restore exact mutated state`).toEqual(after);
    };

    runRoundTrip('addFlowTurn', () => {
      useFlowGraphStore.getState().addFlowTurn('3 Ship');
    });
    runRoundTrip('renameFlowTurn', () => {
      useFlowGraphStore.getState().renameFlowTurn('turn_1', '1 Craft');
    });
    runRoundTrip('moveFlowTurn', () => {
      useFlowGraphStore.getState().moveFlowTurn('turn_2', 0);
    });
    runRoundTrip('updateFlowStep', () => {
      useFlowGraphStore.getState().updateFlowStep('turn_1', { output_name: 'patch_v2', wait_for_me: true });
    });
    runRoundTrip('duplicateNode', () => {
      useFlowGraphStore.getState().duplicateNode('agent-a');
    });
    runRoundTrip('setNodeEnabled', () => {
      useFlowGraphStore.getState().setNodeEnabled('agent-a', false);
    });
    runRoundTrip('toggleNodeConsultPartner', () => {
      useFlowGraphStore.getState().toggleNodeConsultPartner('agent-a', 'Architect', 'agt_arch');
    });
    runRoundTrip('setSessionDefaults', () => {
      useFlowGraphStore.getState().setSessionDefaults({
        question_policy: 'when_unclear',
        max_questions_per_asking: 4,
      });
    });
    runRoundTrip('setFlowRepeat', () => {
      useFlowGraphStore.getState().setFlowRepeat({ mode: { kind: 'rounds', count: 3 }, delay_secs: 10 });
    });
    runRoundTrip('setFlowInterface', () => {
      useFlowGraphStore.getState().setFlowInterface({
        takes: [{ name: 'target_branch', field_type: 'text', required: true }],
        returns: [],
      });
    });
    runRoundTrip('addSubFlowNode', () => {
      useFlowGraphStore.getState().addSubFlowNode({ flow_id: 'flw_sub', name: 'Sub Flow' }, { x: 400, y: 400 }, 'turn_2');
    });
    runRoundTrip('setEdgesHandoffMode', () => {
      useFlowGraphStore.getState().setEdgesHandoffMode(['edge:agent-a.text->agent-b.prompt:Forward'], 'summary');
    });
    runRoundTrip('removeEdge', () => {
      useFlowGraphStore.getState().removeEdge('edge:agent-a.text->agent-b.prompt:Forward');
    });
    runRoundTrip('removeNode', () => {
      useFlowGraphStore.getState().removeNode('agent-b');
    });
  });

  it('property-checks multi-step undo/redo chains, redo truncation on new edits, and 15-step history cap', () => {
    for (let seed = 1; seed <= 12; seed += 1) {
      const rand = mulberry32(seed * 9973);
      useFlowGraphStore.getState().loadFlow(makeBaseFlow(), seed);

      const snapshots = [captureSnapshot()];
      const steps = 4 + Math.floor(rand() * 8); // 4..11 steps, strictly within 15-entry cap

      for (let i = 0; i < steps; i += 1) {
        const state = useFlowGraphStore.getState();
        const choice = Math.floor(rand() * 5);
        const beforeGraph = structuredClone(state.toFlowGraph());

        if (choice === 0) {
          state.addFlowTurn(`Step ${String(seed)}_${String(i)}`);
        } else if (choice === 1) {
          const agents = state.nodes.filter((n) => 'Agent' in n.kind);
          const pick = agents[Math.floor(rand() * agents.length)];
          if (pick !== undefined) {
            state.setNodeEnabled(pick.id, isFlowNodeDisabled(pick));
          }
        } else if (choice === 2) {
          const agents = state.nodes.filter((n) => 'Agent' in n.kind);
          const pick = agents[Math.floor(rand() * agents.length)];
          if (pick !== undefined) {
            state.duplicateNode(pick.id);
          }
        } else if (choice === 3) {
          state.setSessionDefaults({
            max_questions_per_asking: 1 + (i % 8),
          });
        } else {
          state.addSubFlowNode(
            { flow_id: `flw_sub_${String(i)}`, name: `Sub ${String(i)}` },
            { x: 200 + i * 40, y: 360 },
            'turn_2',
          );
        }

        const afterSnap = captureSnapshot();
        if (JSON.stringify(afterSnap.graph) !== JSON.stringify(beforeGraph)) {
          snapshots.push(afterSnap);
        }
      }

      // Undo all the way to initial snapshot; every step must match exactly.
      for (let idx = snapshots.length - 2; idx >= 0; idx -= 1) {
        expect(useFlowGraphStore.getState().undoGraphMutation(), `seed=${String(seed)} undo idx=${String(idx)}`).toBe(true);
        expect(captureSnapshot(), `seed=${String(seed)} undo match idx=${String(idx)}`).toEqual(snapshots[idx]);
      }
      expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(false);

      // Redo all the way forward; every step must match exactly.
      for (let idx = 1; idx < snapshots.length; idx += 1) {
        expect(useFlowGraphStore.getState().redoGraphMutation(), `seed=${String(seed)} redo idx=${String(idx)}`).toBe(true);
        expect(captureSnapshot(), `seed=${String(seed)} redo match idx=${String(idx)}`).toEqual(snapshots[idx]);
      }
      expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(false);

      // Undo once then apply a fresh edit -> redo stack MUST clear.
      if (snapshots.length >= 2) {
        expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
        expect(useFlowGraphStore.getState().redoStack.length).toBe(1);
        useFlowGraphStore.getState().addFlowTurn(`Branch ${String(seed)}`);
        expect(useFlowGraphStore.getState().redoStack).toEqual([]);
        expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(false);
      }
    }

    // Undo stack cap: 20 undoable mutations keep at most 15 snapshots.
    useFlowGraphStore.getState().loadFlow(createBlankTurnAwareFlow(), 1);
    for (let i = 1; i <= 20; i += 1) {
      useFlowGraphStore.getState().addFlowTurn(`Capped ${String(i)}`);
    }
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(15);

    // loadFlow resets undoStack, redoStack, isDirty, selectedNodeId, and records revision.
    useFlowGraphStore.getState().loadFlow(makeBaseFlow(), 7);
    const loaded = useFlowGraphStore.getState();
    expect(loaded.undoStack).toEqual([]);
    expect(loaded.redoStack).toEqual([]);
    expect(loaded.isDirty).toBe(false);
    expect(loaded.selectedNodeId).toBeNull();
    expect(loaded.loadedRevision).toBe(7);
    expect(loaded.revisionsByFlowId['flw_store_char']).toBe(7);
  });
});
