import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  FlowGraph,
  FlowNode,
  LoopPolicy,
  NodeId,
  NodeKind,
  NodePosition,
} from '@prometheon/contracts';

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

function makeWorkspaceInputKind(repoPath: string): NodeKind {
  return {
    Input: {
      value: {
        Workspace: {
          repo_root: repoPath,
          commit_sha: 'HEAD',
          hidden_ref: 'HEAD',
          diff_asset: null,
        },
      },
    },
  };
}

export function createParallelFanOutFlow(repoPath?: string): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';

  const inputNode = makeNode(
    'input-workspace',
    'Workspace Input',
    { x: 80, y: 220 },
    makeWorkspaceInputKind(resolvedRepoPath),
  );

  const branchANode = makeNode(
    'harness-branch-a',
    'Harness Branch A',
    { x: 460, y: 100 },
    {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [
          '--edit',
          'branch-a.txt',
          '--tokens-in',
          '120',
          '--tokens-out',
          '45',
        ],
        prompt_template:
          'Apply branch A edits in an isolated git worktree and report JSON status.',
        output_globs: ['branch-a.txt'],
      },
    },
  );

  const branchBNode = makeNode(
    'harness-branch-b',
    'Harness Branch B',
    { x: 460, y: 340 },
    {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [
          '--edit',
          'branch-b.txt',
          '--tokens-in',
          '140',
          '--tokens-out',
          '60',
        ],
        prompt_template:
          'Apply branch B edits in an isolated git worktree and report JSON status.',
        output_globs: ['branch-b.txt'],
      },
    },
  );

  return {
    id: 'flow-parallel-fanout',
    name: 'Parallel Fan-Out',
    description:
      'Fans a Workspace input out to two parallel harness nodes executing in isolated git worktrees.',
    nodes: [inputNode, branchANode, branchBNode],
    edges: [
      {
        id: 'edge-fanout-a',
        source_node: inputNode.id,
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: branchANode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
      {
        id: 'edge-fanout-b',
        source_node: inputNode.id,
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: branchBNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
    ],
  };
}

export function createBoundedLoopFlow(repoPath?: string): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';

  const inputNode = makeNode(
    'input-workspace',
    'Workspace Input',
    { x: 40, y: 240 },
    makeWorkspaceInputKind(resolvedRepoPath),
  );

  const policy: LoopPolicy = {
    max_iterations: 5,
    max_duration_ms: 120_000,
    max_loop_tokens: 50_000,
    max_run_tokens: null,
    break_on_quota_warning: true,
    until_data: [
      {
        JsonPointerTruthy: {
          port: CANONICAL_PORTS.LOOP_FEEDBACK,
          pointer: '/tests_passed',
        },
      },
    ],
  };

  const loopControllerNode = makeNode(
    'loop-controller',
    'Loop Controller',
    { x: 400, y: 120 },
    {
      LoopController: {
        policy,
      },
    },
  );

  const loopHarnessNode = makeNode(
    'harness-loop-body',
    'Iterative Harness',
    { x: 460, y: 240 },
    {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [
          '--edit',
          'solution.txt',
          '--pass-on-iteration',
          '2',
          '--tokens-in',
          '80',
          '--tokens-out',
          '35',
        ],
        prompt_template:
          'Iterate on fixes until tests_passed is true in the JSON result output.',
        output_globs: ['solution.txt'],
      },
    },
  );

  const exitNode = makeNode(
    'harness-exit',
    'Exit Summary',
    { x: 960, y: 240 },
    {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [
          '--prompt',
          '{{prompt}}',
          '--tokens-in',
          '40',
          '--tokens-out',
          '20',
        ],
        prompt_template: 'Summarize final loop exit status and artifacts.',
        output_globs: [],
      },
    },
  );

  return {
    id: 'flow-bounded-loop',
    name: 'Bounded Loop',
    description:
      'Runs an iterative harness guarded by a LoopController until /tests_passed is truthy or loop bounds break.',
    nodes: [inputNode, loopControllerNode, loopHarnessNode, exitNode],
    edges: [
      {
        id: 'edge-loop-entry',
        source_node: inputNode.id,
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: loopControllerNode.id,
        target_port: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
      },
      {
        id: 'edge-loop-workspace',
        source_node: inputNode.id,
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: loopHarnessNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
      {
        id: 'edge-loop-continue',
        source_node: loopControllerNode.id,
        source_port: CANONICAL_PORTS.LOOP_CONTINUE,
        target_node: loopHarnessNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
      {
        id: 'edge-loop-feedback',
        source_node: loopHarnessNode.id,
        source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        target_node: loopControllerNode.id,
        target_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
      },
      {
        id: 'edge-loop-exit',
        source_node: loopControllerNode.id,
        source_port: CANONICAL_PORTS.LOOP_EXIT,
        target_node: exitNode.id,
        target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
      },
    ],
  };
}
