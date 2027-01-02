import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  createPluginRegistry,
} from '@prometheon/contracts';
import type {
  AgentConfigFile,
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  FlowNode,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PluginRegistry,
  Session,
} from '@prometheon/contracts';
import {
  deriveEndTerminationTurnId,
  turnRoundFlowEngine,
} from './flowEngineClass';
import { useFlowGraphStore } from './flowGraphStore';
import {
  findBuiltInFlowGraphTemplate,
  listBuiltInFlowConfigDefinitions,
  listBuiltInFlowGraphTemplates,
} from './flowTemplatesLibrary';
import { createHarnessConfigApiClient } from './harnessApiClient';
import {
  createDefinitionRegistry,
  defaultDefinitionRegistry,
  findSecretPatternMatches,
  listBuiltInSessionTemplates,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseAndValidateSessionTemplateJson,
} from './definitionRegistry';
import {
  computeCardWaves,
  getUnmetCardDependencies,
  isFlowCardProducing,
  isKanbanBoardAvailable,
  parseStructuredCardsPayload,
  synchronizeSessionTurnCards,
} from './kanbanRules';
import {
  describeLoopEndCondition,
  evaluateNodeReplacements,
} from './nodeReplacement';
import { createStarterAgents } from './sessionRules';
import { useSessionStore } from './sessionStore';
import { createSpec003ApiClient } from './spec003ApiClient';
import {
  makeExec,
  makeSession,
  makeTurn,
} from './testing/sessionFixtures';

function DummyComponent(): null {
  return null;
}

function makeTestNodePlugin(
  kindTag: NodePlugin['kind'],
  displayName: string,
  factory: (id: NodeId, position: NodePosition) => NodeKind,
): NodePlugin {
  return {
    kind: kindTag,
    displayName,
    description: `${displayName} test plugin`,
    accentClass: 'border-zinc-700',
    createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
      const kind = factory(id, position);
      const ports = createDefaultPortsForKind(kind);
      return {
        id,
        label: displayName,
        position,
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
      };
    },
    getPorts(node: FlowNode) {
      return {
        inputs: node.inputs,
        outputs: node.outputs,
      };
    },
    CardComponent: DummyComponent,
  };
}

function createTestPluginRegistry(): PluginRegistry {
  return createPluginRegistry(
    [
      makeTestNodePlugin('Start', 'Start', () => ({ Start: {} })),
      makeTestNodePlugin('End', 'End', () => ({ End: {} })),
      makeTestNodePlugin('Input', 'Input', () => ({
        Input: { value: { Text: '' } },
      })),
      makeTestNodePlugin('Agent', 'Agent', () => ({
        Agent: {
          agent_id: null,
          overrides: null,
          output_globs: [],
        },
      })),
      makeTestNodePlugin('LoopController', 'Loop', () => ({
        LoopController: {
          policy: {
            max_iterations: 3,
            max_duration_ms: 120_000,
            max_loop_tokens: 50_000,
            max_run_tokens: null,
            break_on_quota_warning: true,
            until_data: [],
          },
        },
      })),
      makeTestNodePlugin('Router', 'Router', () => ({
        Router: {
          route_field: null,
          routes: [],
        },
      })),
    ],
    [],
  );
}

describe('A. Declarative file-based definition loaders, validation & import/export', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('loads built-in agents, flows, and session templates cleanly from bundled definitions', () => {
    const agents = createStarterAgents(1_700_000_000_000);
    expect(agents).toHaveLength(26);
    expect(
      agents.slice(0, 6).every((a) => a.ui_meta?.backing_kind === 'CliHarnessClass'),
    ).toBe(true);
    expect(
      agents.slice(6).every((a) => a.ui_meta?.backing_kind === 'ConfigFile'),
    ).toBe(true);
    const hermesAgent = agents.find((a) => a.id === 'agt_cli_hermes');
    expect(hermesAgent?.name).toBe('Hermes');
    expect(hermesAgent?.ui_meta?.harness_class).toBe('HermesHarness');
    if (hermesAgent?.runtime.runtime_kind === 'cli_harness') {
      const hermesModel = hermesAgent.runtime.model;
      expect(hermesAgent.runtime.provider).toBe('Hermes');
      const hermesHarness = defaultDefinitionRegistry.getHarness('Hermes');
      expect(hermesHarness?.models.some((m) => m.id === hermesModel)).toBe(true);
    }

    const breaker = defaultDefinitionRegistry
      .listAgents()
      .find((a) => a.id === 'agt_starter_breaker');
    expect(breaker?.output_contract).toEqual({ kind: 'code', check_command: null });
    expect(breaker?.budgets.max_consults).toBe(0);
    expect(breaker?.ui_meta?.backing_kind).toBe('ConfigFile');
    expect(breaker?.ui_meta?.category).toBe('Qa');
    if (breaker?.runtime.runtime_kind === 'cli_harness') {
      for (const prompt of [breaker.runtime.system_prompt, breaker.runtime.main_prompt]) {
        expect(prompt).toContain('at most 8 ');
        expect(prompt).toContain('acceptance criteria');
        expect(prompt).toContain('public interfaces');
      }
      expect(breaker.runtime.main_prompt).toContain('never edit implementation code');
    } else {
      expect.unreachable('breaker must run on a CLI harness');
    }

    const flowDefs = listBuiltInFlowConfigDefinitions('/tmp/custom-repo');
    expect(flowDefs.map((d) => d.flow_id)).toEqual([
      'tpl_software_factory',
      'tpl_research_then_build',
      'tpl_build_then_release_notes',
      'tpl_small_fix',
      'tpl_nano_banana_studio',
      'tpl_review_my_code',
      'tpl_code_qa_loop',
      'tpl_research_report',
      'tpl_direct_cli_harness',
      'flw_single_agent',
      'tpl_parallel_fanout',
      'tpl_bounded_loop',
      'tpl_image_assets',
      'tpl_tool_assets',
      'tpl_marketing',
      'tpl_game_studio',
      'tpl_game_studio_loop',
      'tpl_game_dev',
      'tpl_calculator_tdd',
      'tpl_release_notes_git',
      'tpl_pokemon_team',
      'tpl_plain_words',
      'tpl_picture_page',
      'tpl_converter_board',
      'tpl_blender_scene',
    ]);
    for (const def of flowDefs) {
      const wsInput = def.inputs.find((i) => i.media_kind === 'Workspace');
      if (wsInput !== undefined && wsInput.value !== 'Skip' && 'Workspace' in wsInput.value) {
        expect(wsInput.value.Workspace.repo_root).toBe('/tmp/custom-repo');
      }
    }

    const sessionTemplates = listBuiltInSessionTemplates();
    expect(sessionTemplates.map((t) => t.template_id)).toEqual([
      'tpl_session_software_factory',
      'tpl_session_code_verification',
      'tpl_session_direct_harness',
    ]);
    expect(
      sessionTemplates.find((t) => t.template_id === 'tpl_session_software_factory')
        ?.has_cards_contract,
    ).toBe(true);
    expect(
      sessionTemplates.find((t) => t.template_id === 'tpl_session_code_verification')
        ?.has_cards_contract,
    ).toBe(false);
    expect(
      sessionTemplates.find((t) => t.template_id === 'tpl_session_direct_harness')
        ?.has_cards_contract,
    ).toBe(false);
  });

  it('validates custom agent, flow, and session template JSONs and rejects secrets, bad schemas, and End edges', () => {
    const customAgentJson = JSON.stringify({
      schema_version: 1,
      agent_id: 'agt_custom_reviewer',
      name: 'Security Reviewer',
      role: 'Security Auditor',
      category: 'Qa',
      backing_kind: 'ConfigFile',
      harness_class: 'CodexHarness',
      provider: 'Codex',
      model: 'gpt-5.4',
      effort: 'High',
      system_prompt: 'Audit security boundaries.',
      main_prompt: 'Audit {{brief}}',
      output_contract: { kind: 'verdict' },
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      fallback_models: [],
      fallback_when_judging: false,
      capabilities: ['slash-commands'],
      budgets: { timeout_secs: 180, max_turns: 6, max_consults: 2 },
    });
    const validAgent = parseAndValidateAgentConfigJson(customAgentJson, 12345);
    expect(validAgent.ok).toBe(true);
    if (validAgent.ok) {
      expect(validAgent.profile.id).toBe('agt_custom_reviewer');
      expect(validAgent.profile.created_at_utc_ms).toBe(12345);
      expect(validAgent.profile.output_contract.kind).toBe('verdict');
      expect(validAgent.config.effort).toBe('high');
    }

    const unknownHarness = parseAndValidateAgentConfigJson(
      JSON.stringify({
        ...JSON.parse(customAgentJson),
        provider: 'MysteryCli',
      }),
    );
    expect(unknownHarness.ok).toBe(false);
    if (!unknownHarness.ok) {
      expect(unknownHarness.errors.some((e) => e.includes('MysteryCli') && e.includes('Codex'))).toBe(true);
    }

    const badAgent = parseAndValidateAgentConfigJson(
      JSON.stringify({
        ...JSON.parse(customAgentJson),
        schema_version: 2,
        harness_class: 'ClaudeCodeHarness',
        system_prompt: 'Use sk-ant-a1a1a1a1a1a1a1a1a1a1',
      }),
    );
    expect(badAgent.ok).toBe(false);
    if (!badAgent.ok) {
      expect(badAgent.errors[0]).toContain('sk-*');
    }

    const mismatchHarness = parseAndValidateAgentConfigJson(
      JSON.stringify({
        ...JSON.parse(customAgentJson),
        schema_version: 2,
        harness_class: 'ClaudeCodeHarness',
      }),
    );
    expect(mismatchHarness.ok).toBe(false);
    if (!mismatchHarness.ok) {
      expect(mismatchHarness.errors.some((e) => e.includes('schema_version'))).toBe(true);
      expect(mismatchHarness.errors.some((e) => e.includes('harness_class'))).toBe(true);
    }

    const validFlowJson = JSON.stringify({
      schema_version: 1,
      flow_id: 'flow_custom_pipeline',
      name: 'Custom Pipeline',
      description: 'Valid custom pipeline',
      is_template: false,
      template_badge: null,
      engine_class: 'TurnRoundFlowEngine',
      start_node: { node_id: 'node-start', label: 'Start', position: { x: 40, y: 200 } },
      end_node: { node_id: 'node-end', label: 'End', position: { x: 800, y: 200 } },
      rounds: [{ id: 'round_1', order_index: 1, short_label: 'R1', title: 'Round 1', turn_ids: ['turn_1'], auto_advance: true }],
      turns: [{ id: 'turn_1', order_index: 1, title: '1 Build', description: 'Build step' }],
      inputs: [
        {
          node_id: 'in-1',
          label: 'Prompt',
          media_kind: 'Text',
          value: { Text: 'Run build' },
          turn_id: 'turn_1',
          position: { x: 200, y: 200 },
        },
      ],
      agents: [
        {
          node_id: 'agt-1',
          label: 'Worker',
          agent_id: 'agt_starter_backend',
          agent_name: 'Backend Dev',
          agent_role: 'Backend Engineer',
          cli_bin: 'codex',
          args_template: ['--prompt', '{{prompt}}'],
          prompt_template: '{{prompt}}',
          output_kind: 'Code',
          turn_id: 'turn_1',
          round_id: 'round_1',
          parent_loop_id: null,
          gate_role: null,
          consult_agent_names: null,
          output_globs: ['src/**/*.rs'],
          position: { x: 520, y: 200 },
        },
      ],
      loops: [],
      connections: [
        {
          id: 'e1',
          from_node: 'in-1',
          from_port: 'out',
          to_node: 'agt-1',
          to_port: 'prompt',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    });
    const validFlow = parseAndValidateFlowConfigJson(validFlowJson);
    expect(validFlow.ok).toBe(true);
    if (validFlow.ok) {
      const worker = validFlow.graph.nodes.find((n) => n.id === 'agt-1');
      if (worker !== undefined && 'Harness' in worker.kind) {
        expect(worker.kind.Harness.output_globs).toEqual(['src/**/*.rs']);
      }
    }

    const flowWithEndEdge: FlowConfigFile = validFlow.ok
      ? {
          ...validFlow.config,
          connections: [
            ...validFlow.config.connections,
            {
              id: 'bad-end-edge',
              from_node: 'agt-1',
              from_port: 'text',
              to_node: 'node-end',
              to_port: 'in',
              kind: 'Forward',
              interaction: 'OutputHandoff',
            },
          ],
        }
      : (() => {
          throw new Error('Expected validFlow.ok to be true');
        })();
    const rejectedFlow = parseAndValidateFlowConfigJson(
      JSON.stringify(flowWithEndEdge),
    );
    expect(rejectedFlow.ok).toBe(false);
    if (!rejectedFlow.ok) {
      expect(rejectedFlow.errors.some((e) => e.includes('End'))).toBe(true);
    }

    const customSessionJson = JSON.stringify({
      schema_version: 1,
      template_id: 'tpl_session_custom_cards',
      name: 'Custom Card Session',
      description: 'Derives has_cards_contract from bound agent contract',
      flow_id: null,
      delivery_policy: 'AfterFinalTurn',
      commit_author_mode: 'KeepAgentName',
      yolo_default: false,
      turns: [
        {
          id: 't1',
          order_index: 1,
          round: 1,
          title: 'Plan',
          requires: 'Brief',
          output_spec: { requirement: 'Required', expected_kind: 'Any', description: 'Plan' },
          human_gate: false,
          loop_label: null,
          agent_ids: ['agt_starter_pm'],
        },
      ],
    });
    const starterAgents = createStarterAgents();
    const sessionDoc = parseAndValidateSessionTemplateJson(
      customSessionJson,
      starterAgents,
    );
    expect(sessionDoc.ok).toBe(true);
    if (sessionDoc.ok) {
      expect(sessionDoc.document.has_cards_contract).toBe(true);
    }

    const sessionWithSecret = parseAndValidateSessionTemplateJson(
      customSessionJson.replace('Brief', 'OPENAI_API_KEY=a1a1a1a1a1a1a1a1'),
    );
    expect(sessionWithSecret.ok).toBe(false);
  });

  it('enforces ID grammar, generic sk-* secrets, engine_class, referential integrity, and runtime DefinitionRegistry extensibility', () => {
    // 1. Strict ID grammar (disallows ".") & generic sk-* secret detection
    const validAgentTemplate = {
      schema_version: 1,
      agent_id: 'agt_backlog_architect',
      name: 'Backlog Architect',
      role: 'Decomposition Planner',
      category: 'Product',
      backing_kind: 'ConfigFile',
      harness_class: 'ClaudeCodeHarness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Emit structured Kanban cards.',
      main_prompt: '{{brief}}',
      output_contract: { kind: 'cards' },
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      fallback_models: [],
      fallback_when_judging: false,
      capabilities: ['structured-cards'],
      budgets: { timeout_secs: 240, max_turns: 8, max_consults: 2 },
    };

    const dotAgentId = parseAndValidateAgentConfigJson(
      JSON.stringify({ ...validAgentTemplate, agent_id: 'agt.with.dot' }),
    );
    expect(dotAgentId.ok).toBe(false);

    const genericSkAgent = parseAndValidateAgentConfigJson(
      JSON.stringify({
        ...validAgentTemplate,
        system_prompt: 'Embedded key sk-live-a1a1a1a1a1a1a1a1a1a1 should be rejected',
      }),
    );
    expect(genericSkAgent.ok).toBe(false);
    if (!genericSkAgent.ok) {
      expect(genericSkAgent.errors[0]).toContain('sk-*');
    }

    const secretCases: readonly (readonly [string, boolean])[] = [
      ['OPENAI_API_KEY', false],
      ['Never print ANTHROPIC_API_KEY or GEMINI_API_KEY', false],
      ['{"env_names":["OPENAI_API_KEY","ANTHROPIC_API_KEY"]}', false],
      ['OPENAI_API_KEY=', false],
      ['{"OPENAI_API_KEY":""}', false],
      ['{"prompt":"OPENAI_API_KEY=","name":"ok"}', false],
      ['OPENAI_API_KEY=a1a1a1a1a1a1a1a1', true],
      ['ANTHROPIC_API_KEY: a1a1a1a1a1a1a1a1', true],
      ['{"GEMINI_API_KEY":"a1a1a1a1a1a1a1a1"}', true],
      ['sk-a1a1a1a1a1a1a1a1a1a1', true],
    ];
    for (const [sample, refused] of secretCases) {
      expect(findSecretPatternMatches(sample).length > 0, sample).toBe(refused);
    }
    const bareEnvAgent = parseAndValidateAgentConfigJson(
      JSON.stringify({
        ...validAgentTemplate,
        system_prompt: 'Never print ANTHROPIC_API_KEY',
        env_names: ['OPENAI_API_KEY'],
      }),
    );
    expect(bareEnvAgent.ok).toBe(true);

    const baseFlowConfig: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'tpl_custom_factory',
      name: 'Custom Cards Factory',
      description: 'Runtime-registered custom factory using a custom cards agent',
      is_template: true,
      template_badge: 'Custom Factory',
      engine_class: 'TurnRoundFlowEngine',
      start_node: { node_id: 'node-start', label: 'Start', position: { x: 40, y: 200 } },
      end_node: { node_id: 'node-end', label: 'End', position: { x: 1000, y: 200 } },
      rounds: [
        {
          id: 'round_1',
          order_index: 1,
          short_label: 'R1',
          title: 'Plan & Build',
          turn_ids: ['turn_1_plan'],
          auto_advance: true,
        },
      ],
      turns: [
        {
          id: 'turn_1_plan',
          order_index: 1,
          title: '1 Plan',
          description: 'Produce cards',
        },
      ],
      inputs: [
        {
          node_id: 'in-ws',
          label: 'Workspace',
          media_kind: 'Workspace',
          value: {
            Workspace: {
              repo_root: '.',
              commit_sha: 'HEAD',
              hidden_ref: 'HEAD',
              diff_asset: null,
            },
          },
          turn_id: 'turn_1_plan',
          position: { x: 200, y: 200 },
        },
      ],
      agents: [
        {
          node_id: 'agt-architect',
          label: 'Backlog Architect',
          agent_id: 'agt_backlog_architect',
          turn_id: 'turn_1_plan',
          round_id: 'round_1',
          parent_loop_id: 'loop-plan',
          gate_role: null,
          consult_agent_names: null,
          output_globs: null,
          position: { x: 520, y: 200 },
        },
      ],
      loops: [
        {
          node_id: 'loop-plan',
          label: 'plan-loop',
          turn_id: 'turn_1_plan',
          round_id: 'round_1',
          member_node_ids: ['agt-architect'],
          policy: {
            max_iterations: 2,
            max_duration_ms: 60_000,
            max_loop_tokens: 20_000,
            max_run_tokens: null,
            break_on_quota_warning: true,
            until_data: [],
          },
          position: { x: 460, y: 120 },
        },
      ],
      connections: [
        {
          id: 'e-ws-agt',
          from_node: 'in-ws',
          from_port: 'out',
          to_node: 'agt-architect',
          to_port: 'workspace',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };

    // 2. Flow validation rejections: flow_id with ".", generic sk-*, bad engine_class, dangling refs & knownAgents
    const dotFlow = parseAndValidateFlowConfigJson(
      JSON.stringify({ ...baseFlowConfig, flow_id: 'tpl.bad.dot' }),
    );
    expect(dotFlow.ok).toBe(false);

    const secretFlow = parseAndValidateFlowConfigJson(
      JSON.stringify({
        ...baseFlowConfig,
        description: 'Contains sk-live-a1a1a1a1a1a1a1a1a1a1',
      }),
    );
    expect(secretFlow.ok).toBe(false);
    if (!secretFlow.ok) {
      expect(secretFlow.errors[0]).toContain('sk-*');
    }

    const badEngine = parseAndValidateFlowConfigJson(
      JSON.stringify({ ...baseFlowConfig, engine_class: 'LegacyEngine' }),
    );
    expect(badEngine.ok).toBe(false);
    if (!badEngine.ok) {
      expect(badEngine.errors.some((e) => e.includes('engine_class'))).toBe(true);
    }

    const danglingRoundTurn = parseAndValidateFlowConfigJson(
      JSON.stringify({
        ...baseFlowConfig,
        rounds: [
          {
            id: 'round_1',
            order_index: 1,
            short_label: 'R1',
            title: 'Round 1',
            turn_ids: ['missing_turn'],
            auto_advance: true,
          },
        ],
      }),
    );
    expect(danglingRoundTurn.ok).toBe(false);
    if (!danglingRoundTurn.ok) {
      expect(danglingRoundTurn.errors.some((e) => e.includes('missing_turn'))).toBe(true);
    }

    const danglingAgentRefs = parseAndValidateFlowConfigJson(
      JSON.stringify({
        ...baseFlowConfig,
        inputs: [{ ...baseFlowConfig.inputs[0]!, turn_id: 'no_input_turn' }],
        agents: [
          {
            ...baseFlowConfig.agents[0]!,
            turn_id: 'no_agent_turn',
            round_id: 'no_agent_round',
            parent_loop_id: 'no_parent_loop',
          },
        ],
        loops: [
          {
            ...baseFlowConfig.loops[0]!,
            turn_id: 'no_loop_turn',
            round_id: 'no_loop_round',
            member_node_ids: ['no_member_agent'],
          },
        ],
      }),
    );
    expect(danglingAgentRefs.ok).toBe(false);
    if (!danglingAgentRefs.ok) {
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_input_turn'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_agent_turn'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_agent_round'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_parent_loop'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_loop_turn'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_loop_round'))).toBe(true);
      expect(danglingAgentRefs.errors.some((e) => e.includes('no_member_agent'))).toBe(true);
    }

    const starterOnly = createStarterAgents(1_700_000_000_000);
    const missingKnownAgent = parseAndValidateFlowConfigJson(
      JSON.stringify(baseFlowConfig),
      { knownAgents: starterOnly },
    );
    expect(missingKnownAgent.ok).toBe(false);
    if (!missingKnownAgent.ok) {
      expect(missingKnownAgent.errors.some((e) => e.includes('agt_backlog_architect'))).toBe(true);
    }

    // 3. Runtime DefinitionRegistry registration & discovery with zero code changes
    const registry = createDefinitionRegistry();
    expect(registry.listAgents()).toHaveLength(26);
    expect(registry.listFlowTemplates()).toHaveLength(25);
    expect(registry.listCreatedFlows()).toHaveLength(0);
    expect(registry.listSessionTemplates()).toHaveLength(3);

    const regAgent = registry.registerAgentJson(
      JSON.stringify(validAgentTemplate),
      1_700_000_000_123,
    );
    expect(regAgent.ok).toBe(true);
    expect(registry.listAgents()).toHaveLength(27);
    expect(
      registry.listAgents().some((a) => a.id === 'agt_backlog_architect'),
    ).toBe(true);
    if (regAgent.ok) {
      const exportedAgentJson = registry.exportAgentJson(regAgent.profile);
      expect(exportedAgentJson).not.toBeNull();
      expect(exportedAgentJson).toContain('agt_backlog_architect');
    }
    const rawCliAgent = registry
      .listAgents()
      .find((a) => a.ui_meta?.backing_kind === 'CliHarnessClass')!;
    expect(registry.exportAgentJson(rawCliAgent)).toBeNull();

    const withKnownNow = parseAndValidateFlowConfigJson(
      JSON.stringify(baseFlowConfig),
      { knownAgents: registry.listAgents() },
    );
    expect(withKnownNow.ok).toBe(true);

    const regTemplate = registry.registerFlowJson(
      JSON.stringify(baseFlowConfig),
      { asTemplate: true },
    );
    expect(regTemplate.ok).toBe(true);
    expect(registry.listFlowTemplates()).toHaveLength(26);
    expect(
      registry.listFlowTemplates().some((g) => g.id === 'tpl_custom_factory'),
    ).toBe(true);
    if (regTemplate.ok) {
      const exportedFlowJson = registry.exportFlowJson(regTemplate.graph, {
        isTemplate: false,
      });
      expect(exportedFlowJson).toContain('"is_template": false');
    }

    const regCreated = registry.registerFlowJson(
      JSON.stringify({
        ...baseFlowConfig,
        flow_id: 'flow_custom_created',
        name: 'Created Custom Flow',
      }),
      { asTemplate: false },
    );
    expect(regCreated.ok).toBe(true);
    expect(registry.listCreatedFlows()).toHaveLength(1);
    expect(registry.listCreatedFlows()[0]?.id).toBe('flow_custom_created');

    const customSessionTplJson = JSON.stringify({
      schema_version: 1,
      template_id: 'tpl_session_custom_factory',
      name: 'Custom Factory Session',
      description: 'Links to runtime-registered factory and cards agent',
      flow_id: 'tpl_custom_factory',
      delivery_policy: 'AfterFinalTurn',
      commit_author_mode: 'KeepAgentName',
      yolo_default: false,
      turns: [
        {
          id: 't_plan',
          order_index: 1,
          round: 1,
          title: '1 Plan',
          requires: 'Repo',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Any',
            description: 'Custom planning output',
          },
          human_gate: false,
          loop_label: null,
          agent_ids: ['agt_backlog_architect'],
        },
      ],
    });
    const regSessionTpl = registry.registerSessionTemplateJson(
      customSessionTplJson,
    );
    expect(regSessionTpl.ok).toBe(true);
    if (regSessionTpl.ok) {
      expect(regSessionTpl.document.has_cards_contract).toBe(true);
    }
    expect(registry.listSessionTemplates()).toHaveLength(4);
    expect(
      registry.exportSessionTemplateJson('tpl_session_custom_factory'),
    ).toContain('tpl_session_custom_factory');
    expect(registry.exportSessionTemplateJson('nonexistent')).toBeNull();

    // Reset restores built-in baseline cleanly
    registry.reset();
    expect(registry.listAgents()).toHaveLength(26);
    expect(registry.listFlowTemplates()).toHaveLength(25);
    expect(registry.listCreatedFlows()).toHaveLength(0);
    expect(registry.listSessionTemplates()).toHaveLength(3);
    expect(defaultDefinitionRegistry.listAgents()).toHaveLength(26);
  });

  it('exercises HarnessConfigApiClient & Spec003ApiClient import/export and offline fallback', async () => {
    const sfConfig = listBuiltInFlowConfigDefinitions()[0]!;
    const sfGraph = listBuiltInFlowGraphTemplates()[0]!;
    const pmAgent = createStarterAgents().find((a) => a.id === 'agt_starter_pm')!;
    const pmConfig = parseAndValidateAgentConfigJson(
      JSON.stringify({
        schema_version: 1,
        agent_id: pmAgent.id,
        name: pmAgent.name,
        role: pmAgent.role,
        category: 'Product',
        backing_kind: 'ConfigFile',
        harness_class: 'ClaudeCodeHarness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: 'High',
        system_prompt: 'PM',
        main_prompt: '{{brief}}',
        output_contract: { kind: 'cards' },
        tools: { read: true, edit: true, shell: false, web: true, library_item_ids: [] },
        fallback_models: [],
        fallback_when_judging: false,
        capabilities: ['structured-cards'],
        budgets: { timeout_secs: 300, max_turns: 12, max_consults: 4 },
      }),
    );
    expect(pmConfig.ok).toBe(true);
    if (!pmConfig.ok) {
      return;
    }

    const sessionTemplate = listBuiltInSessionTemplates()[0]!;
    const calls: string[] = [];

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        calls.push(`${method} ${url}`);

        if (url.endsWith('/api/flow-graph-templates/import') && method === 'POST') {
          return Promise.resolve(new Response(JSON.stringify(sfGraph), { status: 200 }));
        }
        if (
          url.endsWith('/api/flow-graph-templates/tpl_software_factory/config-file') &&
          method === 'GET'
        ) {
          return Promise.resolve(
            new Response(
              JSON.stringify(turnRoundFlowEngine.buildConfigFileDocument(sfGraph)),
              { status: 200 },
            ),
          );
        }
        if (url.endsWith('/api/agents/import') && method === 'POST') {
          return Promise.resolve(new Response(JSON.stringify(pmAgent), { status: 200 }));
        }
        if (url.endsWith('/api/agents/agt_starter_pm/config-file') && method === 'GET') {
          return Promise.resolve(
            new Response(
              JSON.stringify({
                agent_id: pmAgent.id,
                backing_kind: 'ConfigFile',
                harness_class: 'ClaudeCodeHarness',
                file_path: 'agents/agt_starter_pm.json',
                config: pmConfig.config,
                raw_json: JSON.stringify(pmConfig.config),
              }),
              { status: 200 },
            ),
          );
        }
        if (url.endsWith('/api/session-templates') && method === 'GET') {
          return Promise.reject(new TypeError('daemon offline'));
        }
        if (url.endsWith('/api/session-templates/import') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(sessionTemplate), { status: 200 }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const harnessClient = createHarnessConfigApiClient('http://127.0.0.1:4321');
    const importedFlow = await harnessClient.importFlowConfig(sfConfig, true);
    expect(importedFlow.id).toBe('tpl_software_factory');
    const exportedFlow = await harnessClient.exportFlowConfig('tpl_software_factory', true);
    expect(exportedFlow.flow_id).toBe('tpl_software_factory');
    const importedAgent = await harnessClient.importAgentConfig(pmConfig.config);
    expect(importedAgent.id).toBe('agt_starter_pm');
    const exportedAgent: AgentConfigFile = await harnessClient.exportAgentConfig('agt_starter_pm');
    expect(exportedAgent.agent_id).toBe('agt_starter_pm');

    const spec003Client = createSpec003ApiClient('http://127.0.0.1:4321');
    // Network failures propagate so callers surface the error rather than silently falling back to the bundle
    await expect(spec003Client.listSessionTemplates()).rejects.toThrow(
      'daemon offline',
    );
    const importedTpl = await spec003Client.importSessionTemplate(sessionTemplate.config);
    expect(importedTpl.template_id).toBe(sessionTemplate.template_id);
    expect(calls.length).toBe(6);
  });
});

describe('B. Strict End node semantics', () => {
  beforeEach(() => {
    useFlowGraphStore
      .getState()
      .loadFlow(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
  });

  it('derives final turn ID, keeps End portless/edgeless, and protects Start/End in flowGraphStore', () => {
    const sf = useFlowGraphStore.getState().toFlowGraph();
    expect(deriveEndTerminationTurnId(sf)).toBe('turn_3_impl');

    const endNode = sf.nodes.find((n) => 'End' in n.kind)!;
    const startNode = sf.nodes.find((n) => 'Start' in n.kind)!;
    expect(endNode.inputs).toEqual([]);
    expect(endNode.outputs).toEqual([]);
    expect(
      sf.edges.some(
        (e) => e.source_node === endNode.id || e.target_node === endNode.id,
      ),
    ).toBe(false);

    // compileConfigToGraph strips any legacy End connections
    const legacyConfig = turnRoundFlowEngine.extractConfigFile(sf);
    const withLegacyEndEdge: FlowConfigFile = {
      ...legacyConfig,
      connections: [
        ...legacyConfig.connections,
        {
          id: 'legacy-end',
          from_node: 'agent-qa',
          from_port: 'text',
          to_node: legacyConfig.end_node.node_id,
          to_port: 'in',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };
    const compiled = turnRoundFlowEngine.compileConfigToGraph(withLegacyEndEdge);
    expect(
      compiled.edges.some((e) => e.target_node === compiled.nodes.find((n) => 'End' in n.kind)?.id),
    ).toBe(false);

    // removeNode and assignNodeToTurn protect Start & End
    const beforeCount = useFlowGraphStore.getState().nodes.length;
    useFlowGraphStore.getState().removeNode(startNode.id);
    useFlowGraphStore.getState().removeNode(endNode.id);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(beforeCount);

    useFlowGraphStore.getState().assignNodeToTurn(startNode.id, 'turn_1_spec');
    useFlowGraphStore.getState().assignNodeToTurn(endNode.id, 'turn_3_impl');
    expect(
      useFlowGraphStore.getState().nodes.find((n) => n.id === endNode.id)?.ui_meta?.turn_id ?? null,
    ).toBeNull();

    // connectEdge rejects edges to/from End
    const badConnect = useFlowGraphStore.getState().connectEdge({
      sourceNode: 'agent-qa',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: endNode.id,
      targetPort: CANONICAL_PORTS.END_IN,
      kind: 'Forward',
    });
    expect(badConnect.ok).toBe(false);
    expect(badConnect.errors.some((e) => 'InvalidEndConnection' in e)).toBe(true);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain('End');
  });
});

describe('C. Conditional Kanban board & structured PM card sync', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
  });

  it('determines Kanban board availability strictly from output contracts, never agent names', () => {
    const starterAgents = createStarterAgents(1_700_000_000_000);
    const flows = listBuiltInFlowGraphTemplates('/tmp/repo');
    const baseSession = makeSession({
      id: 'ses_non_card_fixture',
      active_turn_id: 'trn_fixture_1',
      turns: [
        makeTurn({
          id: 'trn_fixture_1',
          session_id: 'ses_non_card_fixture',
          output_spec: {
            requirement: 'Optional',
            expected_kind: 'Text',
            description: 'Discovery notes',
          },
          status: 'Pending',
          agents: [
            makeExec({
              agent_id: 'agt_starter_architect',
              agent_name: 'Architect',
              status: 'Pending',
            }),
          ],
        }),
      ],
    });

    // 1. Custom non-card session -> false
    expect(
      isKanbanBoardAvailable({
        session: baseSession,
        agents: starterAgents,
        flows,
      }),
    ).toBe(false);

    // 2. Agent literally named "PM" but with output_contract: { kind: 'text', expected_files: [] } -> false!
    const fakeNamePm: AgentProfile = {
      ...starterAgents.find((a) => a.id === 'agt_starter_pm')!,
      id: 'agt_fake_pm',
      name: 'PM',
      output_contract: { kind: 'text', expected_files: [] },
    };
    const fakeNameSession: Session = {
      ...baseSession,
      cards: [],
      turns: [
        {
          ...baseSession.turns[0]!,
          output_spec: { requirement: 'Required', expected_kind: 'Text', description: 'Notes' },
          agents: [
            {
              ...baseSession.turns[0]!.agents[0]!,
              agent_id: 'agt_fake_pm',
              agent_name: 'PM',
            },
          ],
        },
      ],
    };
    expect(
      isKanbanBoardAvailable({
        session: fakeNameSession,
        agents: [fakeNamePm],
        flows,
      }),
    ).toBe(false);

    // 2b. Even with agent_id: null, agent literally named "PM" with text contract -> false!
    const fakeNameByNameOnlySession: Session = {
      ...fakeNameSession,
      turns: [
        {
          ...fakeNameSession.turns[0]!,
          agents: [
            {
              ...fakeNameSession.turns[0]!.agents[0]!,
              agent_id: null,
              agent_name: 'PM',
            },
          ],
        },
      ],
    };
    expect(
      isKanbanBoardAvailable({
        session: fakeNameByNameOnlySession,
        agents: [fakeNamePm],
        flows,
      }),
    ).toBe(false);

    // 3. Agent named "Backlog Architect" with output_contract: { kind: 'cards' } and agent_id: null -> true via name-to-contract resolution!
    const backlogArchitect: AgentProfile = {
      ...starterAgents.find((a) => a.id === 'agt_starter_pm')!,
      id: 'agt_backlog_architect',
      name: 'Backlog Architect',
      output_contract: { kind: 'cards' },
    };
    const backlogArchitectSession: Session = {
      ...fakeNameSession,
      cards: [],
      turns: [
        {
          ...fakeNameSession.turns[0]!,
          agents: [
            {
              ...fakeNameSession.turns[0]!.agents[0]!,
              agent_id: null,
              agent_name: '  backlog architect ',
            },
          ],
        },
      ],
    };
    expect(
      isKanbanBoardAvailable({
        session: backlogArchitectSession,
        agents: [backlogArchitect],
        flows,
      }),
    ).toBe(true);

    // 4. Linked Software Factory flow_id -> true even with cards: []
    const codeQaFlow = flows.find((f) => f.id === 'tpl_code_qa_loop')!;
    const directHarnessFlow = flows.find((f) => f.id === 'tpl_direct_cli_harness')!;
    expect(isFlowCardProducing(flows[0]!, starterAgents)).toBe(true);
    expect(isFlowCardProducing(codeQaFlow, starterAgents)).toBe(false);
    expect(isFlowCardProducing(directHarnessFlow, starterAgents)).toBe(false);
    expect(
      isKanbanBoardAvailable({
        session: { ...baseSession, flow_id: 'tpl_software_factory', cards: [] },
        agents: starterAgents,
        flows,
      }),
    ).toBe(true);
    expect(
      isKanbanBoardAvailable({
        session: { ...baseSession, flow_id: 'tpl_code_qa_loop', cards: [] },
        agents: starterAgents,
        flows,
      }),
    ).toBe(false);
  });

  it('parses structured cards JSON (including fenced markdown), syncs per-session in-place, and enforces dependency waves', async () => {
    const fencedPayload = [
      'Here are the planned tasks:',
      '```json',
      JSON.stringify({
        cards: [
          {
            code: 'C-1',
            title: 'Define domain schema',
            brief: 'Create pure contracts',
            acceptance_criteria: 'tsc passes',
            tags: ['domain'],
            depends_on_codes: [],
            assigned_agent_name: 'Backend Dev',
            group_name: 'Core',
            size: 'S',
          },
          {
            title: 'Implement Kanban view',
            brief: 'Render conditional board',
            depends_on_codes: ['C-1'],
            assigned_agent_name: 'Frontend Dev',
            group_name: 'UI',
            size: 'M',
          },
        ],
      }),
      '```',
    ].join('\n');

    const parsed = parseStructuredCardsPayload(fencedPayload);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) {
      return;
    }
    expect(parsed.cards).toHaveLength(2);

    const cyclic = parseStructuredCardsPayload({
      cards: [
        { code: 'C-1', title: 'A', brief: 'A', depends_on_codes: ['C-2'] },
        { code: 'C-2', title: 'B', brief: 'B', depends_on_codes: ['C-1'] },
      ],
    });
    expect(cyclic.ok).toBe(false);

    // Session isolation & in-place update by code
    const [sessionA, sessionB] = await (async (): Promise<readonly [Session, Session]> => {
      const a = await useSessionStore.getState().createSession({
        project_id: null,
        flow_id: 'tpl_software_factory',
        project_name: 'Repo A',
        title: 'Session A',
        brief: 'Brief A',
        yolo_enabled: false,
        turns: [
          {
            title: '2 Planning',
            round: 1,
            requires: 'Spec',
            output_spec: { requirement: 'Required', expected_kind: 'Cards', description: 'Cards' },
            human_gate: false,
            loop_label: null,
            agent_names: ['PM'],
          },
        ],
      });
      const b = await useSessionStore.getState().createSession({
        project_id: null,
        flow_id: 'tpl_code_qa_loop',
        project_name: 'Repo B',
        title: 'Session B',
        brief: 'Brief B',
        yolo_enabled: false,
        turns: [
          {
            title: '1 Execute',
            round: 1,
            requires: 'Workspace',
            output_spec: { requirement: 'Optional', expected_kind: 'Code', description: 'Code' },
            human_gate: false,
            loop_label: null,
            agent_names: ['Backend Dev'],
          },
        ],
      });
      return [a, b];
    })();

    const turnA = sessionA.turns[0]!;
    const synced1 = await useSessionStore.getState().syncTurnCards(
      sessionA.id,
      turnA.id,
      { author_name: 'PM', cards: [...parsed.cards] },
    );
    expect(synced1).not.toBeNull();
    expect(synced1?.cards).toHaveLength(2);
    expect(synced1?.cards[0]?.code).toBe('C-1');
    expect(synced1?.cards[1]?.code).toBe('C-2');
    expect(synced1?.cards[1]?.column).toBe('Backlog');
    expect(synced1?.turns[0]?.outputs.some((o) => o.kind === 'Cards')).toBe(true);

    // Session B remains completely isolated (0 cards)
    const freshB = useSessionStore.getState().sessions.find((s) => s.id === sessionB.id);
    expect(freshB?.cards).toHaveLength(0);

    // Dependency wave & unmet dependency enforcement
    const c1 = synced1!.cards[0]!;
    const c2 = synced1!.cards[1]!;
    expect(getUnmetCardDependencies(c2, synced1!.cards)).toEqual(['C-1']);
    const waves = computeCardWaves(synced1!.cards);
    expect(waves.get(c1.id)).toBe(1);
    expect(waves.get(c2.id)).toBe(2);

    // Moving C-2 to InProgress while C-1 is not Done is rejected
    const blockedMove = await useSessionStore
      .getState()
      .updateCard(sessionA.id, c2.id, { column: 'InProgress' });
    expect(blockedMove).toBeNull();
    expect(useSessionStore.getState().errorMessage).toContain('C-1');

    // Mark C-1 Done, then C-2 wave becomes 1 and moving C-2 to InProgress succeeds
    const afterC1Done = await useSessionStore
      .getState()
      .updateCard(sessionA.id, c1.id, { column: 'Done' });
    expect(afterC1Done?.cards[0]?.column).toBe('Done');
    const updatedWaves = computeCardWaves(afterC1Done!.cards);
    expect(updatedWaves.get(c2.id)).toBe(1);

    const allowedMove = await useSessionStore
      .getState()
      .updateCard(sessionA.id, c2.id, { column: 'InProgress' });
    expect(allowedMove?.cards[1]?.column).toBe('InProgress');

    // Syncing again with code C-2 updates C-2 in-place (preserves InProgress column!)
    const synced2 = synchronizeSessionTurnCards(
      allowedMove!,
      turnA.id,
      {
        author_name: 'PM',
        cards: [
          {
            code: 'C-2',
            title: 'Implement Kanban view (v2)',
            brief: 'Updated brief',
            acceptance_criteria: 'Shows waves',
            depends_on_codes: ['C-1'],
          },
        ],
      },
      1_700_000_999_000,
    );
    expect(synced2.ok).toBe(true);
    if (synced2.ok) {
      expect(synced2.session.cards).toHaveLength(2);
      const updatedC2 = synced2.session.cards.find((c) => c.code === 'C-2');
      expect(updatedC2?.title).toBe('Implement Kanban view (v2)');
      expect(updatedC2?.column).toBe('InProgress');
      expect(updatedC2?.acceptance_criteria).toBe('Shows waves');
    }

    // HumanReview -> InProgress offline increments sent_back_count and resets iteration = 1
    const inReview = await useSessionStore
      .getState()
      .updateCard(sessionA.id, c2.id, { column: 'HumanReview' });
    expect(inReview?.cards[1]?.column).toBe('HumanReview');
    const sentBack = await useSessionStore
      .getState()
      .updateCard(sessionA.id, c2.id, { column: 'InProgress' });
    const sentBackC2 = sentBack?.cards.find((c) => c.id === c2.id);
    expect(sentBackC2?.column).toBe('InProgress');
    expect(sentBackC2?.sent_back_count).toBe(1);
    expect(sentBackC2?.iteration).toBe(1);
    expect(sentBackC2?.passed_qa_first_try).toBe(false);
  });
});

const LEGACY_BACKEND_PROMPT =
  "Implement the current round's independent backend cards in an isolated git worktree.";

/**
 * The shipped team flow with what its replacement checks read and the flow itself no longer
 * has: a prompt override, consult names and an output glob on `agent-backend-dev`, and a JSON `until_data`
 * predicate on `dev-loop` that QA's answer feeds.
 */
function withOverrideConsultsAndUntilData(graph: FlowGraph): FlowGraph {
  const nodes = graph.nodes.map((n): FlowNode => {
    if (n.id === 'agent-backend-dev' && 'Agent' in n.kind) {
      return {
        ...n,
        kind: {
          Agent: {
            ...n.kind.Agent,
            overrides: { main_prompt: LEGACY_BACKEND_PROMPT },
            output_globs: ['crates/**/*'],
          },
        },
        ui_meta: { ...n.ui_meta, consult_agent_names: ['Architect', 'PM'] },
      };
    }
    if (n.id === 'dev-loop' && 'LoopController' in n.kind) {
      const { policy } = n.kind.LoopController;
      return {
        ...n,
        kind: {
          LoopController: {
            ...n.kind.LoopController,
            policy: {
              ...policy,
              until_data: [{ JsonPointerTruthy: { port: 'feedback', pointer: '/tests_passed' } }],
            },
          },
        },
      };
    }
    return n;
  });
  return { ...graph, nodes };
}

describe('D. Agent & Node Replacement Compatibility Engine', () => {
  beforeEach(() => {
    useFlowGraphStore
      .getState()
      .loadFlow(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
  });

  it('prevents replacing Start/End, evaluates compatible vs incompatible replacements, and executes atomic replaceNode', () => {
    const registry = createTestPluginRegistry();
    const agents = createStarterAgents(1_700_000_000_000);
    useFlowGraphStore
      .getState()
      .loadFlow(withOverrideConsultsAndUntilData(useFlowGraphStore.getState().toFlowGraph()));
    const graph = useFlowGraphStore.getState().toFlowGraph();

    // 1. Start and End are non-replaceable
    const startEval = evaluateNodeReplacements({
      graph,
      targetNodeId: 'node-start',
      rosterAgents: agents,
      registry,
    });
    expect(startEval.isReplaceable).toBe(false);
    expect(startEval.nonReplaceableReason).toContain('Start and End');

    const endEval = evaluateNodeReplacements({
      graph,
      targetNodeId: 'node-end',
      rosterAgents: agents,
      registry,
    });
    expect(endEval.isReplaceable).toBe(false);

    // 2. Replacing agent-backend-dev (Code inside dev-loop)
    // - Systems Dev (Code) is compatible and preserves node ID, position, turn_id, round_id, parent_loop_id, consult_agent_names, and edges!
    // - Input candidates are incompatible because agent-backend-dev has upstream edges (and Input has no inputs).
    // - Upstream: the router's backend route, the PM's workspace and the loop's continue;
    //   downstream: its workspace and its report to QA.
    const backendEval = evaluateNodeReplacements({
      graph,
      targetNodeId: 'agent-backend-dev',
      rosterAgents: agents,
      registry,
    });
    expect(backendEval.isReplaceable).toBe(true);
    const systemsCandidate = backendEval.compatible.find(
      (c) => c.candidateId === 'agent:agt_starter_systems',
    );
    expect(systemsCandidate).toBeDefined();
    expect(systemsCandidate?.preservedUpstreamCount).toBe(3);
    expect(systemsCandidate?.preservedDownstreamCount).toBe(2);
    expect(systemsCandidate?.replacementNode.id).toBe('agent-backend-dev');
    expect(systemsCandidate?.replacementNode.ui_meta?.turn_id).toBe('turn_3_impl');
    expect(systemsCandidate?.replacementNode.ui_meta?.parent_loop_id).toBe('dev-loop');
    expect(systemsCandidate?.replacementNode.ui_meta?.consult_agent_names).toEqual([
      'Architect',
      'PM',
    ]);
    expect(
      systemsCandidate?.lostConfigWarnings.some((w) => w.field === 'prompt_template'),
    ).toBe(false);
    expect(
      systemsCandidate !== undefined &&
        'Agent' in systemsCandidate.replacementNode.kind &&
        systemsCandidate.replacementNode.kind.Agent.overrides?.main_prompt,
    ).toBe(LEGACY_BACKEND_PROMPT);
    expect(
      systemsCandidate?.lostConfigWarnings.some((w) => w.field === 'output_globs'),
    ).toBe(true);

    const textInputIncompatible = backendEval.incompatible.find(
      (c) => c.candidateId === 'input:Text',
    );
    expect(textInputIncompatible).toBeDefined();
    expect(textInputIncompatible?.incompatibilityReasons.length).toBeGreaterThan(0);

    // 3. Replacing agent-qa (feeds LoopController with /tests_passed predicate)
    // - Text/Code/Asset agents are incompatible because LoopController has JSON until_data predicate!
    const qaEval = evaluateNodeReplacements({
      graph,
      targetNodeId: 'agent-qa',
      rosterAgents: agents,
      registry,
    });
    expect(
      qaEval.incompatible.some(
        (c) =>
          c.candidateId === 'agent:agt_starter_writer' &&
          c.incompatibilityReasons.some((r) => r.includes('until_data')),
      ),
    ).toBe(true);

    // 4. Replacing a Cards producer feeding an AutoDecision gate
    // - Text/Code/Asset agents are incompatible; Verdict/Cards/Data/Any agents are compatible!
    const autoGateGraph: FlowGraph = {
      ...graph,
      nodes: [
        ...graph.nodes,
        {
          id: 'gate-select-cards',
          label: 'Auto · cards ready',
          position: { x: 900, y: 180 },
          kind: {
            Harness: {
              cli_bin: 'claude',
              args_template: ['--prompt', '{{prompt}}'],
              prompt_template: 'Select cards',
              output_globs: [],
            },
          },
          inputs: createDefaultPortsForKind({
            Harness: {
              cli_bin: 'claude',
              args_template: [],
              prompt_template: '',
              output_globs: [],
            },
          }).inputs,
          outputs: createDefaultPortsForKind({
            Harness: {
              cli_bin: 'claude',
              args_template: [],
              prompt_template: '',
              output_globs: [],
            },
          }).outputs,
          ui_meta: {
            gate_role: 'AutoDecision',
          },
        },
      ],
      edges: [
        {
          id: 'e-pm-autogate',
          source_node: 'agent-pm',
          source_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          target_node: 'gate-select-cards',
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'Forward',
        },
      ],
    };
    const pmEval = evaluateNodeReplacements({
      graph: autoGateGraph,
      targetNodeId: 'agent-pm',
      rosterAgents: agents,
      registry,
    });
    expect(
      pmEval.incompatible.some(
        (c) =>
          c.candidateId === 'agent:agt_starter_artist' &&
          c.incompatibilityReasons.some((r) => r.includes('AutoDecision')),
      ),
    ).toBe(true);
    expect(
      pmEval.compatible.some((c) => c.candidateId === 'agent:agt_starter_qa'),
    ).toBe(true);

    // 5. Replacing a node feeding an `asset` port rejects non-Asset agents
    const assetTargetGraph: FlowGraph = {
      ...graph,
      edges: [
        {
          id: 'e-artist-asset',
          source_node: 'agent-artist',
          source_port: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          target_node: 'agent-frontend-dev',
          target_port: CANONICAL_PORTS.HARNESS_IN_ASSET,
          kind: 'Forward',
        },
      ],
      nodes: [
        {
          id: 'agent-artist',
          label: 'Nano Banana Artist',
          position: { x: 100, y: 100 },
          kind: {
            Harness: {
              cli_bin: 'agy',
              args_template: ['--prompt', '{{prompt}}'],
              prompt_template: 'Make art',
              output_globs: [],
              agent_id: 'agt_starter_artist',
            },
          },
          inputs: createDefaultPortsForKind({
            Harness: { cli_bin: 'agy', args_template: [], prompt_template: '', output_globs: [] },
          }).inputs,
          outputs: createDefaultPortsForKind({
            Harness: { cli_bin: 'agy', args_template: [], prompt_template: '', output_globs: [] },
          }).outputs,
          ui_meta: {},
        },
        graph.nodes.find((n) => n.id === 'agent-frontend-dev')!,
      ],
    };
    const artistEval = evaluateNodeReplacements({
      graph: assetTargetGraph,
      targetNodeId: 'agent-artist',
      rosterAgents: agents,
      registry,
    });
    expect(
      artistEval.incompatible.some(
        (c) =>
          c.candidateId === 'agent:agt_starter_backend' &&
          c.incompatibilityReasons.some((r) => r.includes('Asset output')),
      ),
    ).toBe(true);
    // Any-capable raw CLI harness (Antigravity) remains compatible for Asset edges
    expect(
      artistEval.compatible.some((c) => c.candidateId === 'agent:agt_cli_antigravity'),
    ).toBe(true);

    // 5b. Outgoing HARNESS_OUT_ASSET -> feedback (Any) edge also rejects non-Asset/non-Any agents
    const assetSourceToAnyGraph: FlowGraph = {
      ...assetTargetGraph,
      edges: [
        {
          id: 'e-artist-asset-to-feedback',
          source_node: 'agent-artist',
          source_port: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          target_node: 'agent-frontend-dev',
          target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'Forward',
        },
      ],
    };
    const assetSourceEval = evaluateNodeReplacements({
      graph: assetSourceToAnyGraph,
      targetNodeId: 'agent-artist',
      rosterAgents: agents,
      registry,
    });
    expect(
      assetSourceEval.incompatible.some(
        (c) =>
          c.candidateId === 'agent:agt_starter_backend' &&
          c.incompatibilityReasons.some((r) => r.includes('Asset output')),
      ),
    ).toBe(true);

    // 5c. Forward edge into LoopController.in does NOT require until_data Verdict/Data output
    const codeQaGraph = findBuiltInFlowGraphTemplate(
      'tpl_code_qa_loop',
      '/tmp/repo',
    );
    const archEval = evaluateNodeReplacements({
      graph: codeQaGraph,
      targetNodeId: 'agent-architect',
      rosterAgents: agents,
      registry,
    });
    expect(
      archEval.compatible.some((c) => c.candidateId === 'agent:agt_starter_researcher'),
    ).toBe(true);

    // 5d. LostConfigWarnings: customized vs default Input.value, and LoopController policy details
    const blankInputGraph: FlowGraph = {
      ...codeQaGraph,
      nodes: [
        {
          ...codeQaGraph.nodes.find((n) => n.id === 'input-workspace')!,
          kind: {
            Input: {
              value: {
                Workspace: {
                  repo_root: '.',
                  commit_sha: 'HEAD',
                  hidden_ref: 'HEAD',
                  diff_asset: null,
                },
              },
            },
          },
        },
        ...codeQaGraph.nodes.filter((n) => n.id !== 'input-workspace'),
      ],
    };
    const defaultWsEval = evaluateNodeReplacements({
      graph: blankInputGraph,
      targetNodeId: 'input-workspace',
      rosterAgents: agents,
      registry,
    });
    const textSwapFromDefaultWs = defaultWsEval.compatible
      .concat(defaultWsEval.incompatible)
      .find((c) => c.candidateId === 'input:Text');
    expect(
      textSwapFromDefaultWs?.lostConfigWarnings.some((w) => w.field === 'Input.value'),
    ).toBe(false);

    const customTextEval = evaluateNodeReplacements({
      graph: codeQaGraph,
      targetNodeId: 'input-code-snippet',
      rosterAgents: agents,
      registry,
    });
    const wsSwapFromCustomText = customTextEval.compatible
      .concat(customTextEval.incompatible)
      .find((c) => c.candidateId === 'input:Workspace');
    expect(
      wsSwapFromCustomText?.lostConfigWarnings.some(
        (w) => w.field === 'Input.value' && w.summary.includes('replaced'),
      ),
    ).toBe(true);
    const agentSwapFromCustomText = customTextEval.compatible
      .concat(customTextEval.incompatible)
      .find((c) => c.candidateId === 'agent:agt_starter_writer');
    expect(
      agentSwapFromCustomText?.lostConfigWarnings.some(
        (w) => w.field === 'Input.value' && w.summary.includes('discarded'),
      ),
    ).toBe(true);

    const loopEval = evaluateNodeReplacements({
      graph: codeQaGraph,
      targetNodeId: 'verify-loop',
      rosterAgents: agents,
      registry,
    });
    const loopToAgent = loopEval.incompatible.find(
      (c) => c.candidateId === 'agent:agt_starter_writer',
    );
    expect(
      loopToAgent?.lostConfigWarnings.some(
        (w) =>
          w.field === 'LoopPolicy' &&
          w.summary ===
            "This loop's settings (at most 5 rounds; ends when the checker approves) will be discarded.",
      ),
    ).toBe(true);

    // 6. Store replaceNode atomically updates node + edges, preserves selection, marks dirty, and rejects incompatible swap
    const badSwap = useFlowGraphStore
      .getState()
      .replaceNode('agent-qa', 'agent:agt_starter_writer', agents, registry);
    expect(badSwap.ok).toBe(false);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain('until_data');

    const goodSwap = useFlowGraphStore
      .getState()
      .replaceNode('agent-backend-dev', 'agent:agt_starter_systems', agents, registry);
    expect(goodSwap.ok).toBe(true);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('agent-backend-dev');
    const replacedNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-backend-dev');
    expect(replacedNode?.label).toBe('Systems Dev');
    expect(
      replacedNode !== undefined &&
        'Agent' in replacedNode.kind &&
        replacedNode.kind.Agent.agent_id,
    ).toBe('agt_starter_systems');
    expect(replacedNode?.ui_meta?.turn_id).toBe('turn_3_impl');
    expect(useFlowGraphStore.getState().validationErrors).toEqual([]);
  });

  it('stores agent_id without cli_bin or args_template when adding or replacing with an agent whose harness id is unknown', () => {
    const registry = createTestPluginRegistry();
    const agents = createStarterAgents(1_700_000_000_000);
    const systems = agents.find((a) => a.id === 'agt_starter_systems');
    if (
      systems === undefined ||
      systems.runtime.runtime_kind !== 'cli_harness'
    ) {
      throw new Error('expected CLI-backed agt_starter_systems');
    }

    const unknownHarnessAgent: AgentProfile = {
      ...systems,
      id: 'agt_unknown_harness',
      name: 'Mystery Agent',
      runtime: {
        ...systems.runtime,
        provider: 'MysteryCli',
      },
    };

    const addedNode = useFlowGraphStore
      .getState()
      .addAgentProfileNode(unknownHarnessAgent, { x: 420, y: 200 }, 'turn_3_impl');
    expect('Agent' in addedNode.kind).toBe(true);
    if ('Agent' in addedNode.kind) {
      expect(addedNode.kind.Agent.agent_id).toBe('agt_unknown_harness');
      expect(addedNode.kind.Agent.overrides).toBeNull();
      expect(addedNode.kind.Agent.required_output).toBeNull();
    }

    useFlowGraphStore
      .getState()
      .loadFlow(withOverrideConsultsAndUntilData(useFlowGraphStore.getState().toFlowGraph()));
    const swap = useFlowGraphStore
      .getState()
      .replaceNode(
        'agent-backend-dev',
        'agent:agt_unknown_harness',
        [...agents, unknownHarnessAgent],
        registry,
      );
    expect(swap.ok).toBe(true);
    const replacedNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-backend-dev');
    expect(replacedNode !== undefined && 'Agent' in replacedNode.kind).toBe(
      true,
    );
    if (replacedNode !== undefined && 'Agent' in replacedNode.kind) {
      expect(replacedNode.kind.Agent.agent_id).toBe('agt_unknown_harness');
      expect(replacedNode.kind.Agent.required_output).toBe('Code');
      expect(replacedNode.kind.Agent.overrides).toEqual({
        main_prompt: LEGACY_BACKEND_PROMPT,
      });
    }
  });

  it('describes loop end conditions in plain words across exit_when and until_data combinations', () => {
    const pred = { JsonPointerTruthy: { port: 'result', pointer: '/tests_passed' } };
    const cases = [
      { policy: { exit_when: 'approved == true', until_data: [] }, count: 1, text: 'ends when the checker approves' },
      { policy: { exit_when: '  approved == true  ', until_data: [] }, count: 1, text: 'ends when the checker approves' },
      { policy: { exit_when: "verdict == 'pass'", until_data: [] }, count: 1, text: "ends when `verdict == 'pass'` holds" },
      { policy: { exit_when: null, until_data: [pred] }, count: 1, text: '1 data condition' },
      { policy: { exit_when: '', until_data: [pred, pred] }, count: 2, text: '2 data conditions' },
      { policy: { exit_when: 'approved == true', until_data: [pred] }, count: 2, text: 'ends when the checker approves, 1 data condition' },
      { policy: { exit_when: null, until_data: [] }, count: 0, text: 'no end condition: it stops at its round, time, token or quota limit' },
    ] as const;

    for (const c of cases) {
      const summary = describeLoopEndCondition({
        exit_when: c.policy.exit_when,
        until_data: [...c.policy.until_data],
      });
      expect(summary.count).toBe(c.count);
      expect(summary.text).toBe(c.text);
    }
  });

  it('formats loop replacement warnings for exit_when, data conditions, or both and warns on non-Agent checker replacement', () => {
    const registry = createTestPluginRegistry();
    const agents = createStarterAgents(1_700_000_000_000);
    const codeQaGraph = findBuiltInFlowGraphTemplate('tpl_code_qa_loop', '/tmp/repo');
    const pred = { JsonPointerTruthy: { port: 'result', pointer: '/tests_passed' } };

    const withLoopPolicy = (patch: { exit_when: string | null; until_data: typeof pred[] }): FlowGraph => ({
      ...codeQaGraph,
      nodes: codeQaGraph.nodes.map((n) =>
        n.id === 'verify-loop' && 'LoopController' in n.kind
          ? { ...n, kind: { LoopController: { policy: { ...n.kind.LoopController.policy, ...patch } } } }
          : n,
      ),
    });

    for (const row of [
      { patch: { exit_when: null, until_data: [pred] }, expected: "This loop's settings (at most 5 rounds; 1 data condition) will be discarded." },
      { patch: { exit_when: 'approved == true', until_data: [pred] }, expected: "This loop's settings (at most 5 rounds; ends when the checker approves, 1 data condition) will be discarded." },
      { patch: { exit_when: null, until_data: [] }, expected: "This loop's settings (at most 5 rounds; no end condition: it stops at its round, time, token or quota limit) will be discarded." },
    ]) {
      const ev = evaluateNodeReplacements({
        graph: withLoopPolicy(row.patch),
        targetNodeId: 'verify-loop',
        rosterAgents: agents,
        registry,
      });
      const candidate = ev.incompatible.find((c) => c.candidateId === 'agent:agt_starter_writer');
      const policyWarn = candidate?.lostConfigWarnings.find((w) => w.field === 'LoopPolicy');
      expect(policyWarn?.summary).toBe(row.expected);
      expect(policyWarn?.summary).not.toContain('LoopController');
      expect(policyWarn?.summary).not.toContain('break predicate');
    }

    // Shipped exit_when-only loop: any Agent output kind passes, non-Agent gets one answer warning.
    const qaEval = evaluateNodeReplacements({
      graph: codeQaGraph,
      targetNodeId: 'agent-qa',
      rosterAgents: agents,
      registry,
    });
    expect(qaEval.compatible.some((c) => c.candidateId === 'agent:agt_starter_writer')).toBe(true);
    const loopCandidate = qaEval.incompatible.find((c) => c.candidateId === 'node:LoopController');
    const exitWhenReasons = loopCandidate?.incompatibilityReasons.filter((r) =>
      r.includes("ends on this node's answer") && r.includes('gives none'),
    );
    expect(exitWhenReasons).toHaveLength(1);
  });
});
