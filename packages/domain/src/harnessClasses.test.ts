import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  AgentConfigFileDocument,
  AgentProfile,
  FlowGraph,
  HarnessClassDescriptor,
} from '@prometheon/contracts';
import { createDefinitionRegistry } from './definitionRegistry';
import { useFlowGraphStore } from './flowGraphStore';
import {
  createBlankTurnAwareFlow,
  createCodeVerificationLoopTemplateFlow,
  createDirectCliHarnessTemplateFlow,
  createNanoBananaStudioTemplateFlow,
  createSoftwareFactoryTemplateFlow,
  instantiateFlowFromTemplate,
  listBuiltInFlowGraphTemplates,
} from './flowTemplatesLibrary';
import { createHarnessConfigApiClient } from './harnessApiClient';
import {
  AntigravityHarnessClass,
  buildAgentConfigFile,
  buildAgentConfigFileDocument,
  ClaudeCodeHarnessClass,
  CodexHarnessClass,
  getHarnessClass,
  HermesHarnessClass,
  listCliHarnessClasses,
  OpenCodeHarnessClass,
  PiHarnessClass,
} from './harnessClasses';
import type { CliHarnessBackendInterface } from './harnessClasses';
import { detectLoopExecutionGroups } from './loopGroups';
import { createStarterAgents } from './sessionRules';
import { validateFlowGraph } from './validation';

describe('OOP CLI harness classes & config serializer', () => {
  it('registers all 6 concrete CLI harness classes with /status, /usage, and rejects unknown commands cleanly', () => {
    const classes: readonly CliHarnessBackendInterface[] =
      listCliHarnessClasses();
    expect(classes).toHaveLength(6);

    expect(classes[0]).toBeInstanceOf(AntigravityHarnessClass);
    expect(classes[1]).toBeInstanceOf(ClaudeCodeHarnessClass);
    expect(classes[2]).toBeInstanceOf(CodexHarnessClass);
    expect(classes[3]).toBeInstanceOf(PiHarnessClass);
    expect(classes[4]).toBeInstanceOf(OpenCodeHarnessClass);
    expect(classes[5]).toBeInstanceOf(HermesHarnessClass);

    for (const harness of classes) {
      expect(getHarnessClass(harness.provider)).toBe(harness);
      const descriptor = harness.toDescriptor();
      expect(descriptor.class_name).toBe(harness.className);
      expect(descriptor.binary_name).toBe(harness.binaryName);

      const cmdNames = new Set(
        harness.getPersonalizedCommands().map((c) => c.command),
      );
      expect(cmdNames.has('/status')).toBe(true);
      expect(cmdNames.has('/usage')).toBe(true);

      const statusRes = harness.executeOfflineCommand('agt_test', {
        command: '/status',
      });
      expect(statusRes.exit_code).toBe(0);
      expect(statusRes.live_host_output).toBe(false);
      expect(statusRes.harness_class).toBe(harness.className);
      expect(statusRes.stdout).toContain(harness.binaryName);

      const badRes = harness.executeOfflineCommand('agt_test', {
        command: '/nonexistent-cmd',
      });
      expect(badRes.exit_code).not.toBe(0);
      expect(badRes.stdout).toContain('Unknown command');

      const args = harness.buildInvocationArgs({
        model: harness.defaultModel,
        effort: 'High',
        systemPrompt: 'Sys prompt',
        mainPrompt: 'Main prompt',
        capabilities: harness.capabilities,
      });
      expect(args.length).toBeGreaterThan(0);
    }

    const agy = getHarnessClass('Antigravity');
    const agyCommands = new Set(
      agy.getPersonalizedCommands().map((c) => c.command),
    );
    expect(agyCommands.has('/nano-banana')).toBe(true);
    const nanoRes = agy.executeOfflineCommand('agt_starter_artist', {
      command: '/nano-banana',
      extra_args: '--asset-kind sprite',
    });
    expect(nanoRes.exit_code).toBe(0);
    expect(nanoRes.invoked_cli).toContain('--skill image-generator');
    expect(nanoRes.stdout).toContain('Nano Banana');
  });

  it('creates 14 starter agents and differentiates CliHarnessClass vs ConfigFile documents', () => {
    const agents = createStarterAgents(1_700_000_000_000);
    expect(agents).toHaveLength(14);

    const rawCliAgents = agents.filter(
      (a) => a.ui_meta?.backing_kind === 'CliHarnessClass',
    );
    const configAgents = agents.filter(
      (a) => a.ui_meta?.backing_kind === 'ConfigFile',
    );
    expect(rawCliAgents).toHaveLength(5);
    expect(configAgents).toHaveLength(9);

    for (const rawAgent of rawCliAgents) {
      expect(rawAgent.output_contract).toEqual({ kind: 'any' });
      expect(rawAgent.ui_meta?.config_file_path).toBeNull();
      expect(buildAgentConfigFile(rawAgent)).toBeNull();
      const doc = buildAgentConfigFileDocument(rawAgent);
      expect(doc.backing_kind).toBe('CliHarnessClass');
      expect(doc.file_path).toBeNull();
      expect(doc.config).toBeNull();
      expect(doc.raw_json).toContain(doc.harness_class);
    }

    const devAgents = configAgents.filter((a) =>
      [
        'agt_starter_backend',
        'agt_starter_frontend',
        'agt_starter_systems',
      ].includes(a.id),
    );
    expect(devAgents).toHaveLength(3);
    for (const dev of devAgents) {
      expect(dev.output_contract.kind).toBe('code');
    }

    const artist = agents.find((a) => a.id === 'agt_starter_artist');
    expect(artist).toBeDefined();
    expect(artist?.name).toBe('Nano Banana Artist');
    expect(artist?.runtime.runtime_kind).toBe('cli_harness');
    if (artist?.runtime.runtime_kind === 'cli_harness') {
      expect(artist.runtime.provider).toBe('Antigravity');
    }
    expect(artist?.output_contract.kind).toBe('asset');
    expect(artist?.ui_meta?.capabilities).toContain('nano-banana');

    const pm = agents.find((a) => a.id === 'agt_starter_pm');
    expect(pm?.output_contract).toEqual({
      kind: 'cards',
      placeholder_note: null,
    });

    const qa = agents.find((a) => a.id === 'agt_starter_qa');
    expect(qa?.output_contract).toEqual({ kind: 'verdict' });

    const textBonusAgents = configAgents.filter((a) =>
      [
        'agt_starter_architect',
        'agt_starter_researcher',
        'agt_starter_writer',
      ].includes(a.id),
    );
    expect(textBonusAgents).toHaveLength(3);
    for (const bonus of textBonusAgents) {
      expect(bonus.output_contract.kind).toBe('text');
    }

    const architect = agents.find((a) => a.id === 'agt_starter_architect');
    expect(architect).toBeDefined();
    if (architect !== undefined) {
      const cfg = buildAgentConfigFile(architect);
      expect(cfg).not.toBeNull();
      expect(cfg?.harness_class).toBe('ClaudeCodeHarness');
      const doc = buildAgentConfigFileDocument(architect);
      expect(doc.backing_kind).toBe('ConfigFile');
      expect(doc.file_path).toBe('agents/agt_starter_architect.json');
      expect(doc.config?.agent_id).toBe('agt_starter_architect');
      expect(doc.raw_json).toContain('ClaudeCodeHarness');
    }

    const customProgramAgent: AgentProfile = {
      ...agents[0]!,
      id: 'agt_custom_py',
      runtime: {
        runtime_kind: 'custom_program',
        source_path: 'agents/custom.py',
        approved_hash: null,
        recognized_framework: 'pydantic-ai',
        enabled: true,
      },
    };
    expect(buildAgentConfigFile(customProgramAgent)).toBeNull();
  });

  it('loads all six harness definitions, merges key-by-key overrides preserving unknown keys, and adds a model via JSON edit', () => {
    const registry = createDefinitionRegistry();
    const harnesses = registry.listHarnesses();
    expect(harnesses.map((h) => h.harness_id)).toEqual([
      'ClaudeCode',
      'Codex',
      'Antigravity',
      'Pi',
      'Hermes',
      'OpenCode',
    ]);
    for (const h of harnesses) {
      expect(h.models.length).toBeGreaterThan(0);
      expect(h.commands.length).toBeGreaterThan(0);
      const exported = registry.exportHarnessJson(h.harness_id);
      expect(exported).not.toBeNull();
      expect(exported).not.toContain('"capabilities"');
    }

    const overlay = JSON.stringify({
      default_model: 'claude-next-json-only',
      billing_mode: 'plan',
      models: [
        {
          id: 'claude-opus-4-6',
          price_per_mtok: { input: 4.5 },
          context_window: 1_000_000,
        },
        {
          id: 'claude-next-json-only',
          label: 'Claude Next',
          efforts: ['low', 'xhigh'],
          default_effort: 'xhigh',
        },
      ],
      commands: [{ command: '/usage', label: 'My Quota', x_cmd_flag: true }],
    });
    const merged = registry.registerHarnessJson(overlay, 'ClaudeCode');
    expect(merged.ok).toBe(true);
    if (!merged.ok) return;

    expect(merged.definition.default_model).toBe('claude-next-json-only');
    expect(merged.definition.models.some((m) => m.id === 'claude-next-json-only')).toBe(true);
    const opus = merged.definition.models.find((m) => m.id === 'claude-opus-4-6');
    expect(opus?.price_per_mtok).toEqual({ input: 4.5, output: 25, cached_input: 0.5 });
    const usageCmd = merged.definition.commands.find((c) => c.command === '/usage');
    expect(usageCmd?.label).toBe('My Quota');
    expect(usageCmd?.args).toEqual(['usage']);

    const exported = registry.exportHarnessJson('ClaudeCode');
    expect(exported).not.toBeNull();
    registry.reset();
    const roundTripped = registry.registerHarnessJson(exported ?? '', 'ClaudeCode');
    expect(roundTripped.ok).toBe(true);
    if (roundTripped.ok) {
      const parsed: unknown = JSON.parse(roundTripped.rawJson);
      expect(parsed).toMatchObject({
        billing_mode: 'plan',
        default_model: 'claude-next-json-only',
      });
      expect(roundTripped.rawJson).toContain('"context_window": 1000000');
      expect(roundTripped.rawJson).toContain('"x_cmd_flag": true');
    }
  });
});

describe('Turn-aware flow templates & store turn actions', () => {
  beforeEach(() => {
    useFlowGraphStore.getState().loadFlow(createBlankTurnAwareFlow());
  });

  it('validates all 4 built-in templates with 0 errors and verifies Software Factory turns & edge interactions', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/prometheon-repo');
    expect(templates).toHaveLength(4);

    for (const tpl of templates) {
      expect(validateFlowGraph(tpl)).toEqual([]);
      expect(tpl.ui_meta?.is_template).toBe(true);
      expect((tpl.ui_meta?.turns.length ?? 0) >= 1).toBe(true);
    }

    const sf = createSoftwareFactoryTemplateFlow('/tmp/prometheon-repo');
    expect(sf.ui_meta?.turns.map((t) => t.id)).toEqual([
      'turn_1_spec',
      'turn_2_plan',
      'turn_3_impl',
      'turn_4_assets',
      'turn_5_ship',
    ]);
    expect(
      sf.edges.some((edge) => edge.interaction === 'OutputHandoff'),
    ).toBe(true);
    expect(
      sf.edges.some((edge) => edge.interaction === 'Conversation'),
    ).toBe(true);
    expect(sf.edges.some((edge) => edge.kind === 'LoopBack')).toBe(true);

    const groups = detectLoopExecutionGroups(sf.nodes, sf.edges);
    expect(groups).toHaveLength(1);
    expect(groups[0]?.loopNodeId).toBe('dev-loop');
    expect(groups[0]?.memberNodeIds).toEqual([
      'agent-backend-dev',
      'agent-frontend-dev',
      'agent-qa',
    ]);

    const nb = createNanoBananaStudioTemplateFlow('/tmp/repo');
    expect(validateFlowGraph(nb)).toEqual([]);
    const cv = createCodeVerificationLoopTemplateFlow('/tmp/repo');
    expect(validateFlowGraph(cv)).toEqual([]);
    const cli = createDirectCliHarnessTemplateFlow('/tmp/repo');
    expect(validateFlowGraph(cli)).toEqual([]);

    const instantiated = instantiateFlowFromTemplate(sf, 'My Factory');
    expect(instantiated.id).not.toBe(sf.id);
    expect(instantiated.name).toBe('My Factory');
    expect(instantiated.ui_meta?.is_template).toBe(false);
    expect(instantiated.ui_meta?.turns).toHaveLength(5);
    expect(validateFlowGraph(instantiated)).toEqual([]);
  });

  it('preserves ui_meta turns and supports addFlowTurn, removeFlowTurn, assignNodeToTurn, and Conversation edges', () => {
    const sf = createSoftwareFactoryTemplateFlow('/tmp/repo');
    const store = useFlowGraphStore.getState();
    store.loadFlow(sf);

    expect(useFlowGraphStore.getState().flowUiMeta?.turns).toHaveLength(5);
    expect(useFlowGraphStore.getState().toFlowGraph().ui_meta?.turns).toHaveLength(
      5,
    );

    const addedTurn = useFlowGraphStore
      .getState()
      .addFlowTurn('6 Release', 'Tag and publish release');
    expect(addedTurn.order_index).toBe(6);
    expect(useFlowGraphStore.getState().flowUiMeta?.turns).toHaveLength(6);

    useFlowGraphStore
      .getState()
      .assignNodeToTurn('agent-writer', addedTurn.id);
    const writerAfterAssign = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-writer');
    expect(writerAfterAssign?.ui_meta?.turn_id).toBe(addedTurn.id);

    useFlowGraphStore.getState().removeFlowTurn(addedTurn.id);
    expect(useFlowGraphStore.getState().flowUiMeta?.turns).toHaveLength(5);
    const writerAfterRemove = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-writer');
    expect(writerAfterRemove?.ui_meta?.turn_id).toBeNull();

    const connectResult = useFlowGraphStore.getState().connectEdge({
      sourceNode: 'agent-architect',
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: 'agent-writer',
      targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
      kind: 'Forward',
      interaction: 'Conversation',
    });
    expect(connectResult.ok).toBe(true);
    const createdEdge = useFlowGraphStore
      .getState()
      .edges.find(
        (e) =>
          e.source_node === 'agent-architect' &&
          e.target_node === 'agent-writer',
      );
    expect(createdEdge?.interaction).toBe('Conversation');
  });
});

describe('HarnessConfigApiClient wire parsing', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('calls harness, seed-defaults, config-file, command, and template endpoints cleanly', async () => {
    const harnesses: HarnessClassDescriptor[] = listCliHarnessClasses().map(
      (h) => h.toDescriptor(),
    );
    const starterAgents = createStarterAgents(1_700_000_000_000);
    const architect = starterAgents.find(
      (a) => a.id === 'agt_starter_architect',
    )!;
    const configDoc: AgentConfigFileDocument =
      buildAgentConfigFileDocument(architect);
    const cmdResp = getHarnessClass('Antigravity').executeOfflineCommand(
      'agt_starter_artist',
      { command: '/nano-banana' },
    );
    const templates: FlowGraph[] = [
      createSoftwareFactoryTemplateFlow('/tmp/repo'),
    ];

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

        if (url.endsWith('/api/harnesses') && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(harnesses), { status: 200 }),
          );
        }
        if (url.endsWith('/api/agents/seed-defaults') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(starterAgents), { status: 200 }),
          );
        }
        if (
          url.endsWith('/api/agents/agt_starter_architect/config-file') &&
          method === 'GET'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(configDoc), { status: 200 }),
          );
        }
        if (
          url.endsWith('/api/agents/agt_starter_artist/commands') &&
          method === 'POST'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(cmdResp), { status: 200 }),
          );
        }
        if (url.endsWith('/api/flow-graph-templates') && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(templates), { status: 200 }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createHarnessConfigApiClient('http://127.0.0.1:4321/');
    expect(await client.listHarnesses()).toHaveLength(6);
    expect(await client.seedDefaultAgents()).toHaveLength(14);
    expect((await client.getAgentConfigFile(architect.id)).backing_kind).toBe(
      'ConfigFile',
    );
    expect(
      (
        await client.executeAgentCommand('agt_starter_artist', {
          command: '/nano-banana',
        })
      ).command,
    ).toBe('/nano-banana');
    const fetchedTemplates = await client.listFlowGraphTemplates();
    expect(fetchedTemplates).toHaveLength(1);
    expect(fetchedTemplates[0]?.ui_meta?.turns).toHaveLength(5);
  });
});
