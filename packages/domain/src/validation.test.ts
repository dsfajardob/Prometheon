import { describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  NodeId,
  NodeKind,
  OutputContract,
  ValidateFlowResponse,
} from '@prometheon/contracts';
import { createFlowApiClient } from './apiClient';
import { useFlowGraphStore } from './flowGraphStore';
import { findBuiltInFlowGraphTemplate } from './flowTemplatesLibrary';
import {
  formatValidationError,
  validateFlowDiagnostics,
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

  it('treats node IDs that differ only in case as duplicates', () => {
    const graph: FlowGraph = { id: 'flow-case', name: 'Case', description: '', nodes: [makeHarnessNode('qa'), makeHarnessNode('QA')], edges: [] };
    expect(validateFlowGraph(graph)).toEqual([{ DuplicateNodeId: { node_id: 'QA' } }]);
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

function makeAgentProfile(id: string, name: string, provider: string, output_contract: OutputContract): AgentProfile {
  return {
    id, name, role: 'worker', avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider, model: 'test-model', effort: null,
      system_prompt: '', main_prompt: 'run',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract,
    budgets: { timeout_secs: 60 },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function makeTurn(id: string, order_index: number, extra: Partial<FlowTurnDef> = {}): FlowTurnDef {
  return { id, order_index, title: id, description: '', ...extra };
}

function makeAgentNode(id: string, agent_id: string | null, turn_id: string | null, label = id): FlowNode {
  const ports = createDefaultPortsForKind({ Agent: { agent_id, overrides: null, output_globs: [] } });
  return {
    id, label, position: { x: 0, y: 0 },
    kind: { Agent: { agent_id, overrides: null, output_globs: [] } },
    inputs: ports.inputs, outputs: ports.outputs,
    ...(turn_id !== null ? { ui_meta: { turn_id } } : {}),
  };
}

describe('validateFlowDiagnostics semantic checks', () => {
  it('checks missing/multiple Start, turn requires ordering/cycles, and turn output compatibility', () => {
    const start1 = makeNode('start-1', 'Start 1', { Start: {} });
    const start2 = makeNode('start-2', 'Start 2', { Start: {} });
    const agent = makeAgentNode('a1', 'agt_text', 't1', 'Writer');
    const agents = [makeAgentProfile('agt_text', 'Writer', 'ClaudeCode', { kind: 'text', expected_files: [] })];

    const missingStart = validateFlowDiagnostics({
      id: 'f1', name: 'F', description: '', nodes: [agent], edges: [],
      ui_meta: { is_template: false, turns: [makeTurn('t1', 1, { output_name: 'code', output_kind: 'Code' })] },
    }, { agents });
    expect(missingStart.valid).toBe(false);
    expect(missingStart.errors.map((e) => e.code)).toContain('missing_start_node');
    expect(missingStart.errors.map((e) => e.code)).toContain('turn_incompatible_output');

    const multiStartAndRequires = validateFlowDiagnostics({
      id: 'f2', name: 'F2', description: '', nodes: [start1, start2, agent], edges: [],
      ui_meta: {
        is_template: false,
        turns: [
          makeTurn('t1', 1, { requires: ['t2'] }),
          makeTurn('t2', 2, { requires: ['t1'] }),
        ],
      },
    }, { agents });
    expect(multiStartAndRequires.errors.map((e) => e.code)).toContain('multiple_start_nodes');
    expect(multiStartAndRequires.errors.map((e) => e.code)).toContain('turn_requires_not_earlier');
    expect(multiStartAndRequires.errors.map((e) => e.code)).toContain('turn_requires_cycle');
  });

  it('checks fan_out Cards source, verdict conditions, and exhaustive router/edge branches', () => {
    const start = makeNode('start', 'Start', { Start: {} });
    const textAgent = makeAgentNode('a-text', 'agt_text', 't1', 'TextAgent');
    const verdictAgent = makeAgentNode('a-verdict', 'agt_verdict', 't1', 'Verifier');
    const targetA = makeAgentNode('a-dst-a', 'agt_text', 't2', 'Target A');
    const targetB = makeAgentNode('a-dst-b', 'agt_text', 't2', 'Target B');
    const router = makeNode('router-1', 'Router', {
      Router: {
        routes: [{ id: 'r1', label: 'ok', when: 'verdict == "approved"', is_default: false }],
      },
    });
    router.ui_meta = { turn_id: 't1' };
    const agents = [
      makeAgentProfile('agt_text', 'TextAgent', 'ClaudeCode', { kind: 'text', expected_files: [] }),
      makeAgentProfile('agt_verdict', 'Verifier', 'ClaudeCode', { kind: 'verdict' }),
    ];

    const bad = validateFlowDiagnostics({
      id: 'f-branch', name: 'Branch', description: '',
      nodes: [start, textAgent, targetA, targetB, router],
      edges: [
        {
          id: 'e-fanout', source_node: textAgent.id, source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: targetA.id, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', fan_out: true,
        },
        {
          id: 'e-cond', source_node: textAgent.id, source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: targetB.id, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', when: 'verdict == "approved"',
        },
      ],
      ui_meta: { is_template: false, turns: [makeTurn('t1', 1), makeTurn('t2', 2)] },
    }, { agents });

    expect(bad.errors.map((e) => e.code)).toEqual(expect.arrayContaining([
      'invalid_fan_out_source',
      'invalid_verdict_source',
      'non_exhaustive_conditional_branches',
    ]));

    const goodVerdict = validateFlowDiagnostics({
      id: 'f-ok-branch', name: 'OkBranch', description: '',
      nodes: [start, verdictAgent, targetA, targetB],
      edges: [
        {
          id: 'e-app', source_node: verdictAgent.id, source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: targetA.id, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', when: 'verdict == "approved"',
        },
        {
          id: 'e-rej', source_node: verdictAgent.id, source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: targetB.id, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', when: 'verdict == "rejected"',
        },
      ],
      ui_meta: { is_template: false, turns: [makeTurn('t1', 1), makeTurn('t2', 2)] },
    }, { agents });
    expect(goodVerdict.errors.some((e) => e.code === 'non_exhaustive_conditional_branches' || e.code === 'invalid_verdict_source')).toBe(false);
  });

  it('checks loop max_iterations > 10 warning, loop crossing turns, duplicates, talk lines, and uninstalled harness', () => {
    const start = makeNode('start', 'Start', { Start: {} });
    const loopCtrl = makeNode('loop-1', 'Loop', {
      LoopController: {
        policy: { max_iterations: 12, max_duration_ms: null, max_loop_tokens: null, max_run_tokens: null, break_on_quota_warning: false, until_data: [] },
      },
    });
    loopCtrl.ui_meta = { turn_id: 't1', loop_member_ids: ['a1', 'a2'] };
    const a1 = makeAgentNode('a1', 'agt_1', 't1', 'Reviewer');
    const a2 = makeAgentNode('a2', 'agt_2', 't2', 'Reviewer');
    const aDisabled = makeAgentNode('a3', 'agt_uninstalled', 't1', 'DisabledAgent');
    aDisabled.ui_meta = { turn_id: 't1', enabled: false };

    const agents = [
      makeAgentProfile('agt_1', 'Reviewer', 'ClaudeCode', { kind: 'text', expected_files: [] }),
      makeAgentProfile('agt_2', 'Reviewer', 'Codex', { kind: 'text', expected_files: [] }),
      makeAgentProfile('agt_uninstalled', 'Ghost', 'Hermes', { kind: 'text', expected_files: [] }),
    ];

    const res = validateFlowDiagnostics({
      id: 'f-loop-agents', name: 'LoopAgents', description: '',
      nodes: [start, loopCtrl, a1, a2, aDisabled],
      edges: [],
      ui_meta: {
        is_template: false,
        turns: [makeTurn('t1', 1, { conversation_turns: 2 }), makeTurn('t2', 2)],
        talk_lines: [{ id: 'talk-self', from_node: 'a1', to_node: 'a1', turn_id: 't1', direction: 'one_way' }],
      },
    }, { agents, installedHarnesses: new Set(['ClaudeCode']) });

    expect(res.warnings.map((w) => w.code)).toContain('loop_max_iterations_high');
    expect(res.warnings.map((w) => w.code)).toContain('isolated_agent_no_talk_lines');
    const errCodes = res.errors.map((e) => e.code);
    expect(errCodes).toContain('loop_crosses_turns');
    expect(errCodes).toContain('duplicate_agent_name');
    expect(errCodes).toContain('self_talk_line');
    expect(errCodes).toContain('harness_not_installed');
    // Disabled agent with uninstalled harness must NOT trigger harness_not_installed.
    expect(res.errors.filter((e) => e.node_id === 'a3')).toEqual([]);
  });

  it('calls POST /api/flows/{id}/validate via validateFlowDraft and syncs store diagnostics non-blockingly', async () => {
    const serverResp: ValidateFlowResponse = {
      valid: false,
      errors: [{ severity: 'error', code: 'server_err', message: 'Server error', node_id: 'n1' }],
      warnings: [{ severity: 'warning', code: 'server_warn', message: 'Server warn', turn_id: 't1' }],
    };
    const fetchSpy = vi.fn(async () => new Response(JSON.stringify(serverResp), { status: 200 }));
    vi.stubGlobal('fetch', fetchSpy);
    try {
      const client = createFlowApiClient('http://127.0.0.1:8787');
      const result = await client.validateFlowDraft('flw_test');
      expect(result).toEqual(serverResp);
      expect(fetchSpy).toHaveBeenCalledWith(
        'http://127.0.0.1:8787/api/flows/flw_test/validate',
        expect.objectContaining({ method: 'POST', body: JSON.stringify({ graph: null }) }),
      );

      const store = useFlowGraphStore.getState();
      store.loadFlow({
        id: 'flw_test', name: 'Test', description: '',
        nodes: [makeAgentNode('n1', null, 't1', 'Alpha')],
        edges: [],
        ui_meta: { is_template: false, turns: [makeTurn('t1', 1)] },
      });
      expect(useFlowGraphStore.getState().validationDiagnostics.some((d) => d.code === 'missing_start_node')).toBe(true);

      const synced = await store.syncDraftValidation(client);
      expect(synced).toEqual(serverResp);
      expect(useFlowGraphStore.getState().validationDiagnostics).toHaveLength(2);
      expect(useFlowGraphStore.getState().validationWarnings).toEqual(serverResp.warnings);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
