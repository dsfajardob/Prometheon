import { describe, expect, it } from 'vitest';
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
} from '@prometheon/contracts';
import { findBuiltInFlowGraphTemplate } from './flowTemplatesLibrary';
import {
  formatValidationError,
  validateFlowGraph,
  validateProposedEdge,
} from './validation';

function makeNode(id: NodeId, label: string, kind: NodeKind): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

function makeHarnessNode(id: NodeId): FlowNode {
  return makeNode(id, id, {
    Harness: {
      cli_bin: 'fake-harness',
      args_template: [],
      prompt_template: 'run',
      output_globs: [],
    },
  });
}

function makeLoopControllerNode(id: NodeId): FlowNode {
  return makeNode(id, id, {
    LoopController: {
      policy: {
        max_iterations: 3,
        max_duration_ms: null,
        max_loop_tokens: null,
        max_run_tokens: null,
        break_on_quota_warning: false,
        until_data: [],
      },
    },
  });
}

describe('flow graph validation', () => {
  it('rejects Text -> Workspace connection with IncompatiblePortTypes', () => {
    const textInput = makeNode('text-in', 'Text Input', {
      Input: { value: { Text: 'hello' } },
    });
    const harness = makeHarnessNode('harness-1');
    const badEdge: FlowEdge = {
      id: 'edge-text-to-ws',
      source_node: textInput.id,
      source_port: CANONICAL_PORTS.INPUT_OUT,
      target_node: harness.id,
      target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
      kind: 'Forward',
    };
    const baseGraph: FlowGraph = {
      id: 'flow-typecheck',
      name: 'Typecheck',
      description: '',
      nodes: [textInput, harness],
      edges: [],
    };

    const proposedErrors = validateProposedEdge(baseGraph, badEdge);
    expect(proposedErrors).toEqual([
      {
        IncompatiblePortTypes: {
          edge_id: 'edge-text-to-ws',
          source_type: 'Text',
          target_type: 'Workspace',
        },
      },
    ]);

    const firstError = proposedErrors[0];
    expect(firstError).toBeDefined();
    if (firstError !== undefined) {
      expect(formatValidationError(firstError)).toContain(
        'Text output to Workspace input',
      );
    }

    const fullErrors = validateFlowGraph({ ...baseGraph, edges: [badEdge] });
    expect(fullErrors).toEqual(proposedErrors);
  });

  it('accepts Workspace -> Any and Text -> Text connections', () => {
    const wsInput = makeNode('ws-in', 'Workspace Input', {
      Input: {
        value: {
          Workspace: {
            repo_root: '/tmp/repo',
            commit_sha: 'HEAD',
            hidden_ref: 'HEAD',
            diff_asset: null,
          },
        },
      },
    });
    const textInput = makeNode('text-in', 'Prompt Input', {
      Input: { value: { Text: 'fix tests' } },
    });
    const harness = makeHarnessNode('harness-1');

    const graph: FlowGraph = {
      id: 'flow-valid-ports',
      name: 'Valid Ports',
      description: '',
      nodes: [wsInput, textInput, harness],
      edges: [
        {
          id: 'ws-to-any',
          source_node: wsInput.id,
          source_port: CANONICAL_PORTS.INPUT_OUT,
          target_node: harness.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'Forward',
        },
        {
          id: 'text-to-text',
          source_node: textInput.id,
          source_port: CANONICAL_PORTS.INPUT_OUT,
          target_node: harness.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
        },
      ],
    };

    expect(validateFlowGraph(graph)).toEqual([]);
  });

  it('rejects LoopBack targeting non-LoopController or non-feedback port', () => {
    const harnessA = makeHarnessNode('harness-a');
    const harnessB = makeHarnessNode('harness-b');
    const loopCtrl = makeLoopControllerNode('loop-1');

    const graph: FlowGraph = {
      id: 'flow-bad-loopback',
      name: 'Bad LoopBack',
      description: '',
      nodes: [harnessA, harnessB, loopCtrl],
      edges: [
        {
          id: 'loopback-to-harness',
          source_node: harnessA.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target_node: harnessB.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'LoopBack',
        },
        {
          id: 'loopback-to-non-feedback-port',
          source_node: harnessA.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: loopCtrl.id,
          target_port: CANONICAL_PORTS.LOOP_IN,
          kind: 'LoopBack',
        },
      ],
    };

    const errors = validateFlowGraph(graph);
    expect(errors).toEqual([
      {
        InvalidLoopBackTarget: {
          edge_id: 'loopback-to-harness',
          target_node: harnessB.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        },
      },
      {
        InvalidLoopBackTarget: {
          edge_id: 'loopback-to-non-feedback-port',
          target_node: loopCtrl.id,
          target_port: CANONICAL_PORTS.LOOP_IN,
        },
      },
    ]);
  });

  it('rejects unguarded 2-node Forward cycle and Forward self-loop', () => {
    const nodeA = makeHarnessNode('node-a');
    const nodeB = makeHarnessNode('node-b');
    const nodeSelf = makeHarnessNode('node-self');

    const twoNodeCycleGraph: FlowGraph = {
      id: 'flow-2-cycle',
      name: 'Two Node Cycle',
      description: '',
      nodes: [nodeA, nodeB],
      edges: [
        {
          id: 'a-to-b',
          source_node: nodeA.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target_node: nodeB.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
        },
        {
          id: 'b-to-a',
          source_node: nodeB.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target_node: nodeA.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
        },
      ],
    };

    const cycleErrors = validateFlowGraph(twoNodeCycleGraph);
    expect(cycleErrors).toEqual([
      {
        UnguardedCycle: {
          nodes: ['node-a', 'node-b'],
        },
      },
    ]);

    const selfLoopGraph: FlowGraph = {
      id: 'flow-self-loop',
      name: 'Self Loop',
      description: '',
      nodes: [nodeSelf],
      edges: [
        {
          id: 'self-edge',
          source_node: nodeSelf.id,
          source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target_node: nodeSelf.id,
          target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
        },
      ],
    };

    const selfErrors = validateFlowGraph(selfLoopGraph);
    expect(selfErrors).toEqual([
      {
        UnguardedCycle: {
          nodes: ['node-self'],
        },
      },
    ]);
  });

  it('reports duplicate IDs and missing node/port references cleanly', () => {
    const nodeA = makeHarnessNode('dup-node');
    const nodeADup = makeHarnessNode('dup-node');
    const graph: FlowGraph = {
      id: 'flow-structural-errors',
      name: 'Structural Errors',
      description: '',
      nodes: [nodeA, nodeADup],
      edges: [
        {
          id: 'edge-1',
          source_node: 'dup-node',
          source_port: 'no-such-out',
          target_node: 'dup-node',
          target_port: 'no-such-in',
          kind: 'LoopBack',
        },
        {
          id: 'edge-1',
          source_node: 'missing-src',
          source_port: 'out',
          target_node: 'dup-node',
          target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
        },
      ],
    };

    const errors = validateFlowGraph(graph);
    expect(errors).toEqual([
      { DuplicateNodeId: { node_id: 'dup-node' } },
      {
        MissingPort: {
          edge_id: 'edge-1',
          node_id: 'dup-node',
          port_id: 'no-such-out',
          direction: 'Output',
        },
      },
      {
        MissingPort: {
          edge_id: 'edge-1',
          node_id: 'dup-node',
          port_id: 'no-such-in',
          direction: 'Input',
        },
      },
      { DuplicateEdgeId: { edge_id: 'edge-1' } },
      { MissingNode: { edge_id: 'edge-1', node_id: 'missing-src' } },
    ]);

    for (const err of errors) {
      expect(formatValidationError(err).length).toBeGreaterThan(0);
    }
  });

  it('accepts valid LoopController guarded cycle and parallel fan-out starter templates', () => {
    const fanOut = findBuiltInFlowGraphTemplate(
      'tpl_parallel_fanout',
      '/tmp/demo-repo',
    );
    expect(validateFlowGraph(fanOut)).toEqual([]);
    expect(fanOut.nodes.length).toBeGreaterThanOrEqual(5);
    expect(fanOut.edges.length).toBeGreaterThanOrEqual(2);

    const boundedLoop = findBuiltInFlowGraphTemplate(
      'tpl_bounded_loop',
      '/tmp/demo-repo',
    );
    expect(validateFlowGraph(boundedLoop)).toEqual([]);
    expect(boundedLoop.nodes.length).toBeGreaterThanOrEqual(6);
    expect(
      boundedLoop.edges.some((edge) => edge.kind === 'LoopBack'),
    ).toBe(true);
  });

  it('formats AgentNotChosen, UnknownAgent, and AgentNotRunnable validation errors', () => {
    const graph: FlowGraph = {
      id: 'flw_err_fmt',
      name: 'Error Format Flow',
      description: '',
      nodes: [
        {
          id: 'slot_arch',
          label: 'Architecture Reviewer',
          position: { x: 0, y: 0 },
          kind: { Agent: { agent_id: null, overrides: null, output_globs: [] } },
          inputs: [],
          outputs: [],
          ui_meta: {},
        },
      ],
      edges: [],
    };

    expect(
      formatValidationError(
        { AgentNotChosen: { node_id: 'slot_arch' } },
        graph,
      ),
    ).toBe('Choose an agent for Architecture Reviewer');
    expect(
      formatValidationError(
        { UnknownAgent: { node_id: 'slot_arch', agent_id: 'agt_deleted' } },
        graph,
      ),
    ).toBe('Agent agt_deleted no longer exists');
    expect(
      formatValidationError(
        {
          AgentNotRunnable: {
            node_id: 'slot_arch',
            agent_id: 'agt_starter_architect',
            reason: { HarnessNotInstalled: { harness_id: 'ClaudeCode' } },
          },
        },
        graph,
      ),
    ).toBe('Architecture Reviewer cannot run: its CLI ClaudeCode is not installed');
    expect(
      formatValidationError(
        {
          AgentNotRunnable: {
            node_id: 'slot_arch',
            agent_id: 'agt_starter_architect',
            reason: { UnknownHarness: { harness_id: 'GhostCli' } },
          },
        },
        graph,
      ),
    ).toBe('Architecture Reviewer cannot run: unknown CLI harness GhostCli');
    expect(
      formatValidationError(
        {
          AgentNotRunnable: {
            node_id: 'slot_arch',
            agent_id: 'agt_starter_architect',
            reason: 'CustomProgram',
          },
        },
        graph,
      ),
    ).toBe('Architecture Reviewer cannot run: custom-program agents cannot run in a flow yet');
    expect(
      formatValidationError(
        { RawCommandNode: { node_id: 'slot_arch' } },
        graph,
      ),
    ).toBe('Architecture Reviewer runs a raw command; choose an agent for it');
    expect(
      formatValidationError(
        {
          InvalidOutputGlob: {
            node_id: 'slot_arch',
            pattern: '../secret.txt',
          },
        },
        graph,
      ),
    ).toBe(
      'Architecture Reviewer: output pattern ../secret.txt must stay inside the workspace',
    );
  });
});
