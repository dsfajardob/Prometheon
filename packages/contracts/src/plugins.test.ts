import { describe, expect, it } from 'vitest';
import {
  createDefaultPortsForKind,
  createPluginRegistry,
  getFlowValueDataType,
  getNodeKindTag,
  isPortCompatible,
} from './plugins';
import type {
  HarnessScreenPlugin,
  NodeKindTag,
  NodePlugin,
  OutputRendererPlugin,
  SessionViewId,
  SessionViewPlugin,
  SettingsSectionPlugin,
} from './plugins';

function nodePlugin(kind: NodeKindTag): NodePlugin {
  return {
    kind,
    displayName: kind,
    description: '',
    accentClass: '',
    createDefaultNode: (id, position) => ({
      id,
      label: kind,
      position,
      kind: { Start: {} },
      inputs: [],
      outputs: [],
    }),
    getPorts: () => ({ inputs: [], outputs: [] }),
    CardComponent: () => null,
  };
}

const NODE_PLUGINS = (
  ['Start', 'End', 'Input', 'Agent', 'Code', 'LoopController', 'Router'] as const
).map(nodePlugin);

function harnessScreen(harnessClass: string): HarnessScreenPlugin {
  return {
    harnessClass,
    load: () => Promise.resolve({ Screen: () => null, commandDisplays: {} }),
  };
}

function sessionView(id: SessionViewId): SessionViewPlugin {
  return {
    id,
    label: id,
    isAvailable: () => true,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

function outputRenderer(kind: OutputRendererPlugin['kind']): OutputRendererPlugin {
  return {
    kind,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

function settingsSection(id: string, order: number): SettingsSectionPlugin {
  return {
    id,
    label: id,
    order,
    loadComponent: () => Promise.resolve({ default: () => null }),
  };
}

describe('contracts helpers', () => {
  it('validates port data type compatibility matching SPEC-001', () => {
    expect(isPortCompatible('Text', 'Text')).toBe(true);
    expect(isPortCompatible('Text', 'Any')).toBe(true);
    expect(isPortCompatible('Workspace', 'Any')).toBe(true);
    expect(isPortCompatible('Text', 'Workspace')).toBe(false);
    expect(isPortCompatible('Any', 'Workspace')).toBe(false);
  });

  it('extracts node kind tags and default ports', () => {
    const inputKind = { Input: { value: { Text: 'hello' } } };
    expect(getNodeKindTag(inputKind)).toBe('Input');
    expect(getFlowValueDataType({ Text: 'hello' })).toBe('Text');
    expect(getFlowValueDataType('Skip')).toBeNull();
    expect(createDefaultPortsForKind(inputKind).outputs[0]?.data_type).toBe(
      'Text',
    );
    const codeKind = {
      Code: {
        language: 'Python' as const,
        script: 'print("{}")',
        output_kind: 'Data' as const,
      },
    };
    expect(getNodeKindTag(codeKind)).toBe('Code');
    expect(createDefaultPortsForKind(codeKind).outputs.length).toBe(4);
  });

  it('gives a flow step the canonical ports and the agent plugin until it has its own', () => {
    const subKind = { SubFlow: { flow_id: 'flw_art', output_kind: 'Text' as const } };
    expect(getNodeKindTag(subKind)).toBe('SubFlow');
    const agentKind = { Agent: { output_globs: [] } };
    expect(createDefaultPortsForKind(subKind)).toEqual(createDefaultPortsForKind(agentKind));
    const fallback = createPluginRegistry(NODE_PLUGINS, []);
    expect(fallback.getNodePlugin(subKind).kind).toBe('Agent');
    const own = createPluginRegistry([...NODE_PLUGINS, nodePlugin('SubFlow')], []);
    expect(own.getNodePlugin(subKind).kind).toBe('SubFlow');
  });
});

describe('plugin registry extension points', () => {
  it('falls back to the default harness screen and output renderer', () => {
    const own = harnessScreen('OwnHarness');
    const fallbackScreen = harnessScreen('*');
    const verdict = outputRenderer('Verdict');
    const fallbackRenderer = outputRenderer('Any');
    const registry = createPluginRegistry(NODE_PLUGINS, [], {
      harnessScreens: [own],
      defaultHarnessScreen: fallbackScreen,
      outputRenderers: [verdict],
      defaultOutputRenderer: fallbackRenderer,
    });

    expect(registry.getHarnessScreen('OwnHarness')).toBe(own);
    expect(registry.getHarnessScreen('OtherHarness')).toBe(fallbackScreen);
    expect(registry.getOutputRenderer('Verdict')).toBe(verdict);
    expect(registry.getOutputRenderer('Code')).toBe(fallbackRenderer);
  });

  it('lists session views in the fixed order whatever order they register in', () => {
    const registry = createPluginRegistry(NODE_PLUGINS, [], {
      sessionViews: [sessionView('replay'), sessionView('board'), sessionView('summary')],
    });

    expect(registry.listSessionViews().map((view) => view.id)).toEqual([
      'summary',
      'board',
      'replay',
    ]);
  });

  it('refuses two plugins for the same session view', () => {
    expect(() =>
      createPluginRegistry(NODE_PLUGINS, [], {
        sessionViews: [sessionView('board'), sessionView('board')],
      }),
    ).toThrow('board');
  });

  it('lists settings sections by order, then by id', () => {
    const registry = createPluginRegistry(NODE_PLUGINS, [], {
      settingsSections: [
        settingsSection('about', 90),
        settingsSection('plugins', 65),
        settingsSection('defaults', 20),
        settingsSection('appearance', 20),
        settingsSection('personal', 10),
      ],
    });

    expect(registry.listSettingsSections().map((section) => section.id)).toEqual([
      'personal',
      'appearance',
      'defaults',
      'plugins',
      'about',
    ]);
  });

  it('refuses two settings sections with the same id', () => {
    expect(() =>
      createPluginRegistry(NODE_PLUGINS, [], {
        settingsSections: [settingsSection('personal', 10), settingsSection('personal', 30)],
      }),
    ).toThrow('personal');
  });

  it('has no extension plugins when none are registered', () => {
    const registry = createPluginRegistry(NODE_PLUGINS, []);

    expect(registry.getHarnessScreen('AnyHarness')).toBeUndefined();
    expect(registry.listSessionViews()).toEqual([]);
    expect(registry.listSettingsSections()).toEqual([]);
    expect(registry.getOutputRenderer('Text')).toBeUndefined();
  });

  it('returns defensive array copies from read accessors and isolates internal lists from caller mutations', () => {
    const stubInspector = {
      id: 'insp_1',
      label: 'Inspector 1',
      supports: () => true,
      loadComponent: () => Promise.resolve({ default: () => null }),
    };
    const inputInspectors = [stubInspector];
    const inputScreens = [harnessScreen('AlphaHarness')];
    const inputRenderers = [outputRenderer('Text')];
    const inputViews = [sessionView('summary')];
    const inputSections = [settingsSection('personal', 10)];

    const registry = createPluginRegistry(NODE_PLUGINS, inputInspectors, {
      harnessScreens: inputScreens,
      outputRenderers: inputRenderers,
      sessionViews: inputViews,
      settingsSections: inputSections,
    });

    // Mutating caller input arrays after registry creation does not alter the registry.
    inputInspectors.length = 0;
    inputScreens.length = 0;
    inputRenderers.length = 0;
    inputViews.length = 0;
    inputSections.length = 0;

    expect(registry.inspectors).toEqual([stubInspector]);
    expect(registry.getHarnessScreen('AlphaHarness')).toBeDefined();
    expect(registry.getOutputRenderer('Text')).toBeDefined();
    expect(registry.listSessionViews().map((v) => v.id)).toEqual(['summary']);
    expect(registry.listSettingsSections().map((s) => s.id)).toEqual(['personal']);

    // Returned arrays are fresh copies each call, so mutating a returned copy cannot corrupt registry internals.
    const viewsCopy = [...registry.listSessionViews()];
    expect(registry.listSessionViews()).not.toBe(registry.listSessionViews());
    expect(registry.listSettingsSections()).not.toBe(registry.listSettingsSections());
    expect(registry.inspectors).not.toBe(registry.inspectors);
    expect(viewsCopy.map((v) => v.id)).toEqual(['summary']);
    expect(Object.isFrozen(registry.nodes)).toBe(true);
  });
});
