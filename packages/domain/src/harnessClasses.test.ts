import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  AgentConfigFileDocument,
  AgentProfile,
  FlowGraph,
  HarnessCommandReport,
  HarnessOverview,
} from '@prometheon/contracts';
import { useFlowGraphStore } from './flowGraphStore';
import {
  createBlankTurnAwareFlow,
  findBuiltInFlowGraphTemplate,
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
      expect(descriptor.harness_class).toBe(harness.className);
      expect(descriptor.binary_name).toBe(harness.binaryName);

      const cmdNames = new Set(
        harness.getPersonalizedCommands().map((c) => c.command),
      );
      expect(cmdNames.has('/status')).toBe(true);
      expect(cmdNames.has('/usage')).toBe(true);

      const args = harness.buildInvocationArgs({
        model: harness.defaultModel,
        effort: 'high',
        systemPrompt: 'Sys prompt',
        mainPrompt: 'Main prompt',
        capabilities: harness.capabilities,
      });
      expect(args.length).toBeGreaterThan(0);
    }

    expect(getHarnessClass('MysteryCli')).toBeUndefined();
    expect(getHarnessClass('')).toBeUndefined();

    const agy = getHarnessClass('Antigravity');
    if (agy === undefined) {
      throw new Error('expected Antigravity harness class');
    }
    const agyCommandList = agy.getPersonalizedCommands();
    const agyCommands = new Set(agyCommandList.map((c) => c.command));
    expect(agyCommands.has('/nano-banana')).toBe(true);
    const agyUsage = agyCommandList.find((c) => c.command === '/usage');
    expect(agyUsage?.args).toEqual(['usage']);
    expect(agyUsage?.output_parser).toBe('usage');
    const agyNano = agyCommandList.find((c) => c.command === '/nano-banana');
    expect(agyNano?.args).toBeUndefined();
  });

  it('creates 15 starter agents and differentiates CliHarnessClass vs ConfigFile documents', () => {
    const agents = createStarterAgents(1_700_000_000_000);
    expect(agents).toHaveLength(15);

    const rawCliAgents = agents.filter(
      (a) => a.ui_meta?.backing_kind === 'CliHarnessClass',
    );
    const configAgents = agents.filter(
      (a) => a.ui_meta?.backing_kind === 'ConfigFile',
    );
    expect(rawCliAgents).toHaveLength(6);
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
});

describe('Turn-aware flow templates & store turn actions', () => {
  beforeEach(() => {
    useFlowGraphStore.getState().loadFlow(createBlankTurnAwareFlow());
  });

  it('validates all 4 built-in templates with 0 errors and verifies Software Factory turns & edge interactions', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/prometheon-repo');
    expect(templates).toHaveLength(7);

    for (const tpl of templates) {
      expect(validateFlowGraph(tpl)).toEqual([]);
      expect(tpl.ui_meta?.is_template).toBe(true);
      expect((tpl.ui_meta?.turns.length ?? 0) >= 1).toBe(true);
    }

    const sf = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/prometheon-repo',
    );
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

    for (const id of [
      'tpl_nano_banana_studio',
      'tpl_code_qa_loop',
      'tpl_direct_cli_harness',
      'flw_single_agent',
      'tpl_parallel_fanout',
      'tpl_bounded_loop',
    ]) {
      expect(
        validateFlowGraph(findBuiltInFlowGraphTemplate(id, '/tmp/repo')),
      ).toEqual([]);
    }

    const instantiated = instantiateFlowFromTemplate(sf, 'My Factory');
    expect(instantiated.id).not.toBe(sf.id);
    expect(instantiated.name).toBe('My Factory');
    expect(instantiated.ui_meta?.is_template).toBe(false);
    expect(instantiated.ui_meta?.turns).toHaveLength(5);
    expect(validateFlowGraph(instantiated)).toEqual([]);
  });

  it('preserves ui_meta turns and supports addFlowTurn, removeFlowTurn, assignNodeToTurn, and Conversation edges', () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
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
    const harnesses: HarnessOverview[] = listCliHarnessClasses().map(
      (h, idx) => ({
        descriptor: {
          ...h.toDescriptor(),
          ...(idx === 5 ? { install_hint: 'brew install hermes' } : {}),
        },
        detection: {
          harness_id: h.provider,
          installed: idx !== 5,
          version: idx !== 5 ? '1.0.0' : null,
          resolved_path: idx !== 5 ? `/usr/local/bin/${h.binaryName}` : null,
          login: 'unknown',
        },
      }),
    );
    const starterAgents = createStarterAgents(1_700_000_000_000);
    const architect = starterAgents.find(
      (a) => a.id === 'agt_starter_architect',
    )!;
    const configDoc: AgentConfigFileDocument =
      buildAgentConfigFileDocument(architect);
    const cmdReport: HarnessCommandReport = {
      harness_id: 'Antigravity',
      command: '/usage',
      invoked: 'agy usage',
      exit_code: 0,
      timed_out: false,
      executed_at_utc_ms: 1_765_000_000_000,
      sections: [
        {
          kind: 'meters',
          title: 'Usage',
          meters: [
            {
              label: 'Gemini Models · Weekly Limit',
              used_percent: 51,
              resets_at_utc_ms: 1_797_730_349_000,
              note: '49% remaining',
              tone: 'good',
            },
          ],
        },
      ],
      raw: 'Gemini Models\tWeekly Limit Remaining\t49%\t2026-12-20T01:32:29Z\n',
    };
    const templates: FlowGraph[] = [
      findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'),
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
          url.endsWith('/api/harnesses/Antigravity/commands') &&
          method === 'POST'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(cmdReport), { status: 200 }),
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
    const listedHarnesses = await client.listHarnesses();
    expect(listedHarnesses).toHaveLength(6);
    expect(listedHarnesses[0]?.detection.installed).toBe(true);
    expect(listedHarnesses[5]?.detection.installed).toBe(false);
    expect(listedHarnesses[5]?.descriptor.install_hint).toBe(
      'brew install hermes',
    );
    expect(await client.seedDefaultAgents()).toHaveLength(15);
    expect((await client.getAgentConfigFile(architect.id)).backing_kind).toBe(
      'ConfigFile',
    );
    const report = await client.runHarnessCommand('Antigravity', {
      command: '/usage',
    });
    expect(report.command).toBe('/usage');
    expect(report.sections).toHaveLength(1);
    const fetchedTemplates = await client.listFlowGraphTemplates();
    expect(fetchedTemplates).toHaveLength(1);
    expect(fetchedTemplates[0]?.ui_meta?.turns).toHaveLength(5);
  });
});
