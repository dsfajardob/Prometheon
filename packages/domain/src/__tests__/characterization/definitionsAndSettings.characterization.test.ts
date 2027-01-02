import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type {
  AgentConfigFile,
  FlowConfigFile,
  PluginListEntry,
  SessionTemplateConfigFile,
} from '@prometheon/contracts';
import {
  FLOW_TREE_BUNDLE_SCHEMA_VERSION,
  MAX_BUNDLE_FLOWS,
  agentConfigFileToProfile,
  createDefinitionRegistry,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseAndValidateFlowTreeBundleJson,
  parseAndValidateSessionTemplateJson,
} from '../../definitionRegistry';
import {
  NOTIFICATION_ASKED_KEY,
  NOTIFICATION_BURST_CAP,
  NOTIFICATION_MORE_TAG,
  planNotifications,
  resolveNotificationPreferences,
} from '../../desktopNotifications';
import {
  FLOW_WORKSPACES_STORAGE_KEY,
  flowHasExplicitWorkspaceInput,
  forgetFlowWorkspace,
  getRememberedFlowWorkspace,
  rememberFlowWorkspace,
} from '../../flowWorkspacePrefs';
import {
  BUNDLED_AGENT_DEFINITION_FILES,
  BUNDLED_FLOW_DEFINITION_FILES,
  BUNDLED_SESSION_DEFINITION_FILES,
} from '../../generatedDefinitions';
import {
  KEYBOARD_PREFS_STORAGE_KEY,
  readSingleKeyShortcuts,
  resolveShortcut,
  writeSingleKeyShortcuts,
} from '../../keyboardShortcuts';
import { findSecretPatternMatches, hasBearerToken } from '../../secretScan';
import {
  DEFAULT_SIDEBAR_PREFS,
  SIDEBAR_PREFS_STORAGE_KEY,
  SIDEBAR_WIDTH_MAX_PX,
  SIDEBAR_WIDTH_MIN_PX,
  clampSidebarWidth,
  parseSidebarPrefs,
  readSidebarPrefs,
  sortPinnedFirst,
  toggleId,
  writeSidebarPrefs,
} from '../../sidebarPrefs';
import { validateFlowGraph } from '../../validation';

function makeMemoryStorage(initial: Readonly<Record<string, string>> = {}): Storage {
  const store = new Map<string, string>(Object.entries(initial));
  return {
    get length(): number {
      return store.size;
    },
    clear(): void {
      store.clear();
    },
    getItem(key: string): string | null {
      return store.get(key) ?? null;
    },
    key(index: number): string | null {
      return Array.from(store.keys())[index] ?? null;
    },
    removeItem(key: string): void {
      store.delete(key);
    },
    setItem(key: string, value: string): void {
      store.set(key, value);
    },
  };
}

function makeThrowingStorage(): Storage {
  const fail = (): never => {
    throw new Error('storage blocked');
  };
  return {
    get length(): number {
      return 0;
    },
    clear: fail,
    getItem: fail,
    key: fail,
    removeItem: fail,
    setItem: fail,
  };
}

function makeMinimalFlowConfig(overrides: Partial<FlowConfigFile> = {}): FlowConfigFile {
  return {
    schema_version: 1,
    flow_id: 'flw_char_custom',
    name: 'Custom Flow',
    description: 'Valid custom flow',
    is_template: false,
    engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 40, y: 200 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 640, y: 200 } },
    turns: [{ id: 'turn_1', order_index: 1, title: '1 Work', description: '', output_name: 'work', output_kind: 'Text' }],
    inputs: [],
    agents: [
      {
        node_id: 'agent-1',
        label: 'Dev',
        agent_id: 'agt_dev',
        turn_id: 'turn_1',
        position: { x: 300, y: 200 },
      },
    ],
    loops: [],
    connections: [
      {
        id: 'c_start',
        from_node: 'start',
        from_port: 'out',
        to_node: 'agent-1',
        to_port: 'prompt',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
    ...overrides,
  };
}

function makeMinimalAgentConfig(overrides: Partial<AgentConfigFile> = {}): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_char_custom',
    name: 'Char Agent',
    role: 'Developer',
    category: 'Dev',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'medium',
    system_prompt: 'Follow workspace guidelines.',
    main_prompt: 'Implement the requested change.',
    output_contract: { kind: 'text', expected_files: ['docs/summary.md'] },
    tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
    fallback_models: ['claude-haiku-4-5'],
    fallback_when_judging: true,
    capabilities: ['code-edit'],
    budgets: { timeout_secs: 300, max_turns: 12, max_consults: 2 },
    env_names: ['OPENAI_API_KEY', 'KNOWLEDGE_VECTOR_URL'],
    ...overrides,
  };
}

function makeMinimalSessionTemplate(
  overrides: Partial<SessionTemplateConfigFile> = {},
): SessionTemplateConfigFile {
  return {
    schema_version: 1,
    template_id: 'tpl_ses_char',
    name: 'Char Session',
    description: 'Characterization session template',
    flow_id: null,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    yolo_default: false,
    turns: [
      {
        id: 't1',
        order_index: 1,
        round: 1,
        title: 'Plan',
        requires: 'Brief',
        output_spec: { requirement: 'Required', expected_kind: 'Cards', description: 'Board cards' },
        human_gate: false,
        loop_label: null,
      },
    ],
    ...overrides,
  };
}

describe('DefinitionRegistry round-trip serialization (agents, flows, bundles, session templates)', () => {
  it('round-trips every bundled ConfigFile agent and returns null when exporting raw CliHarnessClass agents', () => {
    const registry = createDefinitionRegistry();
    expect(BUNDLED_AGENT_DEFINITION_FILES.length).toBeGreaterThan(0);

    let configFileCount = 0;
    let rawCliCount = 0;

    for (const entry of BUNDLED_AGENT_DEFINITION_FILES) {
      const parsed = parseAndValidateAgentConfigJson(entry.rawJson, 1_700_000_000_000);
      expect(parsed.ok, entry.fileName).toBe(true);
      if (!parsed.ok) continue;

      const exported = registry.exportAgentJson(parsed.profile);
      if (parsed.profile.ui_meta?.backing_kind === 'CliHarnessClass') {
        rawCliCount += 1;
        expect(exported, `${entry.fileName} raw CLI should not export`).toBeNull();
        continue;
      }

      configFileCount += 1;
      expect(exported, `${entry.fileName} ConfigFile must export`).not.toBeNull();
      if (exported === null) continue;

      const reparsed = parseAndValidateAgentConfigJson(exported, 1_700_000_000_000);
      expect(reparsed.ok, `${entry.fileName} reparse`).toBe(true);
      if (!reparsed.ok) continue;

      expect(reparsed.config.agent_id).toBe(parsed.config.agent_id);
      expect(reparsed.config.name).toBe(parsed.config.name);
      expect(reparsed.config.role).toBe(parsed.config.role);
      expect(reparsed.config.provider).toBe(parsed.config.provider);
      expect(reparsed.config.harness_class).toBe(parsed.config.harness_class);
      expect(reparsed.config.model).toBe(parsed.config.model);
      expect(reparsed.config.tools).toEqual(parsed.config.tools);
      expect(reparsed.config.budgets).toEqual(parsed.config.budgets);
      expect(reparsed.config.env_names ?? null).toEqual(parsed.config.env_names ?? null);
      expect(reparsed.profile).toEqual(parsed.profile);
    }

    expect(configFileCount).toBeGreaterThan(0);
    expect(rawCliCount).toBeGreaterThan(0);
  });

  it('round-trips a custom ConfigFile agent preserving env_names, fallbacks, loop_guard, plugins, and data output_contract fields', () => {
    const registry = createDefinitionRegistry();
    const richAgent = makeMinimalAgentConfig({
      output_contract: {
        kind: 'data',
        json_schema: { type: 'object', properties: { ok: { type: 'boolean' } } },
        fields: [
          { name: 'score', field_type: 'number', required: true, description: 'Numeric quality score' },
          { name: 'summary_note', field_type: 'text', required: false, description: null },
          { name: 'tags', field_type: 'list' },
        ],
      },
      fallbacks: [{ harness_id: 'Codex', model: 'gpt-5.4', effort: 'high' }],
      context_mode: 'fresh',
      loop_guard: { enabled: true, repeat_threshold: 4 },
      plugins: { knowledge: { enabled: true, switches: { brain_write: false } } },
      coordinator_commands: ['pause_session'],
      sort_index: 42,
    });

    const reg = registry.registerAgentJson(JSON.stringify(richAgent), 1_700_000_000_000);
    expect(reg.ok).toBe(true);
    if (!reg.ok) return;

    // agentConfigFileToProfile preserves and deep-clones data output_contract.fields.
    expect(reg.profile.output_contract).toEqual(richAgent.output_contract);
    if (reg.config.output_contract.kind === 'data' && reg.profile.output_contract.kind === 'data') {
      expect(reg.profile.output_contract.fields).not.toBe(reg.config.output_contract.fields);
      expect(reg.profile.output_contract.fields?.[0]).not.toBe(reg.config.output_contract.fields?.[0]);
    }

    const exported = registry.exportAgentJson(reg.profile);
    expect(exported).not.toBeNull();
    if (exported === null) return;

    const reparsed = parseAndValidateAgentConfigJson(exported, 1_700_000_000_000);
    expect(reparsed.ok).toBe(true);
    if (!reparsed.ok) return;

    expect(reparsed.config.env_names).toEqual(['OPENAI_API_KEY', 'KNOWLEDGE_VECTOR_URL']);
    expect(reparsed.config.fallbacks).toEqual(richAgent.fallbacks);
    expect(reparsed.config.context_mode).toBe('fresh');
    expect(reparsed.config.loop_guard).toEqual({ enabled: true, repeat_threshold: 4 });
    expect(reparsed.config.plugins).toEqual(richAgent.plugins);
    expect(reparsed.config.coordinator_commands).toEqual(['pause_session']);
    expect(reparsed.config.sort_index).toBe(42);
    expect(reparsed.config.output_contract).toEqual(richAgent.output_contract);
    expect(reparsed.profile.output_contract).toEqual(richAgent.output_contract);

    // Backward compatibility: legacy data contract without `fields` or with `fields: null` round-trips cleanly.
    const legacyNoFields = makeMinimalAgentConfig({
      agent_id: 'agt_legacy_no_fields',
      output_contract: { kind: 'data', json_schema: null },
    });
    const legacyParsed = registry.registerAgentJson(JSON.stringify(legacyNoFields), 1_700_000_000_000);
    expect(legacyParsed.ok).toBe(true);
    if (legacyParsed.ok) {
      expect(legacyParsed.profile.output_contract).toEqual({ kind: 'data', json_schema: null });
      expect('fields' in legacyParsed.profile.output_contract).toBe(false);
      const legacyExported = registry.exportAgentJson(legacyParsed.profile);
      expect(legacyExported).not.toBeNull();
      if (legacyExported !== null) {
        const legacyReparsed = parseAndValidateAgentConfigJson(legacyExported, 1_700_000_000_000);
        expect(legacyReparsed.ok).toBe(true);
        if (legacyReparsed.ok) {
          expect(legacyReparsed.config.output_contract).toEqual({ kind: 'data', json_schema: null });
        }
      }
    }

    const explicitNullFields = makeMinimalAgentConfig({
      agent_id: 'agt_null_fields',
      output_contract: { kind: 'data', json_schema: null, fields: null },
    });
    const nullParsed = registry.registerAgentJson(JSON.stringify(explicitNullFields), 1_700_000_000_000);
    expect(nullParsed.ok).toBe(true);
    if (nullParsed.ok) {
      expect(nullParsed.profile.output_contract).toEqual({ kind: 'data', json_schema: null, fields: null });
    }

    // Malformed/invalid `fields` overwrite attempt is refused without corrupting the already-registered valid agent.
    const badOverwrite = registry.registerAgentJson(
      JSON.stringify({
        ...richAgent,
        output_contract: { kind: 'data', json_schema: null, fields: [{ name: 'BadName', field_type: 'text' }] },
      }),
      1_700_000_000_000,
    );
    expect(badOverwrite.ok).toBe(false);
    const preserved = registry.listAgents(1_700_000_000_000).find((a) => a.id === richAgent.agent_id);
    expect(preserved?.output_contract).toEqual(richAgent.output_contract);
  });

  it('round-trips every bundled flow definition with zero structural validation errors and zero-port End nodes', () => {
    const registry = createDefinitionRegistry();
    expect(BUNDLED_FLOW_DEFINITION_FILES.length).toBeGreaterThan(0);

    for (const entry of BUNDLED_FLOW_DEFINITION_FILES) {
      const parsed = parseAndValidateFlowConfigJson(entry.rawJson);
      expect(parsed.ok, entry.fileName).toBe(true);
      if (!parsed.ok) continue;

      const endNodes = parsed.graph.nodes.filter((n) => 'End' in n.kind);
      expect(endNodes, `${entry.fileName} End count`).toHaveLength(1);
      expect(endNodes[0]?.inputs, `${entry.fileName} End inputs`).toEqual([]);
      expect(endNodes[0]?.outputs, `${entry.fileName} End outputs`).toEqual([]);
      expect(validateFlowGraph(parsed.graph), `${entry.fileName} initial validateFlowGraph`).toEqual([]);

      const exportedJson = registry.exportFlowJson(parsed.graph);
      const reparsed = parseAndValidateFlowConfigJson(exportedJson);
      expect(reparsed.ok, `${entry.fileName} round-trip parse`).toBe(true);
      if (!reparsed.ok) continue;

      expect(validateFlowGraph(reparsed.graph), `${entry.fileName} round-trip validateFlowGraph`).toEqual([]);
      expect(reparsed.config.flow_id).toBe(parsed.config.flow_id);
      expect(reparsed.config.name).toBe(parsed.config.name);
      expect(reparsed.config.is_template).toBe(parsed.config.is_template);
      expect(reparsed.config.engine_class).toBe(parsed.config.engine_class);
      expect(reparsed.config.turns.map((t) => ({ id: t.id, order: t.order_index, title: t.title }))).toEqual(
        parsed.config.turns.map((t) => ({ id: t.id, order: t.order_index, title: t.title })),
      );
      expect(reparsed.config.agents.map((a) => ({ id: a.node_id, agent_id: a.agent_id ?? null }))).toEqual(
        parsed.config.agents.map((a) => ({ id: a.node_id, agent_id: a.agent_id ?? null })),
      );
      expect(reparsed.config.connections.map((c) => c.id)).toEqual(parsed.config.connections.map((c) => c.id));
    }
  });

  it('round-trips every bundled session template and custom session template preserving cards contract detection', () => {
    const registry = createDefinitionRegistry();
    expect(BUNDLED_SESSION_DEFINITION_FILES.length).toBeGreaterThan(0);

    for (const entry of BUNDLED_SESSION_DEFINITION_FILES) {
      const parsed = parseAndValidateSessionTemplateJson(entry.rawJson);
      expect(parsed.ok, entry.fileName).toBe(true);
      if (!parsed.ok) continue;

      const exported = registry.exportSessionTemplateJson(parsed.document.template_id);
      expect(exported, `${entry.fileName} exported`).not.toBeNull();
      if (exported === null) continue;

      const reparsed = parseAndValidateSessionTemplateJson(exported);
      expect(reparsed.ok, `${entry.fileName} reparse`).toBe(true);
      if (!reparsed.ok) continue;

      expect(reparsed.document.config).toEqual(parsed.document.config);
    }

    const custom = makeMinimalSessionTemplate();
    const reg = registry.registerSessionTemplateJson(JSON.stringify(custom));
    expect(reg.ok).toBe(true);
    if (!reg.ok) return;
    expect(reg.document.has_cards_contract).toBe(true);

    const exported = registry.exportSessionTemplateJson(custom.template_id);
    expect(exported).not.toBeNull();
    if (exported === null) return;
    const reparsed = parseAndValidateSessionTemplateJson(exported);
    expect(reparsed.ok).toBe(true);
    if (reparsed.ok) {
      expect(reparsed.document.config).toEqual(custom);
      expect(reparsed.document.has_cards_contract).toBe(true);
    }
  });

  it('validates FlowTreeBundle ordering, root placement, depth, and flow-count caps', () => {
    const child = makeMinimalFlowConfig({ flow_id: 'flw_child', name: 'Child' });
    const root = makeMinimalFlowConfig({
      flow_id: 'flw_root',
      name: 'Root',
      subflow_nodes: [
        {
          node_id: 'sub-1',
          label: 'Run Child',
          flow_id: 'flw_child',
          output_kind: 'Any',
          turn_id: 'turn_1',
          position: { x: 450, y: 200 },
        },
      ],
    });

    const validBundle = parseAndValidateFlowTreeBundleJson(
      JSON.stringify({
        schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
        root_flow_id: 'flw_root',
        flows: [child, root],
      }),
    );
    expect(validBundle.ok).toBe(true);
    if (validBundle.ok) {
      expect(validBundle.graphs).toHaveLength(2);
    }

    // Reversed order (root before child) is rejected.
    const reversed = parseAndValidateFlowTreeBundleJson(
      JSON.stringify({
        schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
        root_flow_id: 'flw_root',
        flows: [root, child],
      }),
    );
    expect(reversed.ok).toBe(false);
    if (!reversed.ok) {
      expect(reversed.errors.join(' ')).toContain('must come before it');
    }

    // Duplicate flow IDs, wrong schema_version, and > MAX_BUNDLE_FLOWS are rejected.
    const dup = parseAndValidateFlowTreeBundleJson(
      JSON.stringify({
        schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
        root_flow_id: 'flw_child',
        flows: [child, child],
      }),
    );
    expect(dup.ok).toBe(false);

    const badVersion = parseAndValidateFlowTreeBundleJson(
      JSON.stringify({ schema_version: 2, root_flow_id: 'flw_child', flows: [child] }),
    );
    expect(badVersion.ok).toBe(false);

    const tooMany = parseAndValidateFlowTreeBundleJson(
      JSON.stringify({
        schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
        root_flow_id: 'flw_0',
        flows: Array.from({ length: MAX_BUNDLE_FLOWS + 1 }, (_, i) =>
          makeMinimalFlowConfig({ flow_id: `flw_${String(i)}` }),
        ),
      }),
    );
    expect(tooMany.ok).toBe(false);
  });
});

describe('Zero-credential secret-pattern refusal vs bare env_names', () => {
  it('refuses secret-shaped values in agents, flows, bundles, and session templates while permitting bare env_names and Bearer prose', () => {
    const secretPayloads: readonly (readonly [string, string])[] = [
      ['sk-live-a1b2c3d4e5f6g7h8i9j0', 'sk-*'],
      ['sk-ant-a1b2c3d4e5f6g7h8i9j0', 'sk-*'],
      ['ghp_1234567890abcdefghij', 'ghp_*'],
      ['AIzaSyA1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6q', 'AIza*'],
      ['AKIAIOSFODNN7EXAMPLE', 'AKIA*'],
      ['xoxb-1234567890-abcdefghij', 'xoxb-*'],
      ['-----BEGIN RSA PRIVATE KEY-----\nMIIE...', 'private-key-header'],
      ['ANTHROPIC_API_KEY=abc123def456ghi789', 'ANTHROPIC_API_KEY'],
      ['OPENAI_API_KEY: "token_1234567890abcd"', 'OPENAI_API_KEY'],
      ['Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload', 'bearer-token'],
    ];

    for (const [secret, expectedHit] of secretPayloads) {
      if (expectedHit === 'bearer-token') {
        expect(hasBearerToken(secret), secret).toBe(true);
      } else {
        expect(findSecretPatternMatches(secret), secret).toContain(expectedHit);
      }

      const badAgent = parseAndValidateAgentConfigJson(
        JSON.stringify(makeMinimalAgentConfig({ system_prompt: `Use ${secret}` })),
      );
      expect(badAgent.ok, `agent ${expectedHit}`).toBe(false);
      if (!badAgent.ok) expect(badAgent.errors[0]).toContain(expectedHit);

      const badFlow = parseAndValidateFlowConfigJson(
        JSON.stringify(makeMinimalFlowConfig({ description: `Config: ${secret}` })),
      );
      expect(badFlow.ok, `flow ${expectedHit}`).toBe(false);
      if (!badFlow.ok) expect(badFlow.errors[0]).toContain(expectedHit);

      const badSession = parseAndValidateSessionTemplateJson(
        JSON.stringify(makeMinimalSessionTemplate({ description: `Note: ${secret}` })),
      );
      expect(badSession.ok, `session ${expectedHit}`).toBe(false);
      if (!badSession.ok) expect(badSession.errors[0]).toContain(expectedHit);

      const badBundle = parseAndValidateFlowTreeBundleJson(
        JSON.stringify({
          schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
          root_flow_id: 'flw_char_custom',
          flows: [makeMinimalFlowConfig({ description: `Bundle: ${secret}` })],
        }),
      );
      expect(badBundle.ok, `bundle ${expectedHit}`).toBe(false);
      if (!badBundle.ok) expect(badBundle.errors[0]).toContain(expectedHit);
    }

    // Exact length boundary on AIza*: 34 chars after prefix passes, 35 chars triggers AIza*.
    expect(findSecretPatternMatches(`AIza${'a'.repeat(34)}`)).toEqual([]);
    expect(findSecretPatternMatches(`AIza${'a'.repeat(35)}`)).toEqual(['AIza*']);

    // Bare env_names (without assigned values) and ordinary prose mentioning Bearer auth MUST pass.
    const cleanAgent = parseAndValidateAgentConfigJson(
      JSON.stringify(
        makeMinimalAgentConfig({
          system_prompt: 'Implement Bearer authentication using env vars OPENAI_API_KEY and ANTHROPIC_API_KEY.',
          env_names: ['OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY', 'GITHUB_TOKEN'],
        }),
      ),
    );
    expect(cleanAgent.ok).toBe(true);

    const cleanFlow = parseAndValidateFlowConfigJson(
      JSON.stringify(
        makeMinimalFlowConfig({
          description: 'Uses Bearer authentication via OPENAI_API_KEY in host environment.',
          code_nodes: [
            {
              node_id: 'code-1',
              label: 'Script',
              language: 'Python',
              script: 'import os\nprint(bool(os.environ.get("OPENAI_API_KEY")))',
              output_kind: 'Text',
              env_names: ['OPENAI_API_KEY'],
              turn_id: 'turn_1',
              position: { x: 450, y: 200 },
            },
          ],
        }),
      ),
    );
    expect(cleanFlow.ok).toBe(true);
  });
});

describe('Malformed, partial, legacy, and unknown-version JSON fail predictably without corrupting registry state', () => {
  it('leaves previously registered valid definitions completely uncorrupted across all failure modes', () => {
    const registry = createDefinitionRegistry();
    const validAgent = makeMinimalAgentConfig();
    const validFlow = makeMinimalFlowConfig();
    const validTemplateFlow = makeMinimalFlowConfig({ flow_id: 'tpl_char_custom', is_template: true });
    const validSession = makeMinimalSessionTemplate();

    expect(registry.registerAgentJson(JSON.stringify(validAgent), 1000).ok).toBe(true);
    expect(registry.registerFlowJson(JSON.stringify(validFlow)).ok).toBe(true);
    expect(registry.registerFlowJson(JSON.stringify(validTemplateFlow), { asTemplate: true }).ok).toBe(true);
    expect(registry.registerSessionTemplateJson(JSON.stringify(validSession)).ok).toBe(true);

    const agentsBefore = structuredClone(registry.listAgents(1000));
    const flowsBefore = structuredClone(registry.listCreatedFlows());
    const templatesBefore = structuredClone(registry.listFlowTemplates());
    const sessionsBefore = structuredClone(registry.listSessionTemplates());

    const badJsonInputs: readonly string[] = [
      '',
      '{not valid json',
      'null',
      '[]',
      '42',
      '"hello"',
      '{}',
      JSON.stringify({ schema_version: 99 }),
    ];

    for (const raw of badJsonInputs) {
      const a = registry.registerAgentJson(raw, 1000);
      expect(a.ok, `agent bad input ${raw}`).toBe(false);
      if (!a.ok) expect(a.errors.length).toBeGreaterThan(0);

      const f = registry.registerFlowJson(raw);
      expect(f.ok, `flow bad input ${raw}`).toBe(false);
      if (!f.ok) expect(f.errors.length).toBeGreaterThan(0);

      const s = registry.registerSessionTemplateJson(raw);
      expect(s.ok, `session bad input ${raw}`).toBe(false);
      if (!s.ok) expect(s.errors.length).toBeGreaterThan(0);
    }

    // Domain-specific rejections attempting to overwrite existing IDs with invalid schema_version,
    // unsafe IDs, mismatched harness_class, wrong engine_class, End connections, or empty turns.
    const invalidAgentAttempts: readonly string[] = [
      JSON.stringify({ ...validAgent, schema_version: 2 }),
      JSON.stringify({ ...validAgent, definition_version: 0 }),
      JSON.stringify({ ...validAgent, agent_id: '../escape' }),
      JSON.stringify({ ...validAgent, harness_class: 'CodexHarness' }),
      JSON.stringify({ ...validAgent, provider: 'UnknownCli' }),
      JSON.stringify({ ...validAgent, budgets: { timeout_secs: 0 } }),
    ];
    for (const raw of invalidAgentAttempts) {
      const res = registry.registerAgentJson(raw, 1000);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.errors.length).toBeGreaterThan(0);
    }

    const invalidFlowAttempts: readonly string[] = [
      JSON.stringify({ ...validFlow, schema_version: 3 }),
      JSON.stringify({ ...validFlow, definition_version: -5 }),
      JSON.stringify({ ...validFlow, flow_id: 'bad/path' }),
      JSON.stringify({ ...validFlow, engine_class: 'LegacyEngine' }),
      JSON.stringify({
        ...validFlow,
        connections: [
          ...validFlow.connections,
          { id: 'bad_end', from_node: 'agent-1', from_port: 'text', to_node: 'end', to_port: 'in', kind: 'Forward' },
        ],
      }),
    ];
    for (const raw of invalidFlowAttempts) {
      const res = registry.registerFlowJson(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.errors.length).toBeGreaterThan(0);
    }

    const invalidSessionAttempts: readonly string[] = [
      JSON.stringify({ ...validSession, schema_version: 2 }),
      JSON.stringify({ ...validSession, template_id: 'bad id' }),
      JSON.stringify({ ...validSession, turns: [] }),
      JSON.stringify({ ...validSession, turns: [{ ...validSession.turns[0], round: 0 }] }),
    ];
    for (const raw of invalidSessionAttempts) {
      const res = registry.registerSessionTemplateJson(raw);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.errors.length).toBeGreaterThan(0);
    }

    // Registry state MUST be bit-for-bit identical to the snapshot before all failed registrations.
    expect(registry.listAgents(1000)).toEqual(agentsBefore);
    expect(registry.listCreatedFlows()).toEqual(flowsBefore);
    expect(registry.listFlowTemplates()).toEqual(templatesBefore);
    expect(registry.listSessionTemplates()).toEqual(sessionsBefore);
  });

  it('migrates legacy top-level boolean plugin switches without overwriting explicit plugin switch overrides', () => {
    const installedPlugin: PluginListEntry = {
      manifest: {
        schema_version: 2,
        plugin_id: 'knowledge',
        name: 'Knowledge',
        version: '2.0.0',
        description: 'Knowledge plugin',
        capabilities: ['mcp_tools'],
        mcp_server: { command: 'node', args: ['server.mjs'], transport: 'stdio' },
        env_names: [],
        settings_schema: [],
        contributes: {
          agent_switches: [
            { id: 'knowledge_enabled', label: 'Knowledge', description: 'Read knowledge', writes: false },
            { id: 'brain_write', label: 'Brain Write', description: 'Write knowledge', writes: true },
          ],
        },
      },
      state: 'on',
      compatibility: { status: 'compatible' },
      trust_review: {
        runs: [],
        reads_env: [],
        writes: [],
        network_hosts: [],
        uses_grants: [],
        spends_quota: false,
        script_files: [],
      },
      review_hash: '0'.repeat(64),
      env: [],
    };

    const legacyConfig: AgentConfigFile & Readonly<Record<string, unknown>> = {
      ...makeMinimalAgentConfig({
        plugins: { knowledge: { switches: { brain_write: false } } },
      }),
      knowledge_enabled: true,
      brain_write: true, // must NOT overwrite explicit false
    };

    const profile = agentConfigFileToProfile(legacyConfig, 1000, [installedPlugin]);
    expect(profile.ui_meta?.plugins?.['knowledge']?.switches).toEqual({
      knowledge_enabled: true,
      brain_write: false,
    });
  });
});

describe('Persistent localStorage settings contracts (contracts.md §5.2)', () => {
  beforeEach(() => {
    globalThis.localStorage.clear();
  });

  afterEach(() => {
    globalThis.localStorage.clear();
  });

  it('pins the exact frozen localStorage key names in @prometheon/domain', () => {
    expect(SIDEBAR_PREFS_STORAGE_KEY).toBe('prometheon.sidebar.v1');
    expect(KEYBOARD_PREFS_STORAGE_KEY).toBe('prometheon.keyboard.v1');
    expect(NOTIFICATION_ASKED_KEY).toBe('prometheon.notifications.asked.v1');
    expect(FLOW_WORKSPACES_STORAGE_KEY).toBe('prometheon.flowWorkspaces.v1');
  });

  it('round-trips sidebarPrefs, clamps width, sanitizes partial/legacy/malformed JSON, and degrades safely on storage errors', () => {
    const storage = makeMemoryStorage();
    const custom = {
      collapsed: true,
      sidebarWidthPx: 295,
      pinnedProjectIds: ['prj_1', 'prj_2'],
      pinnedFlowIds: ['flw_1'],
      expandedProjectIds: ['prj_1'],
      showArchived: true,
      archivedShownIn: ['sessions', 'agents'] as const,
    };
    writeSidebarPrefs(storage, custom);
    expect(readSidebarPrefs(storage)).toEqual(custom);

    expect(clampSidebarWidth(100)).toBe(SIDEBAR_WIDTH_MIN_PX);
    expect(clampSidebarWidth(500)).toBe(SIDEBAR_WIDTH_MAX_PX);
    expect(clampSidebarWidth(Number.NaN)).toBe(DEFAULT_SIDEBAR_PREFS.sidebarWidthPx);
    expect(clampSidebarWidth(Number.POSITIVE_INFINITY)).toBe(DEFAULT_SIDEBAR_PREFS.sidebarWidthPx);

    // Malformed and non-object JSON fall back to DEFAULT_SIDEBAR_PREFS cleanly.
    for (const raw of [null, '', '{broken', 'null', '[]', '123', '"text"']) {
      expect(parseSidebarPrefs(raw), String(raw)).toEqual(DEFAULT_SIDEBAR_PREFS);
    }

    // Partial & legacy JSON with unknown keys, invalid types, duplicates, and out-of-range width.
    const sanitized = parseSidebarPrefs(
      JSON.stringify({
        collapsed: true,
        sidebarWidthPx: 999,
        pinnedProjectIds: ['p1', '', 42, 'p1', 'p2'],
        pinnedFlowIds: 'not-an-array',
        showArchived: 'yes',
        archivedShownIn: ['agents', 'legacy_removed', 'sessions', 'agents'],
        unknownLegacyField: 123,
      }),
    );
    expect(sanitized).toEqual({
      collapsed: true,
      sidebarWidthPx: SIDEBAR_WIDTH_MAX_PX,
      pinnedProjectIds: ['p1', 'p2'],
      pinnedFlowIds: [],
      expandedProjectIds: [],
      showArchived: false,
      archivedShownIn: ['sessions', 'agents'], // canonical ARCHIVED_LISTS order
    });

    // Storage adapter errors never throw.
    const broken = makeThrowingStorage();
    expect(readSidebarPrefs(broken)).toEqual(DEFAULT_SIDEBAR_PREFS);
    expect(() => {
      writeSidebarPrefs(broken, custom);
    }).not.toThrow();

    expect(toggleId(['a', 'b'], 'c')).toEqual(['a', 'b', 'c']);
    expect(toggleId(['a', 'b'], 'a')).toEqual(['b']);
    expect(sortPinnedFirst(['x', 'y', 'z'], ['z', 'x'], (id) => id)).toEqual(['x', 'z', 'y']);
  });

  it('round-trips keyboard shortcut prefs, handles malformed storage, and preserves safe-theme Mod+Alt+Shift+0 everywhere', () => {
    const storage = makeMemoryStorage();
    expect(readSingleKeyShortcuts(storage)).toBe(true);
    writeSingleKeyShortcuts(storage, false);
    expect(readSingleKeyShortcuts(storage)).toBe(false);
    writeSingleKeyShortcuts(storage, true);
    expect(readSingleKeyShortcuts(storage)).toBe(true);

    // Malformed/partial/non-boolean storage falls back safely to default true.
    for (const raw of ['{bad', 'null', '[]', JSON.stringify({ singleKeys: 'false' }), '{}']) {
      expect(readSingleKeyShortcuts(makeMemoryStorage({ [KEYBOARD_PREFS_STORAGE_KEY]: raw })), raw).toBe(true);
    }
    expect(readSingleKeyShortcuts(makeThrowingStorage())).toBe(true);
    expect(() => {
      writeSingleKeyShortcuts(makeThrowingStorage(), false);
    }).not.toThrow();

    // Safe-theme escape hatch (Mod+Alt+Shift+0) MUST work even while typing, over a dialog, and with single keys off.
    expect(
      resolveShortcut(
        { key: ')', code: 'Digit0', metaKey: true, ctrlKey: false, altKey: true, shiftKey: true, editable: true, dialogOpen: true },
        false,
        false,
      ),
    ).toEqual({ action: { kind: 'safe-theme' }, pendingGo: false });

    // Single-key shortcuts are suppressed when editable, dialogOpen, or singleKeysOn is false.
    expect(
      resolveShortcut(
        { key: '?', metaKey: false, ctrlKey: false, altKey: false, editable: true, dialogOpen: false },
        false,
        true,
      ),
    ).toEqual({ action: null, pendingGo: false });
    expect(
      resolveShortcut(
        { key: '?', metaKey: false, ctrlKey: false, altKey: false, editable: false, dialogOpen: false },
        false,
        true,
      ),
    ).toEqual({ action: { kind: 'shortcuts' }, pendingGo: false });
  });

  it('persists flow workspace paths strictly for explicit absolute paths and ignores corrupted/relative entries without losing valid state', () => {
    rememberFlowWorkspace('flw_a', '/Users/dev/project-a');
    rememberFlowWorkspace('flw_win', 'C:\\work\\repo');
    rememberFlowWorkspace('flw_unc', '\\\\fileserver\\share\\repo');
    // Relative / blank paths MUST be ignored without corrupting existing entries.
    rememberFlowWorkspace('flw_rel', 'relative/path');
    rememberFlowWorkspace('flw_dot', './repo');
    rememberFlowWorkspace('flw_a', '   ');

    expect(getRememberedFlowWorkspace('flw_a')).toBe('/Users/dev/project-a');
    expect(getRememberedFlowWorkspace('flw_win')).toBe('C:\\work\\repo');
    expect(getRememberedFlowWorkspace('flw_unc')).toBe('\\\\fileserver\\share\\repo');
    expect(getRememberedFlowWorkspace('flw_rel')).toBeNull();
    expect(getRememberedFlowWorkspace('flw_dot')).toBeNull();

    // Corrupted JSON degrades safely to null.
    globalThis.localStorage.setItem(FLOW_WORKSPACES_STORAGE_KEY, '{corrupted');
    expect(getRememberedFlowWorkspace('flw_a')).toBeNull();

    // Partially valid JSON preserves valid absolute entries while dropping relative/non-string ones.
    globalThis.localStorage.setItem(
      FLOW_WORKSPACES_STORAGE_KEY,
      JSON.stringify({ flw_good: '/abs/ok', flw_bad: 'rel/path', flw_num: 123 }),
    );
    expect(getRememberedFlowWorkspace('flw_good')).toBe('/abs/ok');
    expect(getRememberedFlowWorkspace('flw_bad')).toBeNull();
    expect(getRememberedFlowWorkspace('flw_num')).toBeNull();

    // Forgetting the last valid entry removes the storage key cleanly.
    forgetFlowWorkspace('flw_good');
    expect(globalThis.localStorage.getItem(FLOW_WORKSPACES_STORAGE_KEY)).toBeNull();

    expect(flowHasExplicitWorkspaceInput([])).toBe(false);
    expect(
      flowHasExplicitWorkspaceInput([
        {
          id: 'in_ws',
          label: 'Repo',
          position: { x: 0, y: 0 },
          inputs: [],
          outputs: [],
          kind: {
            Input: {
              value: {
                Workspace: { repo_root: '/Users/dev/project-a', commit_sha: 'HEAD', hidden_ref: 'HEAD', diff_asset: null },
              },
            },
          },
        },
      ]),
    ).toBe(true);
    expect(
      flowHasExplicitWorkspaceInput([
        {
          id: 'in_ws_rel',
          label: 'Repo',
          position: { x: 0, y: 0 },
          inputs: [],
          outputs: [],
          kind: {
            Input: {
              value: {
                Workspace: { repo_root: './relative', commit_sha: 'HEAD', hidden_ref: 'HEAD', diff_asset: null },
              },
            },
          },
        },
      ]),
    ).toBe(false);
  });

  it('pins desktop notification defaults, first-snapshot silence, kind filtering, and burst capping', () => {
    expect(resolveNotificationPreferences(null)).toEqual({
      enabled: false,
      kinds: ['needs_you', 'session_ended', 'quota_exhausted'],
      sound: true,
    });

    const mkItem = (id: string, kind: 'HumanReviewGate' | 'QuotaExhausted' = 'HumanReviewGate') => ({
      id,
      kind,
      sentence: `Item ${id}`,
      session_id: 'ses_1',
      session_title: 'Session 1',
      project_id: null,
      project_name: 'Project',
      action_label: 'Open',
      waiting_since_utc_ms: 1000,
    });

    // First snapshot (previous === null) emits zero notifications even when enabled.
    expect(
      planNotifications(null, { items: [mkItem('1')], activity: [] }, { enabled: true }),
    ).toEqual([]);

    // Burst beyond NOTIFICATION_BURST_CAP (3) emits 3 items + 1 summary notification tagged NOTIFICATION_MORE_TAG.
    const burst = planNotifications(
      { items: [mkItem('old')], activity: [] },
      {
        items: [mkItem('old'), mkItem('n1'), mkItem('n2'), mkItem('n3'), mkItem('n4', 'QuotaExhausted'), mkItem('n5')],
        activity: [],
      },
      { enabled: true },
    );
    expect(burst).toHaveLength(NOTIFICATION_BURST_CAP + 1);
    expect(burst[NOTIFICATION_BURST_CAP]).toEqual({
      kind: 'more',
      tag: NOTIFICATION_MORE_TAG,
      title: 'Prometheon',
      body: '2 more on Home.',
      sessionId: null,
    });
  });
});
