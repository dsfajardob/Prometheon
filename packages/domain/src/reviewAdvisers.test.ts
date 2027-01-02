import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowNodeTurnTask,
  FlowTurnDef,
  NodeKind,
  OutputKind,
} from '@prometheon/contracts';
import { createFlowApiClient, FlowApiError } from './apiClient';
import { turnRoundFlowEngine } from './flowEngineClass';
import { useFlowGraphStore } from './flowGraphStore';
import { mayCarryStopsYolo, stripInvalidStopsYolo } from './reviewAdvisers';
import { formatValidationError } from './validation';

function makeStep(
  id: string,
  opts: {
    readonly mode?: 'per_card_loop' | 'standard' | undefined;
    readonly gate?: 'approve_card' | 'approve_output' | undefined;
    readonly out?: OutputKind | undefined;
  } = {},
): FlowTurnDef {
  return {
    id,
    order_index: 1,
    title: id,
    description: '',
    ...(opts.mode !== undefined ? { step_mode: opts.mode } : {}),
    ...(opts.gate !== undefined ? { gate: { kind: opts.gate } } : {}),
    ...(opts.out !== undefined ? { output_kind: opts.out } : {}),
  };
}

function makeAgent(
  id: string,
  turnId: string | null,
  opts: {
    readonly out?: OutputKind | null | undefined;
    readonly enabled?: boolean | undefined;
    readonly overrideEnabled?: boolean | undefined;
    readonly stopsYolo?: boolean | undefined;
    readonly turnTasks?: readonly FlowNodeTurnTask[] | undefined;
  } = {},
): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: 'agt_reviewer',
      overrides:
        opts.overrideEnabled !== undefined
          ? { enabled: opts.overrideEnabled }
          : null,
      output_globs: [],
      required_output: opts.out ?? null,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: turnId,
      ...(opts.enabled !== undefined ? { enabled: opts.enabled } : {}),
      ...(opts.stopsYolo !== undefined ? { stops_yolo: opts.stopsYolo } : {}),
      ...(opts.turnTasks !== undefined
        ? { turn_tasks: [...opts.turnTasks] }
        : {}),
    },
  };
}

function makeCodeVerdict(id: string, turnId: string): FlowNode {
  const kind: NodeKind = {
    Code: {
      language: 'Python',
      script: '',
      output_kind: 'Verdict',
      writes_code: false,
      timeout_secs: 30,
      env_names: [],
      reviewed: true,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: turnId },
  };
}

function makeLoop(id: string, turnId: string): FlowNode {
  const kind: NodeKind = {
    LoopController: {
      policy: {
        max_iterations: 3,
        break_on_quota_warning: false,
        until_data: [],
      },
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: turnId },
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  useFlowGraphStore.getState().loadFlow({ id: 'flw_reset', name: '', description: '', nodes: [], edges: [] });
});

describe('mayCarryStopsYolo (mirrors crates/flow-engine/src/session_engine/advice.rs)', () => {
  const turns: readonly FlowTurnDef[] = [
    makeStep('s_gate', { mode: 'per_card_loop', gate: 'approve_card', out: 'Verdict' }),
    makeStep('s_gate_text', { mode: 'per_card_loop', gate: 'approve_card', out: 'Text' }),
    makeStep('s_plain', { mode: 'per_card_loop', out: 'Verdict' }),
    makeStep('s_whole', { gate: 'approve_card', out: 'Verdict' }),
  ];

  const loopNode = makeLoop('loop_1', 's_gate');
  const checker = makeAgent('a_checker', 's_gate', { out: 'Verdict' });
  const loopBack: FlowEdge = {
    id: 'e_loopback',
    source_node: checker.id,
    source_port: 'text',
    target_node: loopNode.id,
    target_port: 'feedback',
    kind: 'LoopBack',
  };

  const cases: readonly (readonly [string, FlowNode, boolean])[] = [
    ['verdict agent in gated per-card step', makeAgent('a_default', 's_gate', { out: 'Verdict' }), true],
    ['verdict agent with stops_yolo=false', makeAgent('a_soft', 's_gate', { out: 'Verdict', stopsYolo: false }), true],
    ['agent inheriting Verdict from step (null required_output)', makeAgent('a_inherits', 's_gate', { out: null }), true],
    ['agent inheriting Verdict from step (Any required_output)', makeAgent('a_any', 's_gate', { out: 'Any' }), true],
    ['agent with Verdict via turn_tasks in Text step', makeAgent('a_task_v', 's_gate_text', { out: 'Text', turnTasks: [{ turn_id: 's_gate_text', output_kind: 'Verdict' }] }), true],
    ['agent whose turn_task overrides Verdict to Text', makeAgent('a_task_t', 's_gate', { out: 'Verdict', turnTasks: [{ turn_id: 's_gate', output_kind: 'Text' }] }), false],
    ['Text agent in gated per-card step', makeAgent('a_text', 's_gate', { out: 'Text' }), false],
    ['disabled adviser via ui_meta.enabled=false still allowed', makeAgent('a_off', 's_gate', { out: 'Verdict', enabled: false }), true],
    ['disabled adviser via overrides.enabled=false still allowed', makeAgent('a_ov_off', 's_gate', { out: 'Verdict', overrideEnabled: false }), true],
    ['Code node with Verdict output refused', makeCodeVerdict('c_verdict', 's_gate'), false],
    ['verdict agent in per-card step without gate', makeAgent('a_plain', 's_plain', { out: 'Verdict' }), false],
    ['verdict agent in non-per-card step with gate', makeAgent('a_whole', 's_whole', { out: 'Verdict' }), false],
    ['verdict agent referencing missing step', makeAgent('a_missing', 's_missing', { out: 'Verdict' }), false],
    ['verdict agent with no step', makeAgent('a_none', null, { out: 'Verdict' }), false],
    ['checker of the step loop is not an adviser', checker, false],
  ];

  it.each(cases)('%s -> %s', (_label, node, want) => {
    const nodes = node.id === checker.id ? [loopNode, checker] : [loopNode, checker, node];
    const graph: FlowGraph = {
      id: 'flw_advice',
      name: 'Advice',
      description: '',
      nodes,
      edges: [loopBack],
      ui_meta: { turns: [...turns], is_template: false },
    };
    expect(mayCarryStopsYolo(graph, node)).toBe(want);
  });
});

describe('flowGraphStore.setNodeStopsYolo, save/reload persistence, and InvalidStopsYolo handling', () => {
  it('writes stops_yolo on an adviser, ignores non-advisers, supports undo/redo, and survives save/reload', async () => {
    const start: FlowNode = {
      id: 'start',
      label: 'Start',
      position: { x: 0, y: 0 },
      kind: { Start: {} },
      ...createDefaultPortsForKind({ Start: {} }),
    };
    const adviser = makeAgent('adviser_1', 's_gate', { out: 'Verdict' });
    const plain = makeAgent('plain_1', 's_gate', { out: 'Text' });
    const graph: FlowGraph = {
      id: 'flw_store',
      name: 'Store test',
      description: '',
      nodes: [start, adviser, plain],
      edges: [],
      ui_meta: {
        turns: [makeStep('s_gate', { mode: 'per_card_loop', gate: 'approve_card', out: 'Verdict' })],
        is_template: false,
      },
    };

    const store = useFlowGraphStore.getState();
    store.loadFlow(graph);

    // Non-adviser is ignored.
    store.setNodeStopsYolo('plain_1', false);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'plain_1')?.ui_meta?.stops_yolo).toBeUndefined();

    // Adviser updates and supports undo/redo.
    store.setNodeStopsYolo('adviser_1', false);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adviser_1')?.ui_meta?.stops_yolo).toBe(false);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adviser_1')?.ui_meta?.stops_yolo).toBeUndefined();

    expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adviser_1')?.ui_meta?.stops_yolo).toBe(false);

    // Survives config-file save/reload roundtrip.
    const saved = useFlowGraphStore.getState().toFlowGraph();
    const cfg = turnRoundFlowEngine.extractConfigFile(saved);
    const reloaded = turnRoundFlowEngine.compileConfigToGraph(cfg);
    expect(reloaded.nodes.find((n) => n.id === 'adviser_1')?.ui_meta?.stops_yolo).toBe(false);

    // Survives FlowApiClient save/get JSON parsing roundtrip.
    vi.stubGlobal(
      'fetch',
      vi.fn((_url: RequestInfo | URL, init?: RequestInit) => {
        const body: unknown = typeof init?.body === 'string' ? JSON.parse(init.body) : saved;
        return Promise.resolve(
          new Response(JSON.stringify(body), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          }),
        );
      }),
    );
    const client = createFlowApiClient('http://daemon');
    const persisted = await client.saveFlow(saved);
    expect(persisted.nodes.find((n) => n.id === 'adviser_1')?.ui_meta?.stops_yolo).toBe(false);
  });

  it('formats InvalidStopsYolo in plain words and parses it from daemon validation errors', async () => {
    expect(formatValidationError({ InvalidStopsYolo: { node_id: 'plain_1' } })).toBe(
      'Only a review adviser can carry the Stops YOLO switch.',
    );

    vi.stubGlobal(
      'fetch',
      vi.fn(() =>
        Promise.resolve(
          new Response(
            JSON.stringify({
              code: 'validation_failed',
              message: 'Flow invalid',
              validation_errors: [{ InvalidStopsYolo: { node_id: 'plain_1' } }],
            }),
            { status: 422, headers: { 'Content-Type': 'application/json' } },
          ),
        ),
      ),
    );
    const client = createFlowApiClient('http://daemon');
    const minimal: FlowGraph = {
      id: 'flw_err',
      name: 'Err',
      description: '',
      nodes: [],
      edges: [],
    };
    await expect(client.saveFlow(minimal)).rejects.toSatisfy((err: unknown) => {
      return (
        err instanceof FlowApiError &&
        err.validationErrors.length === 1 &&
        'InvalidStopsYolo' in (err.validationErrors[0] ?? {}) &&
        err.validationErrors[0]?.InvalidStopsYolo?.node_id === 'plain_1'
      );
    });
  });
});

describe('stripInvalidStopsYolo and flowGraphStore shape edits (ADVICE-05)', () => {
  function makeBaseGraph(): FlowGraph {
    return {
      id: 'flw_strip',
      name: 'Strip test',
      description: '',
      nodes: [
        { id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, ...createDefaultPortsForKind({ Start: {} }) },
        makeLoop('loop_1', 's_gate'),
        makeAgent('adv_explicit', 's_gate', { out: 'Verdict', stopsYolo: false }),
        makeAgent('adv_inherit', 's_gate', { out: null, stopsYolo: false }),
        makeAgent('adv_off', 's_gate', { out: 'Verdict', enabled: false, stopsYolo: false }),
      ],
      edges: [],
      ui_meta: {
        turns: [
          makeStep('s_gate', { mode: 'per_card_loop', gate: 'approve_card', out: 'Verdict' }),
          makeStep('s_plain', { mode: 'per_card_loop', out: 'Verdict' }),
        ],
        is_template: false,
      },
    };
  }

  const hasStopsYolo = (node: FlowNode | undefined): boolean =>
    node?.ui_meta != null && Object.hasOwn(node.ui_meta, 'stops_yolo');

  it('stripInvalidStopsYolo drops stale switches while keeping qualifying active and disabled advisers', () => {
    const base = makeBaseGraph();
    expect(stripInvalidStopsYolo(base)).toBe(base);

    const staleGraph: FlowGraph = {
      ...base,
      nodes: [
        ...base.nodes,
        makeAgent('stale_step', 's_plain', { out: 'Verdict', stopsYolo: false }),
        makeAgent('stale_text', 's_gate', { out: 'Text', stopsYolo: true }),
        makeAgent('stale_checker', 's_gate', { out: 'Verdict', stopsYolo: false }),
      ],
      edges: [{ id: 'e_lb', source_node: 'stale_checker', source_port: 'text', target_node: 'loop_1', target_port: 'feedback', kind: 'LoopBack' }],
    };

    const cleaned = stripInvalidStopsYolo(staleGraph);
    for (const id of ['stale_step', 'stale_text', 'stale_checker']) {
      expect(hasStopsYolo(cleaned.nodes.find((n) => n.id === id)), id).toBe(false);
    }
    expect(cleaned.nodes.find((n) => n.id === 'adv_explicit')?.ui_meta?.stops_yolo).toBe(false);
    expect(cleaned.nodes.find((n) => n.id === 'adv_off')?.ui_meta?.stops_yolo).toBe(false);
  });

  const shapeExits: readonly (readonly [string, string, boolean, () => void])[] = [
    ['step loses card gate', 'adv_explicit', true, () => { useFlowGraphStore.getState().updateFlowStep('s_gate', { gate: null }); }],
    ['step leaves per-card mode', 'adv_explicit', true, () => { useFlowGraphStore.getState().updateFlowStep('s_gate', { step_mode: 'standard' }); }],
    ['node moves to another step (moveNodeInstanceToTurn)', 'adv_explicit', true, () => { useFlowGraphStore.getState().moveNodeInstanceToTurn('adv_explicit', 's_plain'); }],
    ['node moves to another step (assignNodeToTurn)', 'adv_explicit', false, () => { useFlowGraphStore.getState().assignNodeToTurn('adv_explicit', 's_plain'); }],
    ['node output changes away from Verdict', 'adv_explicit', false, () => {
      const cur = useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv_explicit');
      if (cur !== undefined && 'Agent' in cur.kind) {
        useFlowGraphStore.getState().updateNode({ ...cur, kind: { Agent: { ...cur.kind.Agent, required_output: 'Text' } } });
      }
    }],
    ['inherited step output changes away from Verdict', 'adv_inherit', true, () => { useFlowGraphStore.getState().updateFlowStep('s_gate', { output_kind: 'Text' }); }],
    ['node becomes loop checker (connectEdge)', 'adv_explicit', false, () => {
      expect(useFlowGraphStore.getState().connectEdge({ sourceNode: 'adv_explicit', sourcePort: 'text', targetNode: 'loop_1', targetPort: 'feedback', kind: 'LoopBack' }).ok).toBe(true);
    }],
    ['node becomes loop checker (updateEdgeModeAndInteraction)', 'adv_explicit', false, () => {
      expect(useFlowGraphStore.getState().connectEdge({ sourceNode: 'adv_explicit', sourcePort: 'text', targetNode: 'loop_1', targetPort: 'feedback', kind: 'Forward' }).ok).toBe(true);
      const edgeId = useFlowGraphStore.getState().edges[0]?.id ?? '';
      expect(useFlowGraphStore.getState().updateEdgeModeAndInteraction(edgeId, 'LoopBack').ok).toBe(true);
    }],
  ];

  it.each(shapeExits)(
    'drops stops_yolo in the same edit when %s (undoable=%s)',
    (_label, nodeId, undoable, mutate) => {
      useFlowGraphStore.getState().loadFlow(makeBaseGraph());
      const undoLenBefore = useFlowGraphStore.getState().undoStack.length;
      mutate();
      expect(hasStopsYolo(useFlowGraphStore.getState().nodes.find((n) => n.id === nodeId))).toBe(false);

      if (undoable) {
        expect(useFlowGraphStore.getState().undoStack.length).toBe(undoLenBefore + 1);
        expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
        const restored = useFlowGraphStore.getState().nodes.find((n) => n.id === nodeId);
        expect(restored?.ui_meta?.stops_yolo).toBe(false);
        expect(restored !== undefined && mayCarryStopsYolo(useFlowGraphStore.getState().toFlowGraph(), restored)).toBe(true);
      } else {
        expect(useFlowGraphStore.getState().undoStack.length).toBe(undoLenBefore);
      }
    },
  );

  it('updateNode called three times leaves the undo stack as it was', () => {
    useFlowGraphStore.getState().loadFlow(makeBaseGraph());
    const undoLenBefore = useFlowGraphStore.getState().undoStack.length;
    for (const label of ['Pass 1', 'Pass 2', 'Pass 3']) {
      const cur = useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv_explicit');
      if (cur !== undefined) {
        useFlowGraphStore.getState().updateNode({ ...cur, label });
      }
    }
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv_explicit')?.label).toBe('Pass 3');
    expect(useFlowGraphStore.getState().undoStack.length).toBe(undoLenBefore);
  });

  it('keeps stops_yolo on disabled or qualifying advisers, and strips stale switches when saving a loaded flow', () => {
    const base = makeBaseGraph();
    const loadedWithStale: FlowGraph = {
      ...base,
      nodes: [...base.nodes, makeAgent('stale_loaded', 's_plain', { out: 'Verdict', stopsYolo: false })],
    };

    const store = useFlowGraphStore.getState();
    store.loadFlow(loadedWithStale);

    // Saving immediately after loading a flow with a stale switch drops only the stale one.
    const savedUnedited = useFlowGraphStore.getState().toFlowGraph();
    expect(hasStopsYolo(savedUnedited.nodes.find((n) => n.id === 'stale_loaded'))).toBe(false);
    const cfgUnedited = turnRoundFlowEngine.extractConfigFile(savedUnedited);
    const staleCfg = cfgUnedited.agents.find((a) => a.node_id === 'stale_loaded');
    expect(staleCfg !== undefined && Object.hasOwn(staleCfg, 'stops_yolo')).toBe(false);
    expect(cfgUnedited.agents.find((a) => a.node_id === 'adv_explicit')?.stops_yolo).toBe(false);
    expect(cfgUnedited.agents.find((a) => a.node_id === 'adv_off')?.stops_yolo).toBe(false);

    // Switching off an adviser or renaming its step keeps stops_yolo.
    store.setNodeEnabled('adv_explicit', false);
    store.updateFlowStep('s_gate', { title: 'Review Gate' });
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv_explicit')?.ui_meta?.stops_yolo).toBe(false);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'adv_off')?.ui_meta?.stops_yolo).toBe(false);
  });
});
