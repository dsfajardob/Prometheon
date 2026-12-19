import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type {
  PluginListEntry, PluginScopeEntry, PluginSurfaceScope, PluginTraceList, PrometheonPluginManifest, Project, ProjectId, SessionId,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginsApiClient, usePluginsStore, useProjectStore, useRunTelemetryStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { AppSidebar } from '../AppSidebar';
import { ProjectPluginsBlock } from '../workspace/ProjectSettingsTab';
import { PluginInspectorExtras } from '../LazyInspectorHost';
import { AgentPluginsSection, ScopedPluginSlot, choiceUpdate, decidingLayerWord, settingsUpdate, usePluginScopes } from './AgentPluginsSection';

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

  it('reads the trace from the project the run worked in, shows it as plain text under its label, and nothing without one', async () => {
    usePluginsStore.setState({ installed: [entry({ inspector_trace: { label: 'Knowledge path', relative_glob: 'paths/*.json' } })] });
    useProjectStore.setState({ projects: [project, { ...project, id: 'b', root_path: '/b' }], activeProjectId: PID });
    useRunTelemetryStore.setState({ activeRunId: 'r1' });
    const list: PluginTraceList = { traces: [{ path: 'paths/r1.json', content: { steps: [{ label: '<b>read</b>', path: 'n.md' }] } }], truncated: false };
    const traces = vi.fn(() => Promise.resolve(list));
    const c = client([scopeEntry()], { traces });
    const { container } = render(<PluginInspectorExtras nodeId="n1" runWorkspace="/b/" client={c} />);
    expect(await screen.findByText('Knowledge path')).toBeTruthy();
    expect(container.textContent).toContain('<b>read</b>');
    expect(container.querySelector('b')).toBeNull();
    expect(c.scopes).toHaveBeenCalledWith('b', undefined);
    expect(traces).toHaveBeenCalledWith('p', { project_id: 'b', run_id: 'r1', node_id: 'n1' });
    cleanup();
    const cases: readonly [string, PluginTraceList][] = [['/b', { traces: [], truncated: false }], ['/elsewhere', list]];
    for (const [where, l] of cases) {
      const quiet = client([scopeEntry()], { traces: vi.fn(() => Promise.resolve(l)) });
      const r = render(<PluginInspectorExtras nodeId="n1" runWorkspace={where} client={quiet} />);
      await waitFor(() => { expect(quiet.scopes).toHaveBeenCalledTimes(where === '/b' ? 1 : 0); });
      expect(r.container.innerHTML).toBe('');
      r.unmount();
    }
  });

  it('reads the traces again when the node it shows finishes, so a trace written later appears', async () => {
    usePluginsStore.setState({ installed: [entry({ inspector_trace: { label: 'Knowledge path', relative_glob: 'paths/*.json' } })] });
    useProjectStore.setState({ projects: [project], activeProjectId: PID });
    const running = { nodeId: 'n1', status: 'Running' as const, iteration: 1, tokenUsage: { input_tokens: 0, output_tokens: 0 }, quotaStatus: 'Healthy' as const, breakReason: null, outputs: {}, logAsset: null, error: null };
    useRunTelemetryStore.setState({ activeRunId: 'r1', nodesById: { n1: running } });
    const list: PluginTraceList = { traces: [{ path: 'paths/r1.json', content: { steps: [{ label: 'later', path: 'n.md' }] } }], truncated: false };
    const traces = vi.fn().mockResolvedValueOnce({ traces: [], truncated: false }).mockResolvedValue(list);
    render(<PluginInspectorExtras nodeId="n1" runWorkspace="/w" client={client([scopeEntry()], { traces })} />);
    await waitFor(() => { expect(traces).toHaveBeenCalledTimes(1); });
    expect(screen.queryByText('Knowledge path')).toBeNull();
    useRunTelemetryStore.setState({ nodesById: { n1: { ...running, status: 'Succeeded' } } });
    expect(await screen.findByText('Knowledge path')).toBeTruthy();
    expect(traces).toHaveBeenCalledTimes(2);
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
    expect(c.setAgentPlugin).toHaveBeenCalledWith(PID, 'writer', 'p', expect.any(Function));
  });

  it('says a change made elsewhere meanwhile in words and reads the latest, without retrying', async () => {
    usePluginsStore.setState({ installed: [entry()] });
    const setAgentPlugin = vi.fn(() => Promise.reject(new PluginsApiError(409, 'Override revision conflict for writer', [], null)));
    const c = client([scopeEntry()], { setAgentPlugin });
    render(<AgentPluginsSection projectId={PID} agentId="writer" client={c} />);
    fireEvent.change(await screen.findByTestId('agent-plugin-p-choice'), { target: { value: 'off' } });
    expect(await screen.findByText('This agent was changed elsewhere; the latest is shown, choose again.')).toBeTruthy();
    await waitFor(() => { expect(c.scopes).toHaveBeenCalledTimes(2); });
    expect(setAgentPlugin).toHaveBeenCalledTimes(1);
  });

  it('changes the fresh raw entry of this plugin only, keeping keys it does not know and the rest of the row', async () => {
    const row = { agent_id: 'writer', revision: 3, override_patch: { model: 'm', fallbacks: { k: 1 }, plugins: { p: { enabled: false, later: 1, settings: { a: 1 } }, x: { enabled: true } } } };
    const fetchMock = vi.fn((_url: string, init?: RequestInit) => Promise.resolve(new Response(init?.method === 'PUT' ? '{}' : JSON.stringify({ agent_overrides: [row] }))));
    vi.stubGlobal('fetch', fetchMock);
    const api = createPluginsApiClient('http://daemon.test');
    const sentP = (call: number): unknown => {
      const sent = fetchMock.mock.calls[call]?.[1]?.body;
      const body: unknown = JSON.parse(typeof sent === 'string' ? sent : '');
      expect(body).toMatchObject({ updates: [{ agent_id: 'writer', expected_revision: 3, replace: true, override_patch: { model: 'm', fallbacks: { k: 1 }, plugins: { x: { enabled: true } } } }] });
      return body;
    };
    await api.setAgentPlugin(PID, 'writer', 'p', choiceUpdate('pinned', ['ctx']));
    expect(sentP(1)).toMatchObject({ updates: [{ override_patch: { plugins: { p: { enabled: true, context_providers: ['ctx'], later: 1, settings: { a: 1 } } } } }] });
    await api.setAgentPlugin(PID, 'writer', 'p', settingsUpdate({ b: 2 }));
    expect(sentP(3)).toMatchObject({ updates: [{ override_patch: { plugins: { p: { enabled: false, later: 1, settings: { a: 1, b: 2 } } } } }] });
    expect(choiceUpdate('inherit', [])({ enabled: true, context_providers: [] })).toEqual({});
  });

  it('keeps every v2 manifest field from the daemon, so its page, project section and context choice appear', async () => {
    // Raw daemon JSON, as `GET /api/plugins` serializes it (empty lists and missing options left out).
    const manifest = {
      schema_version: 2, plugin_id: 'p', name: 'Notes', version: '1.0.0', description: 'd', capabilities: ['mcp_tools'], env_names: [], settings_schema: [],
      mcp_server: { command: 'node', args: ['server.mjs'], transport: 'stdio' }, host_api: { min: 1, max: 1 },
      permissions: { runs: ['node'], spends_quota: true },
      contributes: {
        surfaces: [
          { id: 'page', title: 'Notes page', slot: 'app_page', view: 'text', data_file: 'page.json' },
          { id: 'proj', title: 'Notes here', slot: 'project_section', view: 'text', data_file: 'proj.json', actions: ['go'] },
        ],
        actions: [{ id: 'go', label: 'Go', tool: 'run', timeout_seconds: 30, arguments: [{ key: 'q', label: 'Q', field_type: 'string', default_value: 'x' }] }],
        context_providers: [{ id: 'ctx', label: 'Notes context', tool: 'ctx', max_tokens: 500 }],
        data_globs: ['*.json'],
      },
    };
    const review = { runs: ['node server.mjs'], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: true, script_files: [] };
    const raw = { manifest, state: 'on', compatibility: { status: 'compatible' }, trust_review: review, review_hash: 'h', env: [] };
    const scopes = { project_id: PID, plugins: [{ plugin_id: 'p', app: { enabled: true }, effective: { plugin_id: 'p', enabled: true, deciding_layer: 'app', settings: {}, defaulted_keys: [], forced_safe_keys: [] } }] };
    vi.stubGlobal('fetch', vi.fn((url: string) => Promise.resolve(new Response(JSON.stringify(
      url.endsWith('/api/plugins') ? { installed: [raw], available: [] } : url.includes('/api/plugins/scopes') ? scopes : { kind: 'text', text: 'from plugin' },
    )))));
    const api = createPluginsApiClient('http://daemon.test');
    await usePluginsStore.getState().refresh(api);
    expect(usePluginsStore.getState().error).toBeNull();
    expect(usePluginsStore.getState().installed[0]?.manifest).toEqual(manifest);

    useProjectStore.setState({ projects: [project], activeProjectId: null });
    render(<AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onCreateNewFlowForProject={vi.fn()} onApplyProjectRepo={vi.fn()} />);
    expect(screen.getByTestId('nav-item-plugin-p-page')).toBeTruthy();
    cleanup();
    render(<ProjectPluginsBlock project={project} client={api} />);
    expect(await screen.findByText('from plugin')).toBeTruthy();
    expect(screen.getByText('Notes here')).toBeTruthy();
    cleanup();
    render(<AgentPluginsSection projectId={PID} agentId="writer" client={api} />);
    const select = await screen.findByTestId<HTMLSelectElement>('agent-plugin-p-choice');
    expect([...select.options].map((o) => o.textContent)).toEqual(['As the project says', 'Off', 'Tools', 'Pinned context']);
  });

  it('refuses a manifest with a surface slot it does not know', async () => {
    const bad = { schema_version: 2, plugin_id: 'p', name: 'N', version: '1', description: '', capabilities: [], env_names: [], settings_schema: [], contributes: { surfaces: [{ id: 's', title: 'S', slot: 'sidebar', view: 'text', data_file: 's.json' }] } };
    const raw = { manifest: bad, state: 'on', compatibility: { status: 'compatible' }, trust_review: REVIEW, review_hash: 'h', env: [] };
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify({ installed: [raw], available: [] })))));
    await expect(createPluginsApiClient('http://daemon.test').list()).rejects.toThrow('Invalid enum value for installed[0].manifest.contributes.surfaces[0].slot');
  });

  it('keeps only the latest answer when two reads of the layers come back out of order', async () => {
    usePluginsStore.setState({ installed: [entry()] });
    const answers: ((plugins: PluginScopeEntry[]) => void)[] = [];
    const scopes = vi.fn(() => new Promise<{ project_id: string; plugins: PluginScopeEntry[] }>((res) => { answers.push((plugins) => { res({ project_id: PID, plugins }); }); }));
    const c = client([], { scopes });
    const { result } = renderHook(() => usePluginScopes(c, PID));
    act(() => { answers[0]?.([]); });
    await waitFor(() => { expect(result.current.entries).toEqual([]); });
    act(() => { result.current.reload(); result.current.reload(); });
    expect(scopes).toHaveBeenCalledTimes(3);
    const older = [scopeEntry({ app: { enabled: false } })], newer = [scopeEntry({ app: { enabled: true } })];
    await act(async () => { answers[2]?.(newer); await Promise.resolve(); });
    await act(async () => { answers[1]?.(older); await Promise.resolve(); });
    expect(result.current.entries).toEqual(newer);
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
