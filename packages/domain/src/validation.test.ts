/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  flowUses,
  stepLastNodes,
  subflowGivenWarnings,
  validateSubflowTree,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  CatalogModelEntry,
  DashboardPinSource,
  DataFieldDef,
  FlowConfigFile,
  FlowDefaultPinDef,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowRepeat,
  FlowTurnDef,
  HarnessDescriptor,
  NodeId,
  NodeKind,
  OutputContract,
  OutputKind,
  ValidateFlowResponse,
  ValidationDiagnostic,
  ValidationError,
} from '@prometheon/contracts';
import { createFlowApiClient, parseFlowTurnDef } from './apiClient';
import { turnRoundFlowEngine } from './flowEngineClass';
import { parseFlowConfigFile } from './harnessApiClient';
import { useFlowGraphStore } from './flowGraphStore';
import { findBuiltInFlowGraphTemplate } from './flowTemplatesLibrary';
import {
  formatValidationError,
  modelSupportsVision,
  REVIEWER_MODEL_LACKS_VISION_CODE,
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

  it('closes no cycle with a handoff to the next round or a talk line (twin of validate_flow)', () => {
    const link = (from: NodeId, to: NodeId, interaction: FlowEdge['interaction'] = null): FlowEdge => ({
      id: `${from}>${to}`, source_node: from, source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', interaction,
    });
    const graph = (edges: FlowEdge[]): FlowGraph => ({ id: 'f', name: 'F', description: '', nodes: [makeHarnessNode('a'), makeHarnessNode('b')], edges });
    const cases: ReadonlyArray<readonly [FlowEdge, ValidationError[]]> = [
      [link('b', 'a', 'NextRound'), []],
      [link('b', 'b', 'NextRound'), []],
      [link('b', 'a', 'Conversation'), []],
      [link('b', 'a', 'OutputHandoff'), [{ UnguardedCycle: { nodes: ['a', 'b'] } }]],
      [link('b', 'b'), [{ UnguardedCycle: { nodes: ['b'] } }]],
    ];
    for (const [back, expected] of cases) expect(validateFlowGraph(graph([link('a', 'b'), back]))).toEqual(expected);
    // A cycle of handoffs is not laid at the door of a proposed edge to the next round.
    expect(validateProposedEdge(graph([link('a', 'b'), link('b', 'a')]), { ...link('a', 'b', 'NextRound'), id: 'next' })).toEqual([]);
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

// The step rules say what `crates/flow-engine/src/custom_turns.rs::step_problems` says, word for word.
describe('validateFlowDiagnostics step rules (twin of custom_turns::step_problems)', () => {
  const STEP_CODES = new Set(['step_name_invalid', 'step_name_taken', 'step_id_invalid', 'turn_missing_active_node', 'step_input_duplicate', 'step_input_no_fields', 'step_input_unused', 'step_takes_later_output']);
  const agentIn = (id: string, step: string): FlowNode => makeAgentNode(id, 'writer', step, id);
  const forward = (from: string, to: string, kind: FlowEdge['kind'] = 'Forward'): FlowEdge => ({
    id: `${from}>${to}`, source_node: from, source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind,
  });
  const flow = (turns: FlowTurnDef[], nodes: FlowNode[], edges: FlowEdge[] = []): FlowGraph => ({
    id: 'f', name: 'F', description: '', nodes: [makeNode('start', 'Start', { Start: {} }), ...nodes], edges, ui_meta: { is_template: false, turns },
  });
  const steps = (pairs: ReadonlyArray<readonly [string, string]>): FlowTurnDef[] => pairs.map(([id, title], i) => makeTurn(id, i + 1, { title }));
  const found = (graph: FlowGraph, disabledNodes: ReadonlySet<NodeId> = new Set()): { errors: string[][]; warnings: string[][] } => {
    const res = validateFlowDiagnostics(graph, { disabledNodes });
    const pick = (list: readonly ValidationDiagnostic[]): string[][] => list.filter((d) => STEP_CODES.has(d.code)).map((d) => [d.code, d.turn_id ?? '', d.message]);
    return { errors: pick(res.errors), warnings: pick(res.warnings) };
  };

  it('gives each of the seven codes with the sentence and the severity of the engine', () => {
    const turns = [
      ...steps([['turn_1', 'A & B'], ['turn_2', 'a & b'], ['end', 'Finish'], ['1st', 'First']]),
      makeTurn('turn_5', 5, { title: 'Narrow', inputs: [{ mode: 'selected_fields', source: 'a', fields: [] }, { mode: 'whole', source: 'a' }, { mode: 'whole', source: 'elsewhere' }] }),
    ];
    const graph = flow(turns, [agentIn('a', 'turn_1'), agentIn('b', 'turn_2'), agentIn('c', 'end'), agentIn('d', 'turn_5')], [forward('a', 'd')]);
    expect(found(graph)).toEqual({
      errors: [
        ['step_name_taken', 'turn_2', "Two steps are named 'a & b'"],
        ['step_id_invalid', 'end', "Step 'Finish': 'end' is a reserved name, not a step id"],
        ['step_id_invalid', '1st', "Step 'First': its id '1st' must start with a letter"],
        ['turn_missing_active_node', '1st', "Step 'First' has no enabled agent that returns something"],
        ['step_input_no_fields', 'turn_5', "Step 'Narrow' takes some fields of 'a': name them"],
        ['step_input_duplicate', 'turn_5', "Step 'Narrow' narrows 'a' twice"],
      ],
      warnings: [
        ['step_name_invalid', 'turn_1', "A step name uses letters, digits, spaces, _ and - only, not '&' (step 'A & B')"],
        ['step_name_invalid', 'turn_2', "A step name uses letters, digits, spaces, _ and - only, not '&' (step 'a & b')"],
        ['step_input_unused', 'turn_5', "Step 'Narrow' narrows 'elsewhere', which nothing hands to it"],
      ],
    });
  });

  it('refuses a step that takes the output of a step that runs after it, as the engine does', () => {
    const nodes = [agentIn('a', 'analyse'), agentIn('r', 'risk'), agentIn('x', 'order')];
    const edges = [forward('a', 'r'), forward('r', 'x'), { ...forward('x', 'a'), interaction: 'NextRound' as const }, forward('x', 'r', 'LoopBack')];
    const ordered = (orders: readonly number[]): FlowTurnDef[] => [['analyse', 'Analyse'], ['risk', 'Check risk'], ['order', 'Place order']].map(([id = '', title = ''], i) => makeTurn(id, orders[i] ?? 0, { title }));
    expect(found(flow(ordered([1, 2, 3]), nodes, edges))).toEqual({ errors: [], warnings: [] });
    expect(found(flow(ordered([1, 3, 2]), nodes, edges)).errors).toEqual([
      ['step_takes_later_output', 'order', "Step 'Place order' takes the output of step 'Check risk', which runs after it"],
    ]);
    expect(found(flow(ordered([1, 3, 2]), nodes, edges), new Set(['r'])).errors.map(([code]) => code)).toEqual(['turn_missing_active_node']);
  });

  it('ends no step and keeps a value in reach with a handoff to the next round, as the engine does', () => {
    const next = (from: string, to: string): FlowEdge => ({ ...forward(from, to), interaction: 'NextRound' });
    const inputs: FlowTurnDef['inputs'] = [{ mode: 'whole', source: 'qa' }, { mode: 'whole', source: 'x' }, { mode: 'whole', source: 'dev' }];
    const turns = [makeTurn('s', 1, { title: 'S', inputs }), makeTurn('t', 2, { title: 'T' })];
    const edges = [forward('dev', 'qa'), next('qa', 'dev'), next('qa', 'qa'), next('x', 'dev')];
    const graph = flow(turns, [agentIn('dev', 's'), agentIn('qa', 's'), agentIn('x', 't')], edges);
    // Only `dev`, handed on inside the round alone, is out of the step's reach.
    expect(found(graph)).toEqual({ errors: [], warnings: [['step_input_unused', 's', "Step 'S' narrows 'dev', which nothing hands to it"]] });
  });

  it('keeps a flow whose step name breaks the rule valid, with a warning', () => {
    const graph = flow(steps([['turn_2_impl', '2 Implement & Verify']]), [agentIn('dev', 'turn_2_impl')]);
    const res = validateFlowDiagnostics(graph);
    expect(res.errors).toEqual([]);
    expect(res.valid).toBe(true);
    expect(res.warnings.map((w) => w.code)).toEqual(['step_name_invalid']);
  });

  it('keeps an id through a rename and never lets two steps share a name', () => {
    const named = (first: string): FlowGraph => flow(steps([['turn_1', first], ['turn_2', 'Report']]), [agentIn('a', 'turn_1'), agentIn('b', 'turn_2')]);
    expect(found(named('Research'))).toEqual({ errors: [], warnings: [] });
    expect(found(named('Ingest market'))).toEqual({ errors: [], warnings: [] });
    expect(found(named(' report ')).errors).toEqual([['step_name_taken', 'turn_2', "Two steps are named 'Report'"]]);
    const bad = found(flow(steps([['end', 'A & B']]), [agentIn('a', 'end')]));
    expect([...bad.warnings, ...bad.errors].map(([code]) => code)).toEqual(['step_name_invalid', 'step_id_invalid']);
    expect(found(flow(steps([['turn_1', '   ']]), [agentIn('a', 'turn_1')])).warnings).toEqual([['step_name_invalid', 'turn_1', "A step needs a name (step 'turn_1')"]]);
  });

  it('wants a node that returns something in every step, declared output or not', () => {
    const missing = (graph: FlowGraph, off?: ReadonlySet<NodeId>): string[] => found(graph, off).errors.filter(([code]) => code === 'turn_missing_active_node').map(([, id]) => id ?? '');
    const s = steps([['s', 'S']]);
    expect(missing(flow(s, []))).toEqual(['s']);
    const routerOnly = makeNode('r', 'Router', { Router: { routes: [] } });
    routerOnly.ui_meta = { turn_id: 's' };
    expect(missing(flow(s, [routerOnly]))).toEqual(['s']);
    const looped = flow(s, [agentIn('dev', 's'), agentIn('qa', 's')], [forward('dev', 'qa'), forward('qa', 'dev', 'LoopBack')]);
    expect(missing(looped)).toEqual([]);
    expect(missing(looped, new Set(['dev', 'qa']))).toEqual(['s']);
    const code = makeNode('c', 'Code', { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text' } });
    code.ui_meta = { turn_id: 's' };
    expect(missing(flow(s, [code]))).toEqual([]);
  });

  it('narrows only what a step names once and has in its reach', () => {
    const narrowed = (inputs: NonNullable<FlowTurnDef['inputs']>): string[] => {
      const turns = [makeTurn('one', 1, { title: 'One' }), makeTurn('two', 2, { title: 'Two', inputs })];
      const res = found(flow(turns, [agentIn('a', 'one'), agentIn('b', 'two')], [forward('a', 'b')]));
      return [...res.errors, ...res.warnings].map(([code]) => code ?? '');
    };
    expect(narrowed([{ mode: 'none', source: 'input' }, { mode: 'selected_fields', source: 'a', fields: ['price'] }])).toEqual([]);
    expect(narrowed([{ mode: 'selected_fields', source: 'a', fields: [' '] }])).toEqual(['step_input_no_fields']);
    expect(narrowed([{ mode: 'whole', source: 'b' }])).toEqual(['step_input_unused']);
  });
});

// The names of values say what `crates/flow-engine/src/flow_context.rs::context_problems` says, word for word.
describe('validateFlowDiagnostics names of values (twin of flow_context::context_problems)', () => {
  const CONTEXT_CODES = new Set(['step_input_field_unknown', 'step_input_field_unchecked', 'step_input_not_data', 'pin_field_unknown', 'code_fields_without_data', 'code_fields_invalid', 'agent_fields_invalid', 'context_name_shadowed']);

  it('gives each of the eight codes with the sentence, the severity and the place of the engine', () => {
    const fields: DataFieldDef[] = [{ name: 'total_eur', field_type: 'number' }];
    const agents = [
      makeAgentProfile('agt_pricer', 'Pricer', 'ClaudeCode', { kind: 'data', fields }),
      makeAgentProfile('agt_scout', 'Scout', 'ClaudeCode', { kind: 'data' }),
      makeAgentProfile('agt_qa', 'QA', 'ClaudeCode', { kind: 'verdict' }),
      makeAgentProfile('agt_bad', 'Bad', 'ClaudeCode', { kind: 'data', fields: [] }),
    ];
    const code = (id: string, kind: OutputKind, data_fields?: DataFieldDef[]): FlowNode => ({
      ...makeNode(id, id, { Code: { language: 'Python', script: 'print(1)', output_kind: kind, ...(data_fields !== undefined ? { data_fields } : {}) } }), ui_meta: { turn_id: 'one' },
    });
    const pin = (name: string, source: DashboardPinSource): FlowDefaultPinDef => ({ name, source });
    const res = validateFlowDiagnostics({
      id: 'f', name: 'F', description: '',
      nodes: [
        makeNode('start', 'Start', { Start: {} }),
        makeAgentNode('pricer', 'agt_pricer', 'one'), makeAgentNode('scout', 'agt_scout', 'one'), makeAgentNode('qa', 'agt_qa', 'one'),
        makeAgentNode('input', 'agt_bad', 'one'), makeAgentNode('reader', 'agt_pricer', 'two'), makeAgentNode('off', 'agt_bad', 'two'),
        code('calc', 'Text', fields), code('sum', 'Data', [{ name: 'Total', field_type: 'number' }]), code('built', 'Code'), code('built2', 'Code'),
      ],
      edges: [],
      ui_meta: {
        is_template: false,
        turns: [makeTurn('one', 1, { title: 'One' }), makeTurn('two', 2, {
          title: 'Two',
          inputs: [
            { mode: 'selected_fields', source: 'pricer', fields: ['total_eur', 'vat'] }, { mode: 'selected_fields', source: 'scout', fields: ['x'] },
            { mode: 'selected_fields', source: 'qa', fields: ['verdict'] }, { mode: 'selected_fields', source: 'input', fields: ['x'] },
            { mode: 'selected_fields', source: 'built', fields: ['files', 'commit'] }, { mode: 'selected_fields', source: 'built2', fields: ['files', 'diff'] },
          ],
        })],
        default_pins: [
          pin('vat', { kind: 'node_output', node_id: 'pricer', field_path: 'vat' }), pin('total', { kind: 'step_output', step_id: 'two', field_path: 'total_eur' }),
          pin('tax', { kind: 'step_output', step_id: 'two', field_path: '/tax/0' }), pin('any', { kind: 'node_output', node_id: 'scout', field_path: 'x' }),
        ],
      },
    }, { agents, disabledNodes: new Set(['off']) });
    const pick = (list: readonly ValidationDiagnostic[]): string[][] => list.filter((d) => CONTEXT_CODES.has(d.code)).map((d) => [d.code, d.turn_id ?? '', d.node_id ?? '', d.message]);
    expect({ errors: pick(res.errors), warnings: pick(res.warnings) }).toEqual({
      errors: [
        ['step_input_field_unknown', 'two', '', "Step 'Two' takes the field 'vat' of 'pricer', which 'pricer' does not declare"],
        ['code_fields_without_data', '', 'calc', "The code node 'calc' lists fields but does not return data"],
        ['code_fields_invalid', '', 'sum', "Code node 'sum': Data field name 'Total' must start with a lowercase letter and contain only lowercase letters, digits, and underscores."],
      ],
      warnings: [
        ['step_input_field_unchecked', 'two', '', "Step 'Two' takes some fields of 'scout', which declares no fields: their names are not checked"],
        ['step_input_not_data', 'two', '', "Step 'Two' takes some fields of 'qa', which returns a verdict: nothing will be handed"],
        ['step_input_not_data', 'two', '', "Step 'Two' takes some fields of 'built2', which returns code: only its summary, files, lines and commit are handed"],
        ['pin_field_unknown', '', 'pricer', "The pin 'vat' reads the field 'vat', which no node it reads from declares"],
        ['pin_field_unknown', 'two', '', "The pin 'tax' reads the field 'tax', which no node it reads from declares"],
        ['agent_fields_invalid', '', 'input', "Agent 'Bad': Data output contract must declare at least one field."],
        ['context_name_shadowed', '', 'input', "The node id 'input' is also a reserved name, so nothing can read its output by name"],
      ],
    });
  });
});

// How a flow repeats says what `flow_engine::session_engine::rounds::repeat_problems` and `break_rules` say.
describe('validateFlowDiagnostics repeat (twin of repeat_problems and break_rule_problems)', () => {
  const graph = (repeat: FlowRepeat, stepMode?: FlowTurnDef['step_mode']): FlowGraph => ({
    id: 'f', name: 'F', description: '',
    nodes: [makeNode('start', 'Start', { Start: {} }), makeAgentNode('risk', 'agt_qa', 'one')],
    edges: [],
    ui_meta: { is_template: false, turns: [makeTurn('one', 1, { title: 'One', ...(stepMode !== undefined ? { step_mode: stepMode } : {}) })], repeat },
  });
  const agents = [makeAgentProfile('agt_qa', 'QA', 'ClaudeCode', { kind: 'verdict' })];
  const codes = (res: ValidateFlowResponse): string[][] =>
    [...res.errors, ...res.warnings].filter((d) => d.code.startsWith('repeat_') || d.code.startsWith('break_rule')).map((d) => [d.severity, d.code, d.message]);

  it('reports each problem of the repeat as an error with its sentence, and nothing for a good one', () => {
    expect(codes(validateFlowDiagnostics(graph({ mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 30, rules: [{ when: 'risk.verdict == "fail"', ends: 'round' }] }), { agents }))).toEqual([]);
    const bad = validateFlowDiagnostics(graph({ mode: { kind: 'rounds', count: 10_001 }, delay_secs: 86_401, max_tokens: 0 }, 'per_card_loop'), { agents });
    expect(bad.valid).toBe(false);
    expect(codes(bad)).toEqual([
      ['error', 'repeat_rounds_too_many', 'A flow repeats at most 10,000 rounds.'],
      ['error', 'repeat_delay_too_long', 'The wait between rounds is at most 24 hours.'],
      ['error', 'repeat_limit_zero', 'A limit of 0 would stop the session before it starts. Leave it empty for no limit.'],
      ['error', 'repeat_with_cards', 'A flow with a step that runs once per card cannot repeat: its rounds already go on while cards are left.'],
    ]);
  });

  it('refuses a break rule that names a node the flow does not have', () => {
    const res = validateFlowDiagnostics(graph({ mode: { kind: 'rounds', count: 3 }, rules: [{ when: 'round >= 2', ends: 'session' }, { when: 'trader.verdict == "fail"', ends: 'round' }] }), { agents });
    expect(res.valid).toBe(false);
    expect(codes(res)).toEqual([['error', 'break_rule_name', "Rule 2: No agent or code node 'trader' is in this flow, or it is switched off"]]);
    // A node that is switched off gives no value either.
    expect(codes(validateFlowDiagnostics(graph({ mode: { kind: 'once' }, rules: [{ when: 'risk.verdict == "fail"', ends: 'session' }] }), { agents, disabledNodes: new Set(['risk']) })))
      .toEqual([['error', 'break_rule_name', "Rule 1: No agent or code node 'risk' is in this flow, or it is switched off"]]);
  });
});

describe('handoffs to the next round and talk lines (twin of custom_turns, the shared cases)', () => {
  // `tests/fixtures/next-round-cases.json` is the file the engine's test reads too; its `about` says how a case is read.
  const object = (value: unknown): Record<string, unknown> => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
    return Object.fromEntries(Object.entries(value));
  };
  const texts = (value: unknown): string[] => {
    if (!Array.isArray(value) || value.some((v) => typeof v !== 'string')) throw new Error(`not a list of texts: ${JSON.stringify(value)}`);
    return value.map(String);
  };
  const pairs = (value: unknown): (readonly [string, string])[] => {
    if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
    return value.map((item) => {
      const [a = '', b = '', ...rest] = texts(item);
      if (rest.length > 0) throw new Error(`not a pair: ${JSON.stringify(item)}`);
      return [a, b] as const;
    });
  };
  const edgeOf = (link: unknown): FlowEdge => {
    const [from = '', to = '', how] = texts(link);
    const base: FlowEdge = { id: `${from}>${to}`, source_node: from, source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: how === 'LoopBack' ? 'LoopBack' : 'Forward' };
    switch (how) {
      case undefined:
      case 'LoopBack':
        return base;
      case 'OutputHandoff':
      case 'Conversation':
      case 'NextRound':
        return { ...base, interaction: how };
      default:
        throw new Error(`not an edge interaction: ${how}`);
    }
  };
  const fixture = object(JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'next-round-cases.json'), 'utf8')));
  const cases = (Array.isArray(fixture['cases']) ? fixture['cases'] : []).map(object);

  it.each(cases.map((c) => [String(c['name']), c] as const))('%s', (_name, c) => {
    const inputs = object(c['inputs']);
    const turns = pairs(c['steps']).map(([id, title], i) => {
      const given = id in inputs ? texts(inputs[id]).map((source) => ({ mode: 'whole' as const, source })) : [];
      return makeTurn(id, i + 1, given.length > 0 ? { title, inputs: given } : { title });
    });
    const nodes = pairs(c['nodes']).map(([id, step]) => makeAgentNode(id, 'writer', step, id));
    const edges = (Array.isArray(c['edges']) ? c['edges'] : []).map(edgeOf);
    const graph: FlowGraph = { id: 'f', name: 'F', description: '', nodes, edges, ui_meta: { is_template: false, turns } };
    expect(validateFlowGraph(graph).some((e) => 'UnguardedCycle' in e)).toBe(c['cycle']);
    for (const [step, want] of Object.entries(object(c['last']))) {
      expect(stepLastNodes(graph, step, () => false).map((n) => n.id)).toEqual(texts(want));
    }
    const unused = validateFlowDiagnostics(graph).warnings.filter((d) => d.code === 'step_input_unused').map((d) => [d.turn_id ?? '', d.message]);
    expect(unused).toEqual(pairs(c['unused']).map(([step, message]) => [step, message]));
  });
});

describe('validateFlowDiagnostics before and after marks (twin of mixed_flow::mixed_step_problems)', () => {
  const MIXED_CODES = new Set(['segment_without_cards', 'segment_on_card_step', 'segment_before_misplaced', 'segment_after_misplaced', 'segment_skippable', 'after_cadence_without_after']);
  const shared: unknown = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'mixed-flow-cases.json'), 'utf8'));
  const cases = typeof shared === 'object' && shared !== null && 'problems' in shared && Array.isArray(shared.problems) ? shared.problems : [];
  const asCase = (item: unknown): { readonly turns: FlowTurnDef[]; readonly problems: unknown[] } => {
    if (typeof item !== 'object' || item === null || !('turns' in item) || !('problems' in item) || !Array.isArray(item.turns) || !Array.isArray(item.problems)) throw new Error('a case has turns and problems');
    return { turns: item.turns.map((t, i) => parseFlowTurnDef(t, `turns[${String(i)}]`)), problems: item.problems };
  };
  const pick = (list: readonly ValidationDiagnostic[]): ValidationDiagnostic[] => list.filter((d) => MIXED_CODES.has(d.code));

  it.each(cases.map(asCase))('reports each error and warning of shared case %# on its step', ({ turns, problems }) => {
    const nodes = [makeNode('start', 'Start', { Start: {} }), ...turns.map((t) => makeAgentNode(`a_${t.id}`, 'writer', t.id, t.id))];
    const res = validateFlowDiagnostics({ id: 'f', name: 'F', description: '', nodes, edges: [], ui_meta: { is_template: false, turns } });
    const bySeverity = (severity: string): unknown[] => problems.filter((p) => typeof p === 'object' && p !== null && 'severity' in p && p.severity === severity);
    expect(pick(res.errors)).toEqual(bySeverity('error'));
    expect(pick(res.warnings)).toEqual(bySeverity('warning'));
  });
});

describe('flow steps (twin of subflow_validation, the shared cases)', () => {
  // `tests/fixtures/subflow-validation-cases.json` is the file the engine's test reads too; its `about` says how a case is read.
  const object = (value: unknown): Record<string, unknown> => {
    if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
    return Object.fromEntries(Object.entries(value));
  };
  const list = (value: unknown): readonly unknown[] => {
    if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
    return value;
  };
  const text = (value: unknown): string => {
    if (typeof value !== 'string') throw new Error(`not text: ${JSON.stringify(value)}`);
    return value;
  };
  const fixture = object(JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'subflow-validation-cases.json'), 'utf8')));
  const defaults = object(fixture['defaults']);
  const graphCodes = new Set(list(fixture['graph_codes']));
  const expand = (key: string, own: unknown): FlowConfigFile => {
    const id = key.split('@')[0] ?? key;
    const flow: Record<string, unknown> = { ...object(defaults['flow']), flow_id: id, name: id, ...object(own) };
    for (const [field, base, idField, nameField] of [['turns', 'step', 'id', 'title'], ['agents', 'node', 'node_id', 'label'], ['subflow_nodes', 'node', 'node_id', 'label']] as const) {
      const items = flow[field];
      if (items !== undefined) flow[field] = list(items).map(object).map((item) => ({ ...object(defaults[base]), [nameField]: item[idField], ...item }));
    }
    return parseFlowConfigFile(flow, key);
  };
  // The editor says more than the engine about a talk line's bad end: that sentence is not compared.
  const row = (code: string, node: string, message: string): string => [code, node, code === 'invalid_talk_line_endpoint' ? '' : message].join(' | ');
  const rows = (found: readonly ValidationDiagnostic[]): string[] => found.map((d) => row(d.code, d.node_id ?? '', d.message)).sort();
  const wanted = (value: unknown): string[] => list(value ?? []).map(object).map((d) => row(text(d['code']), text(d['node_id']), text(d['message']))).sort();

  it('finds what the engine finds in every case, with the same codes, nodes and sentences', () => {
    const cases = list(fixture['cases']).map(object);
    expect(cases.length).toBeGreaterThanOrEqual(10);
    for (const one of cases) {
      const about = text(one['about']);
      const flows = new Map(Object.entries(object(one['flows'])).map(([key, own]) => [key, expand(key, own)]));
      const root = flows.get(text(one['root']));
      if (root === undefined) throw new Error(`no root flow: ${about}`);
      const load = (id: string, pinned: number | null): FlowConfigFile | undefined => (pinned !== null ? flows.get(`${id}@${String(pinned)}`) : undefined) ?? flows.get(id);
      const tree = validateSubflowTree(root, load);
      if (one['warnings'] !== undefined) expect(rows(subflowGivenWarnings(root, load)), `warnings: ${about}`).toEqual(wanted(one['warnings']));
      expect(rows(tree), `tree: ${about}`).toEqual(wanted(one['tree']));
      const graph = validateFlowDiagnostics(turnRoundFlowEngine.compileConfigToGraph(root));
      expect(rows([...graph.errors, ...graph.warnings].filter((d) => graphCodes.has(d.code))), `graph: ${about}`).toEqual(wanted(one['graph']));
      if (one['uses'] !== undefined) expect(flowUses(root).map((u) => [u.node_id, u.flow_id, u.pinned_version]), `uses: ${about}`).toEqual(one['uses']);
    }
  });

  it('reports what the flow takes and returns and the names its flow steps read, as the engine does', () => {
    const given = (name: string, source: string): unknown => ({ name, value: { from: 'context', source } });
    const flow = expand('flw_a', {
      turns: [{ id: 't1' }],
      interface: {
        takes: [{ name: 'way', field_type: 'text' }],
        returns: [{ name: 'art', source: 'ghost.text', field_type: 'text' }, { name: 'pic', source: 's1.picture', field_type: 'text' }],
      },
      subflow_nodes: [{
        node_id: 's1', label: 'Art', flow_id: 'flw_b', turn_id: 't1',
        input_template: 'Draw {input} {given.way} {s1.status} {given.size} {ghost.text} {not a name} {writer}',
        given_bindings: [given('w', 'given.way'), given('s', 'given.size')],
      }],
    });
    const codes = new Set(['subflow_input_ref_invalid', 'subflow_given_invalid', 'flow_return_source_invalid']);
    const graph = validateFlowDiagnostics(turnRoundFlowEngine.compileConfigToGraph(flow));
    const ghost = "No agent or code node 'ghost' is in this flow, or it is switched off";
    expect(rows(graph.errors.filter((d) => codes.has(d.code)))).toEqual([
      row('subflow_input_ref_invalid', 's1', "'Art' hands its flow '{given.size}': This flow does not take a value 'size'."),
      row('subflow_input_ref_invalid', 's1', `'Art' hands its flow '{ghost.text}': ${ghost}.`),
      row('subflow_input_ref_invalid', 's1', "'Art' hands its flow '{writer}': 'writer' needs a part after a dot: a field, text, verdict or findings."),
      row('subflow_given_invalid', 's1', "'Art' hands 's': This flow does not take a value 'size'."),
      row('flow_return_source_invalid', '', `This flow returns 'art': ${ghost}.`),
    ].sort());
  });

  it('takes a flow step that returns cards as the source of a fan-out, as the engine does', () => {
    const fannedFrom = (output_kind: OutputKind): string[] => {
      const kind: NodeKind = { SubFlow: { flow_id: 'flw_plan', output_kind } };
      const plan: FlowNode = { ...makeNode('plan', 'Plan', kind), ui_meta: { turn_id: 't1' } };
      const edge: FlowEdge = { id: 'e1', source_node: 'plan', source_port: 'out', target_node: 'worker', target_port: 'in', kind: 'Forward', fan_out: true };
      const graph: FlowGraph = { id: 'f', name: 'F', description: '', nodes: [plan, makeAgentNode('worker', 'writer', 't1')], edges: [edge], ui_meta: { is_template: false, turns: [makeTurn('t1', 1)] } };
      return validateFlowDiagnostics(graph).errors.filter((d) => d.code === 'invalid_fan_out_source').map((d) => d.node_id ?? '');
    };
    expect([fannedFrom('Cards'), fannedFrom('Text')]).toEqual([[], ['plan']]);
  });
});

describe('validateFlowDiagnostics flow steps and loop conditions (twin of flow_validation)', () => {
  it("counts a flow step toward its step's output and lets a condition inside its loop go without a default", () => {
    const agents = [makeAgentProfile('agt_text', 'Writer', 'ClaudeCode', { kind: 'text', expected_files: [] })];
    const start = makeNode('start', 'Start', { Start: {} });
    const found = (graph: FlowGraph, code: string): Array<string | null> => validateFlowDiagnostics(graph, { agents }).errors.filter((d) => d.code === code).map((d) => d.node_id ?? null);
    const mismatches = (kind: OutputKind | null): number => {
      const art: FlowNode[] = kind !== null ? [{ ...makeNode('art', 'Art', { SubFlow: { flow_id: 'flw_child', output_kind: kind } }), ui_meta: { turn_id: 't1' } }] : [];
      const turns = [makeTurn('t1', 1, { output_name: 'art', output_kind: 'Asset' })];
      return found({ id: 'f', name: 'F', description: '', nodes: [start, makeAgentNode('writer', 'agt_text', 't1'), ...art], edges: [], ui_meta: { is_template: false, turns } }, 'turn_incompatible_output').length;
    };
    const kinds: Array<OutputKind | null> = [null, 'Code', 'Asset'];
    expect(kinds.map(mismatches)).toEqual([1, 1, 0]);

    const loop: FlowNode = { ...makeLoopControllerNode('loop1'), ui_meta: { turn_id: 't2', loop_member_ids: ['dev', 'qa'] } };
    const members = ['dev', 'qa'].map((id) => makeAgentNode(id, 'agt_text', 't2'));
    const edge = (id: string, to: string, when: string): FlowEdge => ({ id, source_node: 'dev', source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward', when });
    const branches = (edges: FlowEdge[]): Array<string | null> => found({ id: 'f', name: 'F', description: '', nodes: [start, loop, ...members, makeAgentNode('post', 'agt_text', 't3')], edges, ui_meta: { is_template: false, turns: [makeTurn('t2', 2), makeTurn('t3', 3)] } }, 'non_exhaustive_conditional_branches');
    const inside = edge('e_dev_qa', 'qa', 'output.open == true');
    expect([branches([inside]), branches([inside, edge('e_out', 'post', 'output.open == false')])]).toEqual([[], ['dev']]);
  });
});

describe('modelSupportsVision and reviewer_model_lacks_vision warning', () => {
  const harness: HarnessDescriptor = {
    harness_id: 'LocalCli', harness_class: 'LocalCliHarness', display_name: 'LocalCli', binary_name: 'localcli',
    capabilities: {}, commands: [],
    models: [
      { id: 'blind-model', label: 'Blind', efforts: [], supports_vision: false },
      { id: 'vision-model', label: 'Vision', efforts: [], supports_vision: true },
      { id: 'unset-model', label: 'Unset', efforts: [] },
    ],
  };

  it('resolves supports_vision from merged catalog entries before descriptor models', () => {
    const entries: CatalogModelEntry[] = [
      { model: { id: 'blind-model', label: 'User Vision', efforts: [], supports_vision: true }, provenance: 'user' },
      { model: { id: 'cli-blind', label: 'CLI Blind', efforts: [], supports_vision: false }, provenance: 'cli' },
      { model: { id: 'removed-blind', label: 'Removed', efforts: [], supports_vision: false }, provenance: 'shipped', removed: true },
    ];
    for (const [id, cat, desc, want] of [
      ['blind-model', null, harness.models, false], ['vision-model', null, harness.models, true],
      ['unset-model', null, harness.models, null], ['unknown-model', entries, harness.models, null],
      [' ', entries, harness.models, null], ['blind-model', entries, harness.models, true],
      ['cli-blind', entries, null, false], ['removed-blind', entries, null, null],
    ] as const) {
      expect(modelSupportsVision(id, cat, desc)).toBe(want);
    }
  });

  it('emits non-blocking reviewer_model_lacks_vision only for active vision-needing agents with supports_vision=false', () => {
    const mkCli = (id: string, name: string, model: string, output_contract: OutputContract, aw?: { max_tries: number; candidate_count: number }): AgentProfile => ({
      ...makeAgentProfile(id, name, 'LocalCli', output_contract),
      runtime: {
        runtime_kind: 'cli_harness', provider: 'LocalCli', model, effort: null, system_prompt: '', main_prompt: 'run',
        tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
        ...(aw !== undefined ? { asset_worker: { ways: ['template'], output_path: 'assets', ...aw } } : {}),
      },
    });
    const agents: AgentProfile[] = [
      mkCli('agt_art_1', 'ArtistOne', 'blind-model', { kind: 'asset', accepted_mimes: [] }, { max_tries: 1, candidate_count: 1 }),
      mkCli('agt_art_tries', 'ArtistTries', 'blind-model', { kind: 'asset', accepted_mimes: [] }, { max_tries: 2, candidate_count: 1 }),
      mkCli('agt_art_cands', 'ArtistCands', 'blind-model', { kind: 'asset', accepted_mimes: [] }, { max_tries: 1, candidate_count: 3 }),
      mkCli('agt_blind', 'BlindReviewer', 'blind-model', { kind: 'verdict' }),
      mkCli('agt_vision', 'VisionReviewer', 'vision-model', { kind: 'verdict' }),
      mkCli('agt_unset', 'UnsetReviewer', 'unset-model', { kind: 'verdict' }),
      mkCli('agt_dev', 'Dev', 'blind-model', { kind: 'code' }),
    ];
    const start = makeNode('start', 'Start', { Start: {} });
    const flowOf = (turns: FlowTurnDef[], nodes: FlowNode[], edges: FlowEdge[] = []): FlowGraph => ({
      id: 'flw_vis', name: 'Vis', description: '', nodes: [start, ...nodes], edges, ui_meta: { is_template: false, turns },
    });
    const edge = (id: string, from: string, to: string): FlowEdge => ({
      id, source_node: from, source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind: 'Forward',
    });
    const verdictNode = (id: string, step: string, label = id): FlowNode => ({
      ...makeAgentNode(id, 'agt_blind', step, label), kind: { Agent: { agent_id: 'agt_blind', overrides: null, output_globs: [], required_output: 'Verdict' } },
    });
    const tArt = makeTurn('t1', 1, { output_name: 'art', output_kind: 'Asset' });
    const cases: ReadonlyArray<readonly [string, FlowGraph, readonly string[]]> = [
      ['direct asset edge', flowOf([tArt, makeTurn('t2', 2, { output_kind: 'Verdict' })], [makeAgentNode('art', 'agt_art_1', 't1'), makeAgentNode('rev', 'agt_blind', 't2', 'ArtRev')], [edge('e1', 'art', 'rev')]), ['rev']],
      ['vision=true/unset silent', flowOf([tArt, makeTurn('t2', 2, { output_kind: 'Verdict' })], [makeAgentNode('art', 'agt_art_1', 't1'), makeAgentNode('ok', 'agt_vision', 't2'), makeAgentNode('un', 'agt_unset', 't2')], [edge('e1', 'art', 'ok'), edge('e2', 'art', 'un')]), []],
      ['requires asset step', flowOf([tArt, makeTurn('t2', 2, { output_kind: 'Verdict', requires: ['t1'] })], [makeAgentNode('art', 'agt_art_1', 't1'), makeAgentNode('rev', 'agt_blind', 't2', 'StepRev')]), ['rev']],
      ['adviser on asset gate', flowOf([makeTurn('tg', 2, { output_kind: 'Asset', step_mode: 'per_card_loop', gate: { kind: 'approve_card' } })], [makeAgentNode('art', 'agt_art_1', 'tg'), verdictNode('adv', 'tg', 'AssetAdviser')]), ['adv']],
      ['adviser on code gate silent', flowOf([makeTurn('tg', 2, { output_kind: 'Code', step_mode: 'per_card_loop', gate: { kind: 'approve_card' } })], [makeAgentNode('dev', 'agt_dev', 'tg'), verdictNode('adv', 'tg')]), []],
      ['self-reviewing workers vs 1x1', flowOf([tArt], [makeAgentNode('w1', 'agt_art_1', 't1'), makeAgentNode('w2', 'agt_art_tries', 't1', 'TriesWorker'), makeAgentNode('w3', 'agt_art_cands', 't1', 'CandsWorker')]), ['w2', 'w3']],
    ];
    for (const [label, g, expected] of cases) {
      const res = validateFlowDiagnostics(g, { agents, harnesses: [harness] });
      expect(res.errors.some((e) => e.code === REVIEWER_MODEL_LACKS_VISION_CODE), label).toBe(false);
      const warns = res.warnings.filter((w) => w.code === REVIEWER_MODEL_LACKS_VISION_CODE);
      expect(warns.map((w) => w.node_id), label).toEqual(expected);
      for (const w of warns) expect(w.message, label).toMatch(/agent '.+'\) uses model 'blind-model'/);
    }
    const suppressed = validateFlowDiagnostics(cases[0]![1], {
      agents, harnesses: [harness],
      catalogEntries: { LocalCli: [{ model: { id: 'blind-model', label: 'Patched', efforts: [], supports_vision: true }, provenance: 'user' }] },
    });
    expect(suppressed.warnings.filter((w) => w.code === REVIEWER_MODEL_LACKS_VISION_CODE)).toEqual([]);
  });
});

// A Code node's program and the loop that stops on its fields, as `flow_engine::flow_validation` says them.
describe('validateFlowDiagnostics code programs (twin of flow_validation)', () => {
  it('refuses a bad program, a long timeout and a kept variable name, and warns on a loop field the code does not declare', () => {
    const fetch: FlowNode = {
      ...makeNode('fetch', 'Fetch one', {
        Code: {
          language: 'Python', script: '', output_kind: 'Data', timeout_secs: 3601, env_names: ['prometheon_in_n'],
          data_fields: [{ name: 'step', field_type: 'number' }],
          program: { file: '../loop.py', inputs: [{ name: 'n' }, { name: 'n' }] },
        },
      }),
      ui_meta: { turn_id: 't1', parent_loop_id: 'loop1' },
    };
    const policy = { max_iterations: 7, max_duration_ms: null, max_loop_tokens: null, max_run_tokens: null, break_on_quota_warning: false, until_data: [], exit_when: 'output.stepp > 5 or output.step > 9' };
    const loop: FlowNode = { ...makeNode('loop1', 'Fetch', { LoopController: { policy } }), ui_meta: { turn_id: 't1' } };
    const res = validateFlowDiagnostics({
      id: 'f', name: 'F', description: '', edges: [],
      nodes: [makeNode('start', 'Start', { Start: {} }), loop, fetch],
      ui_meta: { is_template: false, turns: [makeTurn('t1', 1, { title: 'Fetch' })] },
    });
    const pick = (list: readonly ValidationDiagnostic[], codes: readonly string[]): string[][] =>
      list.filter((d) => codes.includes(d.code)).map((d) => [d.code, d.node_id ?? '', d.turn_id ?? '', d.message]);
    expect(pick(res.errors, ['invalid_code_timeout', 'invalid_code_env_name', 'code_program_path_invalid', 'code_input_invalid'])).toEqual([
      ['invalid_code_timeout', 'fetch', 't1', 'Code node timeout_secs must be at most 3600'],
      ['invalid_code_env_name', 'fetch', 't1', "env_names entry 'prometheon_in_n' is kept for the program's inputs"],
      ['code_program_path_invalid', 'fetch', 't1', "Code node 'Fetch one': the program file '../loop.py' must be a relative path inside the project folder"],
      ['code_input_invalid', 'fetch', 't1', "Code node 'Fetch one' names the input 'n' twice"],
    ]);
    expect(pick(res.warnings, ['loop_field_unknown'])).toEqual([
      ['loop_field_unknown', 'loop1', 't1', "Loop 'Fetch' stops on the field 'stepp', which 'Fetch one' does not declare"],
    ]);
  });
});
