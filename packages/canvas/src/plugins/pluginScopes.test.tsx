import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type {
  PluginListEntry, PluginScopeEntry, PluginSurfaceScope, PluginTraceList, PrometheonPluginManifest, Project, ProjectId, SessionId,
} from '@prometheon/contracts';
import { createPluginsApiClient, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { loadPluginTracePanel } from '@prometheon/inspectors';
import { ProjectPluginsBlock } from '../workspace/ProjectSettingsTab';
import { AgentPluginsSection, ScopedPluginSlot, decidingLayerWord } from './AgentPluginsSection';

const REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
const PID: ProjectId = 'proj';
function entry(extra: Partial<PrometheonPluginManifest> = {}): PluginListEntry {
  const manifest: PrometheonPluginManifest = { schema_version: 2, plugin_id: 'p', name: 'Notes', version: '1.0.0', description: '', capabilities: [], env_names: [], settings_schema: [], ...extra };
  return { manifest, state: 'on', compatibility: { status: 'compatible' }, trust_review: REVIEW, review_hash: 'h', env: [] };
}
const scopeEntry = (extra: Partial<PluginScopeEntry> = {}): PluginScopeEntry => ({
  plugin_id: 'p', effective: { plugin_id: 'p', enabled: true, deciding_layer: 'app', settings: {}, defaulted_keys: [], forced_safe_keys: [] }, ...extra,
});
function client(scopes: PluginScopeEntry[], over: Partial<PluginsApiClient> = {}): PluginsApiClient {
  return {
    ...createPluginsApiClient('http://daemon.test'),
    scopes: vi.fn(() => Promise.resolve({ project_id: PID, plugins: scopes })), setEnablement: vi.fn(() => Promise.resolve({})),
    setSettings: vi.fn(() => Promise.resolve()), setAgentPlugin: vi.fn(() => Promise.resolve()), ...over,
  };
}
const project = { id: PID, name: 'P', description: '', root_path: '/w', asset_output_subdir: 'a', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 } satisfies Project;

describe('plugin scopes (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [] });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('shows each plugin trace of the run under its label, as plain text, and nothing when no plugin has one', async () => {
    const lists: Record<string, PluginTraceList> = {
      a: { traces: [{ path: 'paths/r.json', content: { steps: [{ label: '<b>read</b>', path: 'n.md' }] } }], truncated: false },
      b: { traces: [], truncated: false },
    };
    const { default: PluginTracePanel } = await loadPluginTracePanel();
    const load = vi.fn((id: string) => { const l = lists[id]; return l !== undefined ? Promise.resolve(l) : Promise.reject(new Error('off')); });
    const { container } = render(<PluginTracePanel sources={[{ pluginId: 'a', label: 'Knowledge path' }, { pluginId: 'b', label: 'B' }, { pluginId: 'c', label: 'C' }]} loadTraces={load} />);
    expect(await screen.findByText('Knowledge path')).toBeTruthy();
    expect(container.textContent).toContain('<b>read</b>');
    expect(container.querySelector('b')).toBeNull();
    expect(screen.queryByText('B')).toBeNull();
    cleanup();
    const empty = render(<PluginTracePanel sources={[{ pluginId: 'b', label: 'B' }]} loadTraces={load} />);
    await waitFor(() => { expect(load).toHaveBeenCalledTimes(4); });
    expect(empty.container.innerHTML).toBe('');
  });

  it('shows the project block only with a plugin installed; the choice and settings name their layer, writes once while pending and shows the refusal', async () => {
    const none = client([scopeEntry()]);
    const { container } = render(<ProjectPluginsBlock project={project} client={none} />);
    expect(container.innerHTML).toBe('');
    expect(none.scopes).not.toHaveBeenCalled();
    cleanup();
    usePluginsStore.setState({ installed: [entry({ settings_schema: [{ key: 'dir', label: 'Folder', field_type: 'string', scopes: ['project'] }] })] });
    let fail: (e: Error) => void = () => undefined;
    const setEnablement = vi.fn(() => new Promise<never>((_, rej) => { fail = rej; }));
    const c = client([scopeEntry({ app: { enabled: true, settings: { dir: 'n' } } })], { setEnablement });
    render(<ProjectPluginsBlock project={project} client={c} />);
    expect((await screen.findByText('On here, from App.')).textContent).toBeTruthy();
    expect(screen.getByTestId('project-plugin-p-from-dir').textContent).toBe('From App.');
    const select = screen.getByTestId<HTMLSelectElement>('project-plugin-p-choice');
    expect(select.value).toBe('inherit');
    fireEvent.change(select, { target: { value: 'off' } });
    fireEvent.change(select, { target: { value: 'on' } });
    expect(setEnablement).toHaveBeenCalledTimes(1);
    expect(setEnablement).toHaveBeenCalledWith('p', { scope: { kind: 'project', workspace: '/w' }, enabled: false });
    fail(new Error('The project cannot be opened.'));
    expect(await screen.findByText('The project cannot be opened.')).toBeTruthy();
  });

  it.each<[Partial<PluginScopeEntry>, string | null]>([
    [{ agent: { enabled: false }, project_all_agents: { enabled: true } }, 'This agent'],
    [{ project_all_agents: { enabled: true } }, 'Every agent'],
    [{ agent_file: { enabled: false } }, 'Agent file'],
  ])('words the agent layer that decided (%j)', (layers, word) => {
    const base = scopeEntry();
    expect(decidingLayerWord({ ...base, ...layers, effective: { ...base.effective, deciding_layer: 'agent' } })).toBe(word);
  });

  it('offers Off, Tools or Pinned context with the budget for a context provider, writing the project change for this agent', async () => {
    usePluginsStore.setState({ installed: [entry({ contributes: { context_providers: [{ id: 'ctx', label: 'Notes context', tool: 't', max_tokens: 500 }] } })] });
    const c = client([scopeEntry({ agent: { enabled: true, context_providers: ['ctx'] }, effective: { ...scopeEntry().effective, deciding_layer: 'agent' } })]);
    render(<AgentPluginsSection projectId={PID} agentId="writer" client={c} />);
    const select = await screen.findByTestId<HTMLSelectElement>('agent-plugin-p-choice');
    expect(select.value).toBe('pinned');
    expect([...select.options].map((o) => o.textContent)).toEqual(['As the project says', 'Off', 'Tools', 'Pinned context']);
    expect(screen.getByText('On here, from This agent.')).toBeTruthy();
    expect(screen.getByTestId('agent-plugin-p-budget').textContent).toBe('Notes context: up to 500 tokens');
    fireEvent.change(select, { target: { value: 'tools' } });
    expect(c.scopes).toHaveBeenCalledWith(PID, 'writer');
    expect(c.setAgentPlugin).toHaveBeenCalledWith(PID, 'writer', 'p', { enabled: true, context_providers: [] });
  });

  it('replaces only this plugin in the project change for one agent, keeping the rest as read', async () => {
    const row = { agent_id: 'writer', revision: 3, override_patch: { model: 'm', fallbacks: { k: 1 }, plugins: { p: { enabled: false }, x: { enabled: true } } } };
    const fetchMock = vi.fn((_url: string, init?: RequestInit) => Promise.resolve(new Response(init?.method === 'PUT' ? '{}' : JSON.stringify({ agent_overrides: [row] }))));
    vi.stubGlobal('fetch', fetchMock);
    await createPluginsApiClient('http://daemon.test').setAgentPlugin(PID, 'writer', 'p', null);
    const sent = fetchMock.mock.calls[1]?.[1]?.body;
    const body: unknown = JSON.parse(typeof sent === 'string' ? sent : '');
    expect(body).toEqual({ updates: [{ agent_id: 'writer', override_patch: { model: 'm', fallbacks: { k: 1 }, plugins: { x: { enabled: true } } }, expected_revision: 3, replace: true }] });
  });

  it('hosts a session section only inside the view its surface names, while the views stay nine', async () => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response('{"kind":"text","text":"from plugin"}'))));
    usePluginsStore.setState({ installed: [entry({ contributes: { surfaces: [{ id: 's', title: 'Notes', slot: 'session_view_section', session_view: 'board', view: 'text', data_file: 's.json' }] } })] });
    const at = (view: 'board' | 'summary'): PluginSurfaceScope => ({ kind: 'session', workspace: '/w', sessionId: 'sess' satisfies SessionId, view });
    for (const [view, on, shown] of [['summary', true, false], ['board', false, false], ['board', true, true]] as const) {
      const entries = [scopeEntry({ effective: { ...scopeEntry().effective, enabled: on } })];
      const { container, unmount } = render(<ScopedPluginSlot slot="session_view_section" scope={at(view)} projectId={PID} entries={entries} />);
      if (shown) expect(await screen.findByText('from plugin')).toBeTruthy();
      else expect(container.innerHTML).toBe('');
      unmount();
    }
    expect(SESSION_VIEW_TABS).toHaveLength(9);
  });
});
