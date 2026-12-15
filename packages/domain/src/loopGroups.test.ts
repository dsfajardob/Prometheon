import { beforeEach, describe, expect, it } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowGraph,
  FlowNode,
  NodeId,
  NodeKind,
  NodePosition,
} from '@prometheon/contracts';
import {
  TURN_GROUP_PAD_BOTTOM,
  TURN_GROUP_PAD_TOP,
  TURN_GROUP_PAD_X,
  turnRoundFlowEngine,
} from './flowEngineClass';
import { useFlowGraphStore } from './flowGraphStore';
import {
  detectLoopExecutionGroups,
  ESTIMATED_NODE_CARD_HEIGHT,
  ESTIMATED_NODE_CARD_WIDTH,
  getLoopParentMap,
  LOOP_PACKAGE_HEADER_HEIGHT,
  LOOP_PACKAGE_MIN_HEIGHT,
  LOOP_PACKAGE_MIN_WIDTH,
  LOOP_PACKAGE_PADDING_BOTTOM,
  LOOP_PACKAGE_PADDING_X,
  LOOP_PACKAGE_ROUTER_LANE_WIDTH,
} from './loopGroups';
import { findBuiltInFlowGraphTemplate } from './flowTemplatesLibrary';
import { validateFlowGraph } from './validation';

function makeNode(
  id: NodeId,
  label: string,
  position: NodePosition,
  kind: NodeKind,
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position,
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

function makeHarnessNode(
  id: NodeId,
  label: string,
  position: NodePosition = { x: 0, y: 0 },
): FlowNode {
  return makeNode(id, label, position, {
    Harness: {
      cli_bin: 'fake-harness',
      args_template: [],
      prompt_template: `Execute ${label}`,
      output_globs: [],
    },
  });
}

function makeLoopControllerNode(
  id: NodeId,
  label: string,
  position: NodePosition = { x: 200, y: 120 },
): FlowNode {
  return makeNode(id, label, position, {
    LoopController: {
      policy: {
        max_iterations: 4,
        max_duration_ms: 60_000,
        max_loop_tokens: 20_000,
        max_run_tokens: null,
        break_on_quota_warning: true,
        until_data: [],
      },
    },
  });
}

describe('detectLoopExecutionGroups & getLoopParentMap', () => {
  it('detects Iterative Harness inside Loop Controller in createBoundedLoopFlow and excludes Input and Exit Summary', () => {
    const flow = findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/repo');
    expect(validateFlowGraph(flow)).toEqual([]);

    const groups = detectLoopExecutionGroups(flow.nodes, flow.edges);
    expect(groups.length).toBe(1);

    const group = groups[0];
    expect(group).toBeDefined();
    if (group === undefined) {
      return;
    }

    expect(group.loopNodeId).toBe('loop-controller');
    expect(group.memberNodeIds).toEqual(['harness-loop-body']);
    expect(group.internalEdgeIds).toEqual([
      'edge-loop-continue',
      'edge-loop-feedback',
    ]);

    // Loop Controller sits at (472, 120), Iterative Worker at (612, 184).
    expect(group.bounds).toEqual({
      x: 472,
      y: 120,
      width: 380,
      height: 184 + ESTIMATED_NODE_CARD_HEIGHT + LOOP_PACKAGE_PADDING_BOTTOM - 120,
    });

    const inputNode = flow.nodes.find((node) => node.id === 'input-workspace');
    const harnessNode = flow.nodes.find(
      (node) => node.id === 'harness-loop-body',
    );
    const exitNode = flow.nodes.find((node) => node.id === 'harness-exit');
    expect(inputNode).toBeDefined();
    expect(harnessNode).toBeDefined();
    expect(exitNode).toBeDefined();

    if (
      inputNode !== undefined &&
      harnessNode !== undefined &&
      exitNode !== undefined
    ) {
      // Packaged harness sits inside package bounds with router lane and header clearance
      expect(harnessNode.position.x).toBeGreaterThanOrEqual(
        group.bounds.x + LOOP_PACKAGE_ROUTER_LANE_WIDTH,
      );
      expect(harnessNode.position.y).toBeGreaterThanOrEqual(
        group.bounds.y + LOOP_PACKAGE_HEADER_HEIGHT,
      );
      expect(harnessNode.position.x + ESTIMATED_NODE_CARD_WIDTH).toBeLessThanOrEqual(
        group.bounds.x + group.bounds.width,
      );
      expect(harnessNode.position.y + ESTIMATED_NODE_CARD_HEIGHT).toBeLessThanOrEqual(
        group.bounds.y + group.bounds.height,
      );

      // Workspace Input sits outside to the left; Exit Summary sits outside to the right
      expect(inputNode.position.x).toBeLessThan(group.bounds.x);
      expect(exitNode.position.x).toBeGreaterThan(
        group.bounds.x + group.bounds.width,
      );
    }

    const parentMap = getLoopParentMap(groups);
    expect(parentMap.get('harness-loop-body')).toEqual(group);
    expect(parentMap.get('input-workspace')).toBeUndefined();
    expect(parentMap.get('loop-controller')).toBeUndefined();
    expect(parentMap.get('harness-exit')).toBeUndefined();
  });

  it('returns minimum 380x176 bounds for an empty LoopController', () => {
    const emptyLoop = makeLoopControllerNode('loop-empty', 'Empty Loop', {
      x: 320,
      y: 160,
    });

    const groups = detectLoopExecutionGroups([emptyLoop], []);
    expect(groups).toEqual([
      {
        loopNodeId: 'loop-empty',
        memberNodeIds: [],
        internalEdgeIds: [],
        bounds: {
          x: 320,
          y: 160,
          width: LOOP_PACKAGE_MIN_WIDTH,
          height: LOOP_PACKAGE_MIN_HEIGHT,
        },
      },
    ]);
    expect(LOOP_PACKAGE_MIN_WIDTH).toBe(380);
    expect(LOOP_PACKAGE_MIN_HEIGHT).toBe(176);
  });

  it('fits Code Verification Loop inside its step frame and encloses every member card', () => {
    const flow = findBuiltInFlowGraphTemplate('tpl_code_qa_loop', '/tmp/repo');
    expect(validateFlowGraph(flow)).toEqual([]);

    const groups = detectLoopExecutionGroups(flow.nodes, flow.edges);
    const verifyLoop = groups.find((g) => g.loopNodeId === 'verify-loop');
    expect(verifyLoop).toBeDefined();
    if (verifyLoop === undefined) {
      return;
    }

    expect(verifyLoop.memberNodeIds).toEqual(['agent-backend-dev', 'agent-qa']);

    for (const memberId of verifyLoop.memberNodeIds) {
      const member = flow.nodes.find((node) => node.id === memberId);
      expect(member).toBeDefined();
      if (member === undefined) {
        continue;
      }
      expect(member.position.x).toBeGreaterThanOrEqual(
        verifyLoop.bounds.x + LOOP_PACKAGE_ROUTER_LANE_WIDTH,
      );
      expect(member.position.y).toBeGreaterThanOrEqual(
        verifyLoop.bounds.y + LOOP_PACKAGE_HEADER_HEIGHT,
      );
      expect(
        member.position.x + ESTIMATED_NODE_CARD_WIDTH + LOOP_PACKAGE_PADDING_X,
      ).toBeLessThanOrEqual(verifyLoop.bounds.x + verifyLoop.bounds.width);
      expect(
        member.position.y + ESTIMATED_NODE_CARD_HEIGHT + LOOP_PACKAGE_PADDING_BOTTOM,
      ).toBeLessThanOrEqual(verifyLoop.bounds.y + verifyLoop.bounds.height);
    }

    const stepFrames = turnRoundFlowEngine.computeTurnGroupContainers(flow);
    const verifyStep = stepFrames.find((step) => step.turn.id === 'turn_2_verify');
    expect(verifyStep).toBeDefined();
    if (verifyStep === undefined) {
      return;
    }

    expect(verifyLoop.bounds.x).toBeGreaterThanOrEqual(
      verifyStep.x + TURN_GROUP_PAD_X,
    );
    expect(verifyLoop.bounds.y).toBeGreaterThanOrEqual(
      verifyStep.y + TURN_GROUP_PAD_TOP,
    );
    expect(verifyLoop.bounds.x + verifyLoop.bounds.width).toBeLessThanOrEqual(
      verifyStep.x + verifyStep.width - TURN_GROUP_PAD_X,
    );
    expect(verifyLoop.bounds.y + verifyLoop.bounds.height).toBeLessThanOrEqual(
      verifyStep.y + verifyStep.height - TURN_GROUP_PAD_BOTTOM,
    );
  });

  it('handles multi-step chains inside a loop and expands bounds around all packaged steps', () => {
    const loopNode = makeLoopControllerNode('loop-chain', 'Chain Loop', {
      x: 300,
      y: 100,
    });
    const step1 = makeHarnessNode('step-1', 'Step 1', { x: 360, y: 240 });
    const step2 = makeHarnessNode('step-2', 'Step 2', { x: 740, y: 260 });
    const exitNode = makeHarnessNode('exit-step', 'Exit', { x: 1200, y: 240 });

    const edges: readonly FlowEdge[] = [
      {
        id: 'e-continue',
        source_node: loopNode.id,
        source_port: CANONICAL_PORTS.LOOP_CONTINUE,
        target_node: step1.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'e-chain',
        source_node: step1.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: step2.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
      },
      {
        id: 'e-loopback',
        source_node: step2.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        target_node: loopNode.id,
        target_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
      },
      {
        id: 'e-exit',
        source_node: loopNode.id,
        source_port: CANONICAL_PORTS.LOOP_EXIT,
        target_node: exitNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
    ];

    const groups = detectLoopExecutionGroups(
      [loopNode, step1, step2, exitNode],
      edges,
    );
    expect(groups.length).toBe(1);

    const group = groups[0];
    expect(group).toBeDefined();
    if (group === undefined) {
      return;
    }

    expect(group.memberNodeIds).toEqual(['step-1', 'step-2']);
    expect(group.internalEdgeIds).toEqual([
      'e-continue',
      'e-chain',
      'e-loopback',
    ]);

    const expectedX = Math.min(
      loopNode.position.x,
      step1.position.x - LOOP_PACKAGE_ROUTER_LANE_WIDTH,
    );
    const expectedY = 100;
    const expectedRight =
      step2.position.x + ESTIMATED_NODE_CARD_WIDTH + LOOP_PACKAGE_PADDING_X;
    const expectedBottom =
      step2.position.y + ESTIMATED_NODE_CARD_HEIGHT + LOOP_PACKAGE_PADDING_BOTTOM;

    expect(group.bounds).toEqual({
      x: expectedX,
      y: expectedY,
      width: expectedRight - expectedX,
      height: expectedBottom - expectedY,
    });
  });

  it('packages continue-reachable nodes while authoring before LoopBack is closed without trapping exit nodes', () => {
    const loopNode = makeLoopControllerNode('loop-draft', 'Draft Loop', {
      x: 200,
      y: 120,
    });
    const draftStep = makeHarnessNode('draft-step', 'Draft Step', {
      x: 260,
      y: 240,
    });
    const exitNode = makeHarnessNode('post-exit', 'Post Exit', {
      x: 780,
      y: 240,
    });

    const edges: readonly FlowEdge[] = [
      {
        id: 'e-draft-continue',
        source_node: loopNode.id,
        source_port: CANONICAL_PORTS.LOOP_CONTINUE,
        target_node: draftStep.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'e-draft-exit',
        source_node: loopNode.id,
        source_port: CANONICAL_PORTS.LOOP_EXIT,
        target_node: exitNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'e-accidental-touch-exit',
        source_node: draftStep.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: exitNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
      },
    ];

    const groups = detectLoopExecutionGroups(
      [loopNode, draftStep, exitNode],
      edges,
    );
    expect(groups.length).toBe(1);
    expect(groups[0]?.memberNodeIds).toEqual(['draft-step']);
    expect(groups[0]?.internalEdgeIds).toEqual(['e-draft-continue']);
  });

  it('keeps multiple LoopController packages strictly non-overlapping', () => {
    const loopA = makeLoopControllerNode('loop-a', 'Loop A', { x: 100, y: 100 });
    const loopB = makeLoopControllerNode('loop-b', 'Loop B', { x: 640, y: 100 });
    const sharedStep = makeHarnessNode('shared-step', 'Shared Step', {
      x: 160,
      y: 240,
    });

    const edges: readonly FlowEdge[] = [
      {
        id: 'a-cont',
        source_node: loopA.id,
        source_port: CANONICAL_PORTS.LOOP_CONTINUE,
        target_node: sharedStep.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'a-fb',
        source_node: sharedStep.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        target_node: loopA.id,
        target_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
      },
      {
        id: 'b-cont',
        source_node: loopB.id,
        source_port: CANONICAL_PORTS.LOOP_CONTINUE,
        target_node: sharedStep.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'b-fb',
        source_node: sharedStep.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        target_node: loopB.id,
        target_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
      },
    ];

    const groups = detectLoopExecutionGroups([loopA, loopB, sharedStep], edges);
    expect(groups.length).toBe(2);
    expect(groups[0]?.memberNodeIds).toEqual(['shared-step']);
    expect(groups[1]?.memberNodeIds).toEqual([]);
  });
});

describe('useFlowGraphStore loop package & project actions', () => {
  beforeEach(() => {
    useFlowGraphStore
      .getState()
      .loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/initial'));
  });

  it('adds a step inside an existing LoopController with non-overlapping grid placement and valid auto-wired edges', () => {
    const newStep = makeHarnessNode('harness-verifier', 'Test Verifier');
    const result = useFlowGraphStore
      .getState()
      .addStepInsideLoop('loop-controller', newStep);

    expect(result).toEqual({ ok: true, errors: [] });

    const state = useFlowGraphStore.getState();
    expect(state.validationErrors).toEqual([]);
    expect(validateFlowGraph(state.toFlowGraph())).toEqual([]);
    expect(state.selectedNodeId).toBe('harness-verifier');
    expect(state.isDirty).toBe(true);

    const existingStep = state.nodes.find(
      (node) => node.id === 'harness-loop-body',
    );
    const addedStep = state.nodes.find(
      (node) => node.id === 'harness-verifier',
    );
    expect(existingStep).toBeDefined();
    expect(addedStep).toBeDefined();

    if (existingStep !== undefined && addedStep !== undefined) {
      // Snapped to 20px grid and placed beside existing member without overlapping
      expect(addedStep.position.x % 20).toBe(0);
      expect(addedStep.position.y % 20).toBe(0);
      expect(addedStep.position.x).toBeGreaterThanOrEqual(
        existingStep.position.x + ESTIMATED_NODE_CARD_WIDTH,
      );
    }

    // Auto-wired continue, LoopBack feedback, and upstream Workspace input edges
    expect(
      state.edges.some(
        (edge) =>
          edge.kind === 'Forward' &&
          edge.source_node === 'loop-controller' &&
          edge.source_port === CANONICAL_PORTS.LOOP_CONTINUE &&
          edge.target_node === 'harness-verifier' &&
          edge.target_port === CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
      ),
    ).toBe(true);

    expect(
      state.edges.some(
        (edge) =>
          edge.kind === 'LoopBack' &&
          edge.source_node === 'harness-verifier' &&
          edge.source_port === CANONICAL_PORTS.HARNESS_OUT_RESULT &&
          edge.target_node === 'loop-controller' &&
          edge.target_port === CANONICAL_PORTS.LOOP_FEEDBACK,
      ),
    ).toBe(true);

    expect(
      state.edges.some(
        (edge) =>
          edge.kind === 'Forward' &&
          edge.source_node === 'input-workspace' &&
          edge.source_port === CANONICAL_PORTS.INPUT_OUT &&
          edge.target_node === 'harness-verifier' &&
          edge.target_port === CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
      ),
    ).toBe(true);

    const groups = detectLoopExecutionGroups(state.nodes, state.edges);
    expect(groups[0]?.memberNodeIds).toEqual([
      'harness-loop-body',
      'harness-verifier',
    ]);
  });

  it('adds a step inside an empty LoopController and rejects invalid targets cleanly', () => {
    const emptyLoop = makeLoopControllerNode('loop-solo', 'Solo Loop', {
      x: 200,
      y: 100,
    });
    const baseFlow: FlowGraph = {
      id: 'flow-empty-loop',
      name: 'Empty Loop Flow',
      description: '',
      nodes: [emptyLoop],
      edges: [],
    };
    useFlowGraphStore.getState().loadFlow(baseFlow);

    const missingResult = useFlowGraphStore
      .getState()
      .addStepInsideLoop('does-not-exist', makeHarnessNode('step-x', 'Step X'));
    expect(missingResult.ok).toBe(false);
    expect(useFlowGraphStore.getState().nodes.length).toBe(1);

    const firstStep = makeHarnessNode('step-first', 'First Step');
    const added = useFlowGraphStore
      .getState()
      .addStepInsideLoop('loop-solo', firstStep);
    expect(added).toEqual({ ok: true, errors: [] });

    const state = useFlowGraphStore.getState();
    expect(validateFlowGraph(state.toFlowGraph())).toEqual([]);
    const placed = state.nodes.find((node) => node.id === 'step-first');
    expect(placed?.position).toEqual({ x: 340, y: 160 });
    expect(placed?.position.x).toBeGreaterThanOrEqual(
      emptyLoop.position.x + LOOP_PACKAGE_ROUTER_LANE_WIDTH,
    );

    // Reject duplicate node ID
    const dupResult = useFlowGraphStore
      .getState()
      .addStepInsideLoop('loop-solo', makeHarnessNode('step-first', 'Duplicate'));
    expect(dupResult.ok).toBe(false);
    expect(useFlowGraphStore.getState().nodes.length).toBe(2);
  });

  it('updates Workspace Input repo_root paths via applyProjectRepoPath without touching non-Workspace inputs', () => {
    const secondWorkspace = makeNode(
      'input-workspace-2',
      'Second Workspace',
      { x: 40, y: 480 },
      {
        Input: {
          value: {
            Workspace: {
              repo_root: '/tmp/other',
              commit_sha: 'HEAD',
              hidden_ref: 'HEAD',
              diff_asset: null,
            },
          },
        },
      },
    );
    const textInput = makeNode(
      'input-prompt-extra',
      'Prompt Input',
      { x: 40, y: 60 },
      { Input: { value: { Text: 'Keep untouched' } } },
    );

    const base = findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/initial');
    useFlowGraphStore.getState().loadFlow({
      ...base,
      nodes: [...base.nodes, secondWorkspace, textInput],
    });
    expect(useFlowGraphStore.getState().isDirty).toBe(false);

    const updatedCount = useFlowGraphStore
      .getState()
      .applyProjectRepoPath('/Users/dev/prometheon-demo');
    expect(updatedCount).toBe(2);

    const state = useFlowGraphStore.getState();
    expect(state.isDirty).toBe(true);
    expect(validateFlowGraph(state.toFlowGraph())).toEqual([]);

    const ws1 = state.nodes.find((node) => node.id === 'input-workspace');
    const ws2 = state.nodes.find((node) => node.id === 'input-workspace-2');
    const txt = state.nodes.find((node) => node.id === 'input-prompt-extra');

    if (
      ws1 !== undefined &&
      'Input' in ws1.kind &&
      ws1.kind.Input.value !== 'Skip' &&
      'Workspace' in ws1.kind.Input.value
    ) {
      expect(ws1.kind.Input.value.Workspace.repo_root).toBe(
        '/Users/dev/prometheon-demo',
      );
    } else {
      throw new Error('Expected ws1 to remain a Workspace Input node');
    }

    if (
      ws2 !== undefined &&
      'Input' in ws2.kind &&
      ws2.kind.Input.value !== 'Skip' &&
      'Workspace' in ws2.kind.Input.value
    ) {
      expect(ws2.kind.Input.value.Workspace.repo_root).toBe(
        '/Users/dev/prometheon-demo',
      );
    } else {
      throw new Error('Expected ws2 to remain a Workspace Input node');
    }

    if (
      txt !== undefined &&
      'Input' in txt.kind &&
      txt.kind.Input.value !== 'Skip' &&
      'Text' in txt.kind.Input.value
    ) {
      expect(txt.kind.Input.value.Text).toBe('Keep untouched');
    } else {
      throw new Error('Expected txt to remain a Text Input node');
    }

    // Idempotent when already set to the same repoPath
    const secondCallCount = useFlowGraphStore
      .getState()
      .applyProjectRepoPath('/Users/dev/prometheon-demo');
    expect(secondCallCount).toBe(0);
  });

  it('atomically updates multiple node positions in a single store update via updateNodePositions', () => {
    let notifications = 0;
    const unsubscribe = useFlowGraphStore.subscribe(() => {
      notifications += 1;
    });

    try {
      useFlowGraphStore.getState().updateNodePositions([
        { nodeId: 'loop-controller', position: { x: 500, y: 200 } },
        { nodeId: 'harness-loop-body', position: { x: 560, y: 320 } },
      ]);

      expect(notifications).toBe(1);
      const state = useFlowGraphStore.getState();
      expect(state.isDirty).toBe(true);
      expect(
        state.nodes.find((node) => node.id === 'loop-controller')?.position,
      ).toEqual({ x: 500, y: 200 });
      expect(
        state.nodes.find((node) => node.id === 'harness-loop-body')?.position,
      ).toEqual({ x: 560, y: 320 });

      // No-op when positions match current values
      useFlowGraphStore.getState().updateNodePositions([
        { nodeId: 'loop-controller', position: { x: 500, y: 200 } },
        { nodeId: 'harness-loop-body', position: { x: 560, y: 320 } },
      ]);
      expect(notifications).toBe(1);
    } finally {
      unsubscribe();
    }
  });
});
