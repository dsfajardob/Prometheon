import { describe, expect, it } from 'vitest';
import {
  SESSION_VIEW_TABS,
  activePluginSwitches,
  clearPluginSwitch,
  createPluginRegistry,
  getPluginSwitchValue,
  setPluginSwitch,
} from '@prometheon/contracts';
import type {
  FlowNode,
  HarnessScreenPlugin,
  InspectorPlugin,
  NodeKind,
  NodeKindTag,
  NodePlugin,
  OutputKind,
  OutputRendererPlugin,
  PluginListEntry,
  SessionViewId,
  SessionViewPlugin,
  SettingsSectionPlugin,
} from '@prometheon/contracts';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import {
  assetOutputRendererPlugin,
  codeNodeInspectorPlugin,
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from '@prometheon/inspectors';
import {
  antigravityHarnessScreenPlugin,
  claudeCodeHarnessScreenPlugin,
  codexHarnessScreenPlugin,
  createDefaultPluginRegistry,
  defaultHarnessScreenPlugin,
  hermesHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  piHarnessScreenPlugin,
} from '../../registry';

function stubNodePlugin(kind: NodeKindTag, tag = 'v1'): NodePlugin {
  return {
    kind,
    displayName: `${kind}:${tag}`,
    description: `${kind} plugin (${tag})`,
    accentClass: '',
    createDefaultNode: (id, position) => ({
      id,
      label: `${kind}:${tag}`,
      position,
      kind: { Start: {} },
      inputs: [],
      outputs: [],
    }),
    getPorts: () => ({ inputs: [], outputs: [] }),
    CardComponent: () => null,
  };
}

const REQUIRED_NODE_KINDS: readonly NodeKindTag[] = [
  'Start',
  'End',
  'Input',
  'Agent',
  'LoopController',
  'Router',
];

function coreNodePlugins(): readonly NodePlugin[] {
  return REQUIRED_NODE_KINDS.map((kind) => stubNodePlugin(kind));
}

function stubInspector(
  id: string,
  predicate: (node: FlowNode) => boolean,
): InspectorPlugin {
  return {
    id,
    label: id,
    supports: predicate,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

function stubHarnessScreen(harnessClass: string): HarnessScreenPlugin {
  return {
    harnessClass,
    load: () => Promise.resolve({ Screen: () => null, commandDisplays: {} }),
  };
}

function stubSessionView(id: SessionViewId): SessionViewPlugin {
  return {
    id,
    label: id,
    isAvailable: () => true,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

function stubOutputRenderer(kind: OutputKind): OutputRendererPlugin {
  return {
    kind,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

function stubSettingsSection(id: string, order: number): SettingsSectionPlugin {
  return {
    id,
    label: id,
    order,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

const EMPTY_TRUST = {
  runs: [],
  reads_env: [],
  writes: [],
  network_hosts: [],
  uses_grants: [],
  spends_quota: false,
  script_files: [],
};

function makeExternalPluginEntry(
  pluginId: string,
  state: PluginListEntry['state'],
  switchId: string,
): PluginListEntry {
  return {
    manifest: {
      schema_version: 2,
      plugin_id: pluginId,
      name: pluginId,
      version: '1.0.0',
      description: 'Characterization plugin',
      capabilities: [],
      env_names: [],
      settings_schema: [],
      contributes: {
        agent_switches: [
          {
            id: switchId,
            label: switchId,
            description: 'Switch',
            default_on: false,
            writes: false,
          },
        ],
      },
    },
    state,
    compatibility: { status: 'compatible' },
    trust_review: EMPTY_TRUST,
    review_hash: `rev_${pluginId}`,
    env: [],
    record: {
      plugin_id: pluginId,
      source_id: 'src_char',
      version: '1.0.0',
      pin: { kind: 'content_hash', hash: `hash_${pluginId}` },
      approval: {
        status: 'approved',
        review: EMPTY_TRUST,
        approved_at_utc_ms: 1,
        review_hash: `rev_${pluginId}`,
      },
      app_enabled: state === 'on',
    },
  };
}

describe('createDefaultPluginRegistry frozen contracts', () => {
  it('registers all 8 canonical node kinds, maps legacy Harness to Agent, and preserves visual-only End invariant', () => {
    const registry = createDefaultPluginRegistry();

    const allTags: readonly NodeKindTag[] = [
      'Start',
      'End',
      'Input',
      'Agent',
      'Code',
      'LoopController',
      'Router',
      'SubFlow',
    ];
    for (const tag of allTags) {
      expect(registry.nodes[tag].kind).toBe(tag);
    }

    // Legacy Harness node kind resolves cleanly to the Agent node plugin.
    const legacyHarnessKind: NodeKind = {
      Harness: {
        cli_bin: 'echo',
        args_template: [],
        prompt_template: '',
        output_globs: [],
      },
    };
    expect(registry.getNodePlugin(legacyHarnessKind)).toBe(registry.nodes.Agent);

    // Visual-only End anchor invariant: zero inputs and zero outputs.
    const endNode = registry.nodes.End.createDefaultNode('end_char', { x: 100, y: 100 });
    expect(registry.nodes.End.getPorts(endNode)).toEqual({ inputs: [], outputs: [] });
  });

  it('registers all 6 starter harness screens, 7 output kinds, 9 session views in frozen order, and 12 sorted settings sections', () => {
    const registry = createDefaultPluginRegistry();

    expect(registry.getHarnessScreen('ClaudeCodeHarness')).toBe(claudeCodeHarnessScreenPlugin);
    expect(registry.getHarnessScreen('CodexHarness')).toBe(codexHarnessScreenPlugin);
    expect(registry.getHarnessScreen('OpenCodeHarness')).toBe(openCodeHarnessScreenPlugin);
    expect(registry.getHarnessScreen('AntigravityHarness')).toBe(antigravityHarnessScreenPlugin);
    expect(registry.getHarnessScreen('HermesHarness')).toBe(hermesHarnessScreenPlugin);
    expect(registry.getHarnessScreen('PiHarness')).toBe(piHarnessScreenPlugin);
    expect(registry.getHarnessScreen('UnknownFutureHarness')).toBe(defaultHarnessScreenPlugin);

    expect(registry.getOutputRenderer('Text')).toBe(textOutputRendererPlugin);
    expect(registry.getOutputRenderer('Data')).toBe(dataOutputRendererPlugin);
    expect(registry.getOutputRenderer('Verdict')).toBe(verdictOutputRendererPlugin);
    expect(registry.getOutputRenderer('Asset')).toBe(assetOutputRendererPlugin);
    for (const fallbackKind of ['Any', 'Code', 'Cards'] as const) {
      expect(registry.getOutputRenderer(fallbackKind)).toBe(defaultOutputRendererPlugin);
    }

    // Session views match frozen 9-view order and board availability is contract-driven by Cards.
    const views = registry.listSessionViews();
    expect(views.map((v) => v.id)).toEqual([...SESSION_VIEW_TABS]);

    const boardView = views.find((v) => v.id === 'board');
    expect(boardView).toBeDefined();
    if (boardView !== undefined) {
      const textOnlySession = makeSession({
        turns: [
          makeTurn({
            output_spec: { requirement: 'Required', expected_kind: 'Text', description: '' },
          }),
        ],
      });
      const cardsSession = makeSession({
        turns: [
          makeTurn({
            output_spec: { requirement: 'Required', expected_kind: 'Cards', description: '' },
          }),
        ],
      });
      expect(boardView.isAvailable({ session: textOnlySession, agents: [], flows: [] })).toBe(false);
      expect(boardView.isAvailable({ session: cardsSession, agents: [], flows: [] })).toBe(true);
    }

    // Settings sections are sorted ascending by (order, id) with unique IDs.
    const sections = registry.listSettingsSections();
    expect(sections.map((s) => s.id)).toEqual([
      'personal',
      'defaults',
      'orchestrator',
      'appearance',
      'notifications',
      'projects',
      'runtime',
      'plans',
      'plugins',
      'data',
      'keyboard',
      'about',
    ]);
    expect(new Set(sections.map((s) => s.id)).size).toBe(sections.length);

    // Code node inspector matches Code nodes and not End nodes.
    const codeNode = registry.nodes.Code.createDefaultNode('code_1', { x: 0, y: 0 });
    const endNode = registry.nodes.End.createDefaultNode('end_1', { x: 0, y: 0 });
    expect(registry.getInspectorsForNode(codeNode)).toContain(codeNodeInspectorPlugin);
    expect(registry.getInspectorsForNode(endNode)).not.toContain(codeNodeInspectorPlugin);
  });
});

describe('createPluginRegistry registration, duplicate handling, lookup, and cleanup/isolation', () => {
  it.each(REQUIRED_NODE_KINDS)(
    'throws when required core node plugin %s is missing',
    (missingKind) => {
      const incomplete = coreNodePlugins().filter((plugin) => plugin.kind !== missingKind);
      expect(() => createPluginRegistry(incomplete, [])).toThrow(/requires Start, End, Input, Agent, LoopController, and Router/u);
    },
  );

  it('falls back optional Code and SubFlow kinds to Agent when omitted, and uses dedicated plugins when supplied', () => {
    const minimal = createPluginRegistry(coreNodePlugins(), []);
    expect(minimal.nodes.Code).toBe(minimal.nodes.Agent);
    expect(minimal.nodes.SubFlow).toBe(minimal.nodes.Agent);

    const customCode = stubNodePlugin('Code', 'custom');
    const customSubFlow = stubNodePlugin('SubFlow', 'custom');
    const full = createPluginRegistry([...coreNodePlugins(), customCode, customSubFlow], []);
    expect(full.nodes.Code).toBe(customCode);
    expect(full.nodes.SubFlow).toBe(customSubFlow);
  });

  it('characterizes duplicate registration semantics across node, screen, renderer, session view, and settings section points', () => {
    // Node plugins: last registration for a given kind wins.
    const firstAgent = stubNodePlugin('Agent', 'first');
    const secondAgent = stubNodePlugin('Agent', 'second');
    const firstScreen = stubHarnessScreen('AlphaHarness');
    const secondScreen = stubHarnessScreen('AlphaHarness');
    const firstRenderer = stubOutputRenderer('Text');
    const secondRenderer = stubOutputRenderer('Text');

    const registry = createPluginRegistry([...coreNodePlugins(), firstAgent, secondAgent], [], {
      harnessScreens: [firstScreen, secondScreen],
      outputRenderers: [firstRenderer, secondRenderer],
    });

    expect(registry.nodes.Agent).toBe(secondAgent);
    // Harness screens and output renderers use `.find()`, so first registration wins.
    expect(registry.getHarnessScreen('AlphaHarness')).toBe(firstScreen);
    expect(registry.getOutputRenderer('Text')).toBe(firstRenderer);

    // Session views and settings sections strictly reject duplicate IDs.
    expect(() =>
      createPluginRegistry(coreNodePlugins(), [], {
        sessionViews: [stubSessionView('summary'), stubSessionView('summary')],
      }),
    ).toThrow(/summary/u);

    expect(() =>
      createPluginRegistry(coreNodePlugins(), [], {
        settingsSections: [stubSettingsSection('dup', 10), stubSettingsSection('dup', 50)],
      }),
    ).toThrow(/dup/u);
  });

  it('filters inspectors by supports(node) in registration order', () => {
    const nodeA: FlowNode = {
      id: 'n_agent',
      label: 'Agent',
      position: { x: 0, y: 0 },
      kind: { Agent: { output_globs: [] } },
      inputs: [],
      outputs: [],
    };
    const nodeStart: FlowNode = {
      id: 'n_start',
      label: 'Start',
      position: { x: 0, y: 0 },
      kind: { Start: {} },
      inputs: [],
      outputs: [],
    };

    const allInspector = stubInspector('all', () => true);
    const agentOnly = stubInspector('agent-only', (n) => 'Agent' in n.kind);
    const neverMatches = stubInspector('never', () => false);

    const registry = createPluginRegistry(coreNodePlugins(), [
      allInspector,
      agentOnly,
      neverMatches,
    ]);

    expect(registry.getInspectorsForNode(nodeA)).toEqual([allInspector, agentOnly]);
    expect(registry.getInspectorsForNode(nodeStart)).toEqual([allInspector]);
  });

  it('keeps registry instances isolated (rebuilding without an extension cleanly unloads it) and prunes plugin switches on disable/clear', () => {
    const customSection = stubSettingsSection('beta', 25);
    const inputSections = [stubSettingsSection('gamma', 25), customSection];
    const withExtension = createPluginRegistry(coreNodePlugins(), [], {
      harnessScreens: [stubHarnessScreen('TempHarness')],
      sessionViews: [stubSessionView('plan'), stubSessionView('summary')],
      settingsSections: inputSections,
    });

    // Mutating caller's input array after build does not alter sorted settings sections.
    inputSections.push(stubSettingsSection('alpha', 5));
    expect(withExtension.listSettingsSections().map((s) => s.id)).toEqual(['beta', 'gamma']);
    expect(withExtension.listSessionViews().map((v) => v.id)).toEqual(['summary', 'plan']);
    expect(withExtension.getHarnessScreen('TempHarness')).toBeDefined();

    // Creating a new registry without the extension leaves zero residual entries.
    const unloaded = createPluginRegistry(coreNodePlugins(), []);
    expect(unloaded.getHarnessScreen('TempHarness')).toBeUndefined();
    expect(unloaded.listSessionViews()).toEqual([]);
    expect(unloaded.listSettingsSections()).toEqual([]);

    // Runtime external plugin switches disappear when a plugin transitions from 'on' to 'off',
    // and clearing the last switch prunes the plugin override map back to undefined.
    const enabled = makeExternalPluginEntry('knowledge', 'on', 'brain_write');
    const disabled = makeExternalPluginEntry('knowledge', 'off', 'brain_write');
    expect(activePluginSwitches([enabled]).map((s) => `${s.pluginId}:${s.switchDef.id}`)).toEqual([
      'knowledge:brain_write',
    ]);
    expect(activePluginSwitches([disabled])).toEqual([]);

    const withSwitch = setPluginSwitch(undefined, 'knowledge', 'brain_write', true);
    expect(getPluginSwitchValue(withSwitch, 'knowledge', 'brain_write')).toBe(true);
    expect(clearPluginSwitch(withSwitch, 'knowledge', 'brain_write')).toBeUndefined();
  });
});
