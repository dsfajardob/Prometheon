import { describe, expect, it } from 'vitest';
import type { PluginListEntry, PluginState, PluginSurfaceDef } from './bindings';
import { createPluginRegistry } from './plugins';
import type { NodeKindTag, NodePlugin } from './plugins';
import { selectPluginSurfaces } from './pluginSurfaces';
import type { PluginSurfaceScope, PluginSurfaceSource, PluginUiPlugin } from './pluginSurfaces';

function surface(id: string, slot: PluginSurfaceDef['slot'], sessionView?: 'board' | 'plan'): PluginSurfaceDef {
  return { id, title: id, slot, view: 'text', data_file: `${id}.json`, session_view: sessionView ?? null };
}

function entry(pluginId: string, state: PluginState, surfaces: PluginSurfaceDef[]): PluginListEntry {
  const review = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
  return {
    manifest: {
      schema_version: 2, plugin_id: pluginId, name: pluginId, version: '1.0.0', description: '',
      capabilities: [], env_names: [], settings_schema: [], contributes: { surfaces },
    },
    state,
    compatibility: { status: 'compatible' },
    trust_review: review,
    review_hash: 'hash',
    env: [],
  };
}

function source(pluginId: string, state: PluginState, surfaces: PluginSurfaceDef[], enabled?: boolean): PluginSurfaceSource {
  const base = { entry: entry(pluginId, state, surfaces) };
  return enabled === undefined
    ? base
    : { ...base, effective: { plugin_id: pluginId, enabled, settings: {}, defaulted_keys: [], forced_safe_keys: [] } };
}

const APP: PluginSurfaceScope = { kind: 'app' };
const PROJECT: PluginSurfaceScope = { kind: 'project', workspace: '/w' };
const BOARD: PluginSurfaceScope = { kind: 'session', workspace: '/w', sessionId: 's1', view: 'board' };

const PLUGINS: readonly PluginSurfaceSource[] = [
  source('zeta', 'on', [surface('z-page', 'app_page'), surface('z-board', 'session_view_section', 'board')], true),
  // On app-wide but not resolved for any project: never drawn in a narrower scope.
  source('wide', 'on', [surface('w-project', 'project_section')]),
  source('alpha', 'on', [surface('a-page', 'app_page'), surface('a-plan', 'session_view_section', 'plan'), surface('a-page2', 'app_page')]),
  source('off', 'off', [surface('o-page', 'app_page'), surface('o-project', 'project_section')]),
  source('pending', 'needs_approval', [surface('p-project', 'project_section')], true),
  source('broken', 'incompatible', [surface('b-page', 'app_page')]),
  source('local', 'off', [surface('l-project', 'project_section')], true),
  source('muted', 'on', [surface('m-project', 'project_section')], false),
];

describe('selectPluginSurfaces', () => {
  it.each([
    ['app pages of plugins on, by plugin id then manifest order', 'app_page', APP, ['a-page', 'a-page2', 'z-page']],
    ['project sections turned on or off by the project layer', 'project_section', PROJECT, ['l-project']],
    ['only the session view the scope shows', 'session_view_section', BOARD, ['z-board']],
    ['nothing for a slot that does not belong to the scope', 'project_section', APP, []],
    ['nothing when no plugin has that slot', 'agent_section', { kind: 'agent', workspace: null, agentId: 'a' }, []],
  ] as const)('%s', (_name, slot, scope, ids) => {
    expect(selectPluginSurfaces(PLUGINS, slot, scope).map((s) => s.surface.id)).toEqual(ids);
    expect(selectPluginSurfaces([...PLUGINS].reverse(), slot, scope).map((s) => s.surface.id)).toEqual(ids);
  });

  it('returns an empty list when there are no plugins', () => {
    expect(selectPluginSurfaces([], 'app_page', APP)).toEqual([]);
  });
});

function nodePlugin(kind: NodeKindTag): NodePlugin {
  return {
    kind, displayName: kind, description: '', accentClass: '',
    createDefaultNode: (id, position) => ({ id, label: kind, position, kind: { Start: {} }, inputs: [], outputs: [] }),
    getPorts: () => ({ inputs: [], outputs: [] }),
    CardComponent: () => null,
  };
}
const NODES = (['Start', 'End', 'Input', 'Agent', 'LoopController', 'Router'] as const).map(nodePlugin);

function pluginUi(uiModule: string): PluginUiPlugin {
  return { uiModule, load: () => Promise.resolve({ components: {} }) };
}

describe('registry plugin UI modules', () => {
  it('returns the module of a ui_module, else the default', () => {
    const own = pluginUi('knowledge');
    const fallback = pluginUi('*');
    const registry = createPluginRegistry(NODES, [], { pluginUis: [own], defaultPluginUi: fallback });
    expect(registry.getPluginUi('knowledge')).toBe(own);
    expect(registry.getPluginUi('other')).toBe(fallback);
    expect(createPluginRegistry(NODES, []).getPluginUi('knowledge')).toBeUndefined();
  });

  it('refuses two modules for the same ui_module', () => {
    expect(() => createPluginRegistry(NODES, [], { pluginUis: [pluginUi('k'), pluginUi('k')] })).toThrow('"k"');
  });
});
