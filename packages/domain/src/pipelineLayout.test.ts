import { beforeEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  NodeId,
  NodeKind,
  NodePosition,
  StepId,
} from '@prometheon/contracts';
import { createBlankTurnAwareFlow } from './flowTemplatesLibrary';
import { useFlowGraphStore } from './flowGraphStore';
import { detectLoopExecutionGroups } from './loopGroups';
import { projectPipelineLayout } from './pipelineLayout';

function makeTurn(orderIndex: number, id: StepId, title: string): FlowTurnDef {
  return {
    id,
    order_index: orderIndex,
    title,
    description: `${title} step`,
    output_name: id,
    output_kind: 'Text',
    conversation_turns: null,
  };
}

function makeNode(
  id: NodeId,
  label: string,
  kind: NodeKind,
  position: NodePosition,
  uiMeta?: FlowNode['ui_meta'],
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position,
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ...(uiMeta !== undefined ? { ui_meta: uiMeta } : {}),
  };
}

function makeAgent(
  id: NodeId,
  label: string,
  turnId: StepId | null,
  position: NodePosition = { x: 100, y: 100 },
  extraMeta?: Partial<NonNullable<FlowNode['ui_meta']>>,
): FlowNode {
  return makeNode(
    id,
    label,
    { Agent: { agent_id: `profile-${id}`, overrides: null, output_globs: [], required_output: null } },
    position,
    {
      turn_id: turnId,
      parent_loop_id: null,
      loop_member_ids: null,
      ...(extraMeta ?? {}),
    },
  );
}

function makeRouter(
  id: NodeId,
  label: string,
  turnId: StepId | null,
  position: NodePosition = { x: 200, y: 100 },
): FlowNode {
  return makeNode(
    id,
    label,
    { Router: { route_field: 'verdict', routes: [] } },
    position,
    { turn_id: turnId, gate_role: 'AutoDecision', parent_loop_id: null },
  );
}

interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

function rectsOverlap(a: Rect, b: Rect): boolean {
  return !(
    a.x + a.width <= b.x ||
    b.x + b.width <= a.x ||
    a.y + a.height <= b.y ||
    b.y + b.height <= a.y
  );
}

describe('projectPipelineLayout', () => {
  it('projects multi-turn turn_tasks into distinct per-turn instances and detects unassigned orphans', () => {
    const turns: FlowTurnDef[] = [
      makeTurn(1, 'turn-spec', '1 Spec'),
      makeTurn(2, 'turn-build', '2 Build'),
      makeTurn(3, 'turn-review', '3 Review'),
    ];
    const startNode = makeNode('node-start', 'Start', { Start: {} }, { x: 0, y: 0 });
    const entryInput = makeNode(
      'input-repo',
      'Workspace',
      { Input: { value: { Workspace: { repo_root: '.', commit_sha: 'HEAD', hidden_ref: 'HEAD', diff_asset: null } } } },
      { x: 0, y: 120 },
      { turn_id: null, input_media_kind: 'Workspace' },
    );
    const endNode = makeNode('node-end', 'End', { End: {} }, { x: 900, y: 0 });
    const multiTurnAgent = makeAgent('agent-architect', 'Architect', 'turn-spec', { x: 200, y: 100 }, {
      turn_tasks: [
        { turn_id: 'turn-spec', task_prompt: 'Write architecture spec', output_kind: 'Text' },
        { turn_id: 'turn-review', task_prompt: 'Audit diff against spec', output_kind: 'Verdict', position: { x: 48, y: 72 } },
      ],
    });
    const buildAgent = makeAgent('agent-builder', 'Builder', 'turn-build', { x: 400, y: 100 });
    const orphanAgent = makeAgent('agent-orphan', 'Orphan Helper', null, { x: 600, y: 400 });

    const graph: FlowGraph = {
      id: 'flow-multi',
      name: 'Multi-Turn Flow',
      description: 'Test multi-turn projection',
      nodes: [startNode, entryInput, multiTurnAgent, buildAgent, orphanAgent, endNode],
      edges: [],
      ui_meta: { turns, is_template: false },
    };

    const projection = projectPipelineLayout(graph, { wrapWidth: 1440 });

    // Start, Entry Input, End keep single projections
    expect(projection.instancesByLogicalNodeId.get('node-start')).toHaveLength(1);
    expect(projection.instancesByLogicalNodeId.get('input-repo')).toHaveLength(1);
    expect(projection.instancesByLogicalNodeId.get('node-end')).toHaveLength(1);

    // Multi-turn node projects 2 distinct instances with siblingTurnIds & overrides
    const archInstances = projection.instancesByLogicalNodeId.get('agent-architect') ?? [];
    expect(archInstances).toHaveLength(2);

    const specInst = projection.instancesById.get('agent-architect');
    const reviewInst = projection.instancesById.get('agent-architect::turn::turn-review');
    expect(specInst).toBeDefined();
    expect(reviewInst).toBeDefined();
    expect(specInst?.logicalNodeId).toBe('agent-architect');
    expect(specInst?.isPrimary).toBe(true);
    expect(specInst?.turnId).toBe('turn-spec');
    expect(specInst?.siblingTurnIds).toEqual(['turn-review']);
    expect(specInst?.taskOverride).toBe('Write architecture spec');
    expect(specInst?.outputKindOverride).toBe('Text');

    expect(reviewInst?.logicalNodeId).toBe('agent-architect');
    expect(reviewInst?.isPrimary).toBe(false);
    expect(reviewInst?.turnId).toBe('turn-review');
    expect(reviewInst?.siblingTurnIds).toEqual(['turn-spec']);
    expect(reviewInst?.taskOverride).toBe('Audit diff against spec');
    expect(reviewInst?.outputKindOverride).toBe('Verdict');
    expect(reviewInst?.relativePosition).toEqual({ x: 48, y: 72 });

    // Orphan node appears in unassigned strip without polluting Start/Input anchors
    expect(projection.unassignedNodeIds).toEqual(['agent-orphan']);
    expect(projection.unassignedStripBox).not.toBeNull();
    expect(projection.unassignedStripBox?.nodeIds).toEqual(['agent-orphan']);
    expect(projection.instancesById.get('agent-orphan')?.role).toBe('unassigned');
  });

  it('wraps turn boxes across 960px, 1440px, and 2200px wrapWidths with zero bounding-box overlap', () => {
    const turns: FlowTurnDef[] = [
      makeTurn(1, 't1', '1 Spec'),
      makeTurn(2, 't2', '2 Plan'),
      makeTurn(3, 't3', '3 Code'),
      makeTurn(4, 't4', '4 QA'),
      makeTurn(5, 't5', '5 Ship'),
    ];
    const nodes: FlowNode[] = [
      makeNode('start', 'Start', { Start: {} }, { x: 0, y: 0 }),
      makeNode(
        'in-ws',
        'Workspace',
        { Input: { value: { Workspace: { repo_root: '.', commit_sha: 'HEAD', hidden_ref: 'HEAD', diff_asset: null } } } },
        { x: 0, y: 80 },
        { turn_id: null, input_media_kind: 'Workspace' },
      ),
      ...turns.map((t, idx) => makeAgent(`agent-${t.id}`, `Agent ${String(idx + 1)}`, t.id, { x: idx * 240, y: 100 })),
      makeAgent('orphan-1', 'Orphan', null),
      makeNode('end', 'End', { End: {} }, { x: 1600, y: 100 }),
    ];
    const graph: FlowGraph = {
      id: 'flow-wrap',
      name: 'Wrap Test',
      description: 'Responsive wrap test',
      nodes,
      edges: [],
      ui_meta: { turns, is_template: false },
    };

    const narrow = projectPipelineLayout(graph, { wrapWidth: 960 });
    const baseline = projectPipelineLayout(graph, { wrapWidth: 1440 });
    const wide = projectPipelineLayout(graph, { wrapWidth: 2200 });

    // Narrow viewport wraps into more rows than wide viewport
    const narrowMaxRow = Math.max(...narrow.turnBoxes.map((b) => b.rowIndex));
    const wideMaxRow = Math.max(...wide.turnBoxes.map((b) => b.rowIndex));
    expect(narrowMaxRow).toBeGreaterThan(wideMaxRow);
    expect(wideMaxRow).toBe(0);

    for (const projection of [narrow, baseline, wide]) {
      expect(projection.turnBoxes).toHaveLength(5);
      for (let i = 0; i < projection.turnBoxes.length; i += 1) {
        const a = projection.turnBoxes[i];
        if (a === undefined) continue;
        for (let j = i + 1; j < projection.turnBoxes.length; j += 1) {
          const b = projection.turnBoxes[j];
          if (b === undefined) continue;
          expect(rectsOverlap(a, b)).toBe(false);
        }
        // Must not overlap unassigned strip or entry/end anchors
        if (projection.unassignedStripBox !== null) {
          expect(rectsOverlap(a, projection.unassignedStripBox)).toBe(false);
        }
        for (const inst of projection.instances) {
          if (inst.role === 'anchor' || inst.role === 'entry_input') {
            expect(rectsOverlap(a, { x: inst.position.x, y: inst.position.y, width: inst.width, height: inst.height })).toBe(false);
          }
        }
      }
    }
  });
});

describe('flowGraphStore multi-turn, loop grouping, and undo/redo history', () => {
  beforeEach(() => {
    const base = createBlankTurnAwareFlow();
    const t1 = makeTurn(1, 'turn-1', '1 Build');
    const t2 = makeTurn(2, 'turn-2', '2 Review');
    const a1 = makeAgent('agent-a', 'Builder', 'turn-1', { x: 320, y: 140 });
    const r1 = makeRouter('router-b', 'Gate', 'turn-1', { x: 580, y: 140 });
    const a2 = makeAgent('agent-c', 'Reviewer', 'turn-2', { x: 840, y: 140 }, {
      turn_tasks: [
        { turn_id: 'turn-1', task_prompt: 'Prep context' },
        { turn_id: 'turn-2', task_prompt: 'Final review' },
      ],
    });
    const start = makeNode('start', 'Start', { Start: {} }, { x: 40, y: 140 });
    const end = makeNode('end', 'End', { End: {} }, { x: 1120, y: 140 });

    useFlowGraphStore.getState().loadFlow({
      ...base,
      id: 'flow-store-test',
      name: 'Store Test',
      nodes: [start, a1, r1, a2, end],
      edges: [],
      ui_meta: { turns: [t1, t2], is_template: false },
    });
  });

  it('groupSelectionAsLoop validates same turn_id, creates LoopController, and updates detectLoopExecutionGroups', () => {
    const store = useFlowGraphStore.getState();

    // Cross-turn selection is rejected
    expect(store.groupSelectionAsLoop(['agent-a', 'agent-c'])).toBeNull();
    // Anchor-only selection is rejected
    expect(store.groupSelectionAsLoop(['start', 'end'])).toBeNull();

    // Eligible Agent + Router in the same turn succeed
    const loopId = store.groupSelectionAsLoop(['agent-a', 'router-b'], 'Build Loop');
    expect(loopId).not.toBeNull();
    if (loopId === null) return;

    const after = useFlowGraphStore.getState();
    const loopNode = after.nodes.find((n) => n.id === loopId);
    expect(loopNode).toBeDefined();
    expect(loopNode && 'LoopController' in loopNode.kind ? loopNode.kind.LoopController.policy.max_iterations : 0).toBe(3);
    expect(loopNode?.ui_meta?.turn_id).toBe('turn-1');
    expect(loopNode?.ui_meta?.loop_member_ids).toEqual(['agent-a', 'router-b']);
    expect(after.nodes.find((n) => n.id === 'agent-a')?.ui_meta?.parent_loop_id).toBe(loopId);
    expect(after.nodes.find((n) => n.id === 'router-b')?.ui_meta?.parent_loop_id).toBe(loopId);

    const groups = detectLoopExecutionGroups(after.nodes, after.edges);
    const createdGroup = groups.find((g) => g.loopNodeId === loopId);
    expect(createdGroup?.memberNodeIds).toEqual(['agent-a', 'router-b']);
  });

  it('moveNodeInstanceToTurn detaches parent_loop_id when moving out of loop turn and setNodeLoopMembership aligns turn_id', () => {
    const store = useFlowGraphStore.getState();
    const loopId = store.groupSelectionAsLoop(['agent-a', 'router-b'], 'Build Loop');
    expect(loopId).not.toBeNull();
    if (loopId === null) return;

    // Move agent-a out of turn-1 into turn-2 -> automatically detaches from loop
    useFlowGraphStore.getState().moveNodeInstanceToTurn('agent-a', 'turn-2', 'turn-1', { x: 400, y: 200 });
    let state = useFlowGraphStore.getState();
    const movedA = state.nodes.find((n) => n.id === 'agent-a');
    expect(movedA?.ui_meta?.turn_id).toBe('turn-2');
    expect(movedA?.ui_meta?.parent_loop_id).toBeNull();
    expect(state.nodes.find((n) => n.id === loopId)?.ui_meta?.loop_member_ids).toEqual(['router-b']);

    // Re-attach agent-a to loopId -> aligns turn_id back to turn-1 and adds to loop_member_ids
    useFlowGraphStore.getState().setNodeLoopMembership('agent-a', loopId);
    state = useFlowGraphStore.getState();
    expect(state.nodes.find((n) => n.id === 'agent-a')?.ui_meta?.turn_id).toBe('turn-1');
    expect(state.nodes.find((n) => n.id === 'agent-a')?.ui_meta?.parent_loop_id).toBe(loopId);
    expect(state.nodes.find((n) => n.id === loopId)?.ui_meta?.loop_member_ids).toEqual(['router-b', 'agent-a']);

    // Move multi-turn instance of agent-c out of turn-1 (remove from turn-1)
    useFlowGraphStore.getState().moveNodeInstanceToTurn('agent-c', null, 'turn-1');
    state = useFlowGraphStore.getState();
    const updatedC = state.nodes.find((n) => n.id === 'agent-c');
    expect(updatedC?.ui_meta?.turn_id).toBe('turn-2');
    expect(updatedC?.ui_meta?.turn_tasks?.map((t) => t.turn_id)).toEqual(['turn-2']);
  });

  it('undoGraphMutation and redoGraphMutation round-trip accurately and clear redoStack on new forward edit', () => {
    const store = useFlowGraphStore.getState();
    expect(store.redoGraphMutation()).toBe(false);

    const loopId = store.groupSelectionAsLoop(['agent-a'], 'Solo Loop');
    expect(loopId).not.toBeNull();
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);
    expect(useFlowGraphStore.getState().redoStack).toHaveLength(0);

    // Move agent-a to turn-2
    useFlowGraphStore.getState().moveNodeInstanceToTurn('agent-a', 'turn-2');
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(2);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-a')?.ui_meta?.turn_id).toBe('turn-2');

    // Undo move -> restores loop membership in turn-1, populates redoStack
    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().redoStack).toHaveLength(1);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-a')?.ui_meta?.turn_id).toBe('turn-1');
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-a')?.ui_meta?.parent_loop_id).toBe(loopId);

    // Redo move -> moves back to turn-2 and detaches loop again
    expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().redoStack).toHaveLength(0);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-a')?.ui_meta?.turn_id).toBe('turn-2');
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-a')?.ui_meta?.parent_loop_id).toBeNull();

    // Undo once more, then apply a new forward mutation -> redoStack must clear!
    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().redoStack).toHaveLength(1);
    useFlowGraphStore.getState().setNodeLoopMembership('agent-a', null);
    expect(useFlowGraphStore.getState().redoStack).toHaveLength(0);
    expect(useFlowGraphStore.getState().redoGraphMutation()).toBe(false);
  });
});
