import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { PluginViewUnreadable } from '@prometheon/contracts';
import type {
  PluginHostApi, PluginListEntry, PluginScopeEntry, PluginState, PluginSurfaceDef, PluginToolResult, PluginViewData, PrometheonPluginManifest,
} from '@prometheon/contracts';
import { createPluginsApiClient, usePluginsStore, useProjectStore } from '@prometheon/domain';
import { PluginViewBody, PluginViewRenderer } from '@prometheon/inspectors';
import { AppSidebar } from '../AppSidebar';
import { PluginSlotHost, createPluginHostApi } from './PluginSlotHost';

const REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
const surface = (id: string, extra: Partial<PluginSurfaceDef> = {}): PluginSurfaceDef => ({ id, title: `Surface ${id}`, slot: 'app_page', view: 'text', data_file: `${id}.json`, ...extra });
function entry(id: string, state: PluginState, extra: Partial<PrometheonPluginManifest> = {}): PluginListEntry {
  const manifest: PrometheonPluginManifest = { schema_version: 2, plugin_id: id, name: id, version: '1.0.0', description: '', capabilities: [], env_names: [], settings_schema: [], contributes: { surfaces: [surface('page')] }, ...extra };
  return { manifest, state, compatibility: { status: 'compatible' }, trust_review: REVIEW, review_hash: 'h', env: [] };
}
const host = (over: Partial<PluginHostApi> = {}): PluginHostApi => ({
  loadData: vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'text', text: 'from data' })), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn(), ...over,
});
const ok: PluginToolResult = { plugin_id: 'p', tool: 't', reason: 'action', duration_ms: 3, outcome: 'ok', content: null, is_error: false };

describe('plugin slots (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [] });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('renders nothing at all without an active surface, and calls loadData only while its plugin is on', async () => {
    const loadData = vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'text', text: 'from data' }));
    for (const plugins of [[], [entry('p', 'off')], [entry('p', 'needs_approval')]]) {
      const { container, unmount } = render(<PluginSlotHost slot="app_page" scope={{ kind: 'app' }} plugins={plugins.map((e) => ({ entry: e }))} createHost={(): PluginHostApi => host({ loadData })} />);
      expect(container.innerHTML).toBe('');
      unmount();
    }
    expect(loadData).not.toHaveBeenCalled();

    const plugin = entry('p', 'on', { contributes: { surfaces: [surface('page'), surface('other')] } });
    const stable = host({ loadData });
    render(<PluginSlotHost slot="app_page" scope={{ kind: 'app' }} plugins={[{ entry: plugin }]} createHost={(): PluginHostApi => stable} />);
    expect((await screen.findAllByText('from data'))).toHaveLength(2);
    expect(loadData).toHaveBeenCalledTimes(2);
  });

  it.each<[PluginViewData, string]>([
    [{ kind: 'table', columns: ['Name', 'Score'], rows: [['<b>a</b>', 3], [{ x: 1 }, null]] }, 'NameScore<b>a</b>3{"x":1}'],
    [{ kind: 'key_value', entries: [{ label: 'Model', value: 'm-1' }] }, 'Modelm-1'],
    [{ kind: 'cards', cards: [{ title: 'Card', body: 'Body', badges: ['new'] }] }, 'CardBodynew'],
    [{ kind: 'text', text: '**not markdown**' }, '**not markdown**'],
    [{ kind: 'diff', before: 'old', after: 'new', path: 'a.txt' }, 'a.txtBeforeoldAfternew'],
    [{ kind: 'trace', steps: [{ label: 'read', detail: 'file' }] }, '1readfile'],
  ])('draws the %s view as plain text', (data, text) => {
    const { container } = render(<PluginViewBody data={data} />);
    expect(container.textContent).toBe(text);
    expect(container.querySelector('b')).toBeNull();
  });

  it('draws graph and chart views as plain SVG/text without turning labels into HTML', () => {
    const graphRender = render(
      <PluginViewBody data={{ kind: 'graph', nodes: [{ id: 'a', label: '<b>A</b>' }, { id: 'b', label: 'B' }], edges: [{ from: 'a', to: 'b', label: 'then' }] }} />,
    );
    expect(graphRender.container.querySelector('b')).toBeNull();
    expect(graphRender.container.textContent).toContain('<b>A</b>');
    expect(graphRender.container.textContent).toContain('then');
    graphRender.unmount();

    const chartRender = render(
      <PluginViewBody data={{ kind: 'chart', chart_type: 'scatter', title: '<b>Chart</b>', series: [{ id: 's', label: 'S', points: [{ label: '<b>P1</b>', x: 1, y: 2 }] }] }} />,
    );
    expect(chartRender.container.querySelector('b')).toBeNull();
    expect(chartRender.container.textContent).toContain('<b>Chart</b>');
    expect(chartRender.container.textContent).toContain('<b>P1</b>');
  });

  it('runs an action after the confirmation the manifest asks for, once while pending, and shows the refusal sentence', async () => {
    let settle: (r: PluginToolResult | Error) => void = () => undefined;
    const runAction = vi.fn(() => new Promise<PluginToolResult>((res, rej) => { settle = (r): void => { if (r instanceof Error) rej(r); else res(r); }; }));
    const actions = [{ id: 'go', label: 'Go', tool: 't' }, { id: 'more', label: 'More', tool: 't' }];
    render(<PluginViewRenderer surface={surface('s')} actions={actions} confirmActions host={host({ runAction })} />);
    expect(screen.getByTestId('plugin-actions-menu-s')).toBeTruthy();
    fireEvent.click(screen.getByTestId('plugin-action-go'));
    expect(runAction).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('plugin-action-confirm-run'));
    fireEvent.click(screen.getByTestId('plugin-action-go'));
    expect(runAction).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('plugin-action-confirm')).toBeNull();
    settle(new Error('The plugin is being uninstalled.'));
    expect((await screen.findByRole('status')).textContent).toBe('The plugin is being uninstalled.');
    fireEvent.click(screen.getByTestId('plugin-action-go'));
    fireEvent.click(screen.getByTestId('plugin-action-confirm-run'));
    settle(ok);
    await waitFor(() => { expect(screen.getByRole('status').textContent).toBe('Go finished.'); });
  });

  it('opens the form of an action whose arguments have no default, allows optional args, checks typed bounds, and reads data again after an action ran', async () => {
    const field = { key: 'q', label: 'Q', field_type: 'string' } as const;
    const formOnly = { id: 'ask', label: 'Ask', tool: 't', arguments: [field, { key: 'n', label: 'N', field_type: 'integer', min: 1 } as const] };
    const asked = vi.fn(() => Promise.resolve(ok));
    const { unmount } = render(<PluginViewRenderer surface={surface('f')} actions={[formOnly]} confirmActions={false} host={host({ runAction: asked })} />);
    fireEvent.click(screen.getByTestId('plugin-action-ask'));
    expect(screen.getByTestId('plugin-action-form')).toBeTruthy();
    // Optional arguments may be left empty and are omitted from the sent arguments object.
    fireEvent.change(screen.getByTestId('plugin-form-field-n'), { target: { value: '0' } });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    expect((await screen.findByTestId('plugin-form-error-n')).textContent).toBe('At least 1.');
    expect(asked).not.toHaveBeenCalled();
    fireEvent.change(screen.getByTestId('plugin-form-field-n'), { target: { value: '2' } });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(asked).toHaveBeenCalledWith('ask', { n: 2 }); });
    await waitFor(() => { expect(screen.queryByTestId('plugin-action-form')).toBeNull(); });
    unmount();
    let reads = 0;
    const loadData = vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'text', text: `read ${String(++reads)}` }));
    const runAction = vi.fn(() => Promise.resolve(ok));
    render(<PluginViewRenderer surface={surface('r')} actions={[{ id: 'go', label: 'Go', tool: 't', arguments: [{ ...field, default_value: 'x' }] }]} confirmActions={false} host={host({ loadData, runAction })} />);
    expect(await screen.findByText('read 1')).toBeTruthy();
    fireEvent.click(screen.getByTestId('plugin-action-go'));
    expect(await screen.findByText('read 2')).toBeTruthy();
    expect(runAction).toHaveBeenCalledWith('go', {});
  });

  it('fills data_file placeholders, hides or empties missing files, sends scope on actions, and populates invocation and definition_setting pickers', async () => {
    const fetchMock = vi.fn((url: string) => {
      if (url.includes('/data/views/path/run_9.json')) {
        return Promise.resolve(new Response(JSON.stringify({ kind: 'text', text: 'path data' }), { status: 200 }));
      }
      if (url.includes('/data/views/bad.json')) {
        return Promise.resolve(new Response(JSON.stringify({ detail: 'not json', plugin_refusal: { code: 'data_path_refused' } }), { status: 422 }));
      }
      if (url.includes('/data/')) {
        return Promise.resolve(new Response(JSON.stringify({ detail: 'missing' }), { status: 404 }));
      }
      if (url.includes('/actions/go')) {
        return Promise.resolve(new Response(JSON.stringify(ok), { status: 200 }));
      }
      if (url.includes('/api/projects/proj/invocations')) {
        return Promise.resolve(new Response(JSON.stringify([{
          id: 'inv_1', run_id: 'run_9', node_id: 'n_1', agent_id: 'agt_1', iteration: 1, is_demo: false, succeeded: true,
          started_at_utc_ms: 1_700_000_000_000, duration_ms: 500, input_tokens: 10, output_tokens: 20, incomplete_metrics: false,
        }]), { status: 200 }));
      }
      if (url.includes('/api/agents')) {
        return Promise.resolve(new Response(JSON.stringify([{
          id: 'agt_1', name: 'Writer', role: 'Dev',
          runtime: { runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'sonnet', system_prompt: '', main_prompt: '', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
          output_contract: { kind: 'any' }, budgets: { timeout_secs: 60 }, created_at_utc_ms: 1, updated_at_utc_ms: 1,
        }]), { status: 200 }));
      }
      if (url.endsWith('/api/flows')) {
        return Promise.resolve(new Response(JSON.stringify([{ id: 'flw_1', name: 'Main Flow', description: '', node_count: 2, edge_count: 1, updated_at_ms: 1 }]), { status: 200 }));
      }
      if (url.includes('/api/flows/flw_1')) {
        return Promise.resolve(new Response(JSON.stringify({
          id: 'flw_1', name: 'Main Flow', description: '',
          nodes: [
            { id: 'n_1', label: 'Draft', kind: { Agent: { agent_id: 'agt_1' } }, position: { x: 0, y: 0 }, inputs: [], outputs: [] },
            {
              id: 'n_loop', label: 'Review loop',
              kind: { LoopController: { policy: { max_iterations: 3, max_duration_ms: null, max_loop_tokens: null, max_run_tokens: null, break_on_quota_warning: false, until_data: [] } } },
              position: { x: 100, y: 0 }, inputs: [], outputs: [],
            },
          ],
          edges: [],
          ui_meta: { turns: [], is_template: false, talk_lines: [{ id: 'tl_1', from_node: 'n_1', to_node: 'n_1', purpose: 'Critique' }] },
        }), { status: 200 }));
      }
      return Promise.resolve(new Response('null', { status: 404 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    try {
      const inspectorScope = { kind: 'inspector', workspace: '/w', nodeId: 'n_1', runId: 'run_9' } as const;
      const api = createPluginHostApi('http://daemon.test', 'p', 'proj', vi.fn(), undefined, inspectorScope);

      // Placeholder filled from scope.
      expect(await api.loadData(surface('path', { slot: 'inspector_panel', view: 'text', data_file: 'views/path/{run_id}.json' }))).toEqual({ kind: 'text', text: 'path data', title: null, tone: null, mono: null });
      // Missing data file answers null instead of throwing.
      expect(await api.loadData(surface('missing', { slot: 'inspector_panel', view: 'text', data_file: 'views/absent.json' }))).toBeNull();
      // 422 non-JSON answers PluginViewUnreadable.
      await expect(api.loadData(surface('bad', { view: 'text', data_file: 'views/bad.json' }))).rejects.toBeInstanceOf(PluginViewUnreadable);

      // Embedded read-only surface hides when its file does not exist yet.
      const hidden = render(<PluginViewRenderer surface={surface('turn', { slot: 'session_view_section', view: 'text', data_file: 'views/absent.json' })} actions={[]} confirmActions={false} host={api} />);
      await waitFor(() => { expect(hidden.container.innerHTML).toBe(''); });
      hidden.unmount();

      // App page or surface with actions shows quiet empty state when file is missing.
      render(<PluginViewRenderer surface={surface('page', { slot: 'app_page', view: 'text', data_file: 'views/absent.json' })} actions={[]} confirmActions={false} host={api} />);
      expect((await screen.findByTestId('plugin-view-empty')).textContent).toBe('Nothing to show yet.');
      expect(screen.queryByTestId('plugin-view-error')).toBeNull();

      // Action call forwards scope to the daemon.
      await api.runAction('go', { a: 1 });
      expect(fetchMock).toHaveBeenCalledWith(
        'http://daemon.test/api/plugins/p/actions/go',
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ project_id: 'proj', arguments: { a: 1 }, scope: { node_id: 'n_1', run_id: 'run_9' } }),
        }),
      );

      // Invocation picker lists project invocations; definition_setting picker covers agent limits, flow nodes, loops, and talk lines.
      const invChoices = await api.listChoices?.({ kind: 'invocation', agentId: 'agt_1' });
      expect(invChoices).toHaveLength(1);
      expect(invChoices?.[0]?.value).toBe('inv_1');
      expect(invChoices?.[0]?.label).toContain('Writer');

      const allSettings = await api.listChoices?.({ kind: 'definition_setting', promptsOnly: false });
      const kinds = (allSettings ?? []).map((c) => JSON.stringify(c.value));
      expect(kinds).toContain(JSON.stringify({ kind: 'agent_system_prompt', agent_id: 'agt_1' }));
      expect(kinds).toContain(JSON.stringify({ kind: 'limit', limit: { kind: 'agent_max_turns', agent_id: 'agt_1' } }));
      expect(kinds).toContain(JSON.stringify({ kind: 'flow_node_task', flow_id: 'flw_1', node_id: 'n_1' }));
      expect(kinds).toContain(JSON.stringify({ kind: 'limit', limit: { kind: 'loop_max_iterations', flow_id: 'flw_1', node_id: 'n_loop' } }));
      expect(kinds).toContain(JSON.stringify({ kind: 'talk_line', flow_id: 'flw_1', talk_line_id: 'tl_1' }));
      expect(kinds).toContain(JSON.stringify({ kind: 'limit', limit: { kind: 'talk_line_max_messages', flow_id: 'flw_1', talk_line_id: 'tl_1' } }));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('reads views and action results through one parser: every part kept, host_event known, a view over a cap or of another kind not drawn', async () => {
    const view: PluginViewData = {
      kind: 'table', columns: ['A'], rows: [['x']], empty_text: 'none',
      column_formats: [{ format: 'mono', description: 'd', truncate: true, sortable: true }],
      row_extras: [{ tone: 'danger', badges: [{ label: 'b', tone: 'info' }], note: 'n', actions: [{ action: 'go', label: 'Go', arguments: null, confirm: null, tone: null, disabled_reason: null }], open: null }],
      filter: { column: 0, placeholder: 'f', prefix: true },
    };
    const cells = Array.from({ length: 2001 }, (_, i) => ({ row: `r${String(i)}`, column: 'c' }));
    const tooMany = { kind: 'matrix', columns: [{ id: 'c', label: 'C' }], rows: cells.map((c) => ({ id: c.row, label: c.row })), cells };
    const result = { plugin_id: 'p', tool: 't', reason: 'host_event', duration_ms: 1, outcome: 'ok', content: [{ type: 'text', text: '{}' }], is_error: false };
    const bodies = new Map<string, unknown>([['/data/t.json', view], ['/data/m.json', tooMany], ['/actions/go', result]]);
    const fetchMock = vi.fn((url: string) => {
      const hit = [...bodies].find(([k]) => url.includes(k));
      return Promise.resolve(new Response(JSON.stringify(hit?.[1] ?? null), { status: hit === undefined ? 404 : 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    try {
      const api = createPluginHostApi('http://daemon.test', 'p', 'proj', vi.fn());
      expect(await api.loadData(surface('t', { view: 'table', data_file: 't.json' }))).toEqual(view);
      await expect(api.loadData(surface('t', { view: 'text', data_file: 't.json' }))).rejects.toBeInstanceOf(PluginViewUnreadable);
      await expect(api.loadData(surface('m', { view: 'matrix', data_file: 'm.json' }))).rejects.toMatchObject({ problem: 'too_many_cells' });
      expect(await api.loadJson?.('absent.json')).toBeNull();
      const ran = await api.runAction('go', { a: 1 });
      expect(ran.reason).toBe('host_event');
      expect(fetchMock).toHaveBeenLastCalledWith('http://daemon.test/api/plugins/p/actions/go', expect.objectContaining({ method: 'POST', body: JSON.stringify({ project_id: 'proj', arguments: { a: 1 } }) }));
      // What cannot be read draws nothing of it, and says so.
      render(<PluginViewRenderer surface={surface('m', { view: 'matrix', data_file: 'm.json' })} actions={[]} confirmActions={false} host={api} />);
      expect((await screen.findByTestId('plugin-view-error')).textContent).toBe("This plugin's data can't be shown.");
      expect(screen.queryByTestId('plugin-view-matrix')).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('lists a plugin page in the sidebar only while its plugin is on', async () => {
    useProjectStore.setState({ activeProjectId: null });
    const sidebar = (): ReactElement => <AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />;
    const { rerender } = render(sidebar());
    expect(screen.queryAllByTestId(/^nav-item-plugin-/)).toHaveLength(0);
    for (const [state, count] of [['off', 0], ['on', 1]] as const) {
      usePluginsStore.setState({ installed: [entry('p', state)] });
      rerender(sidebar());
      expect(screen.queryAllByTestId(/^nav-item-plugin-/)).toHaveLength(count);
    }
    fireEvent.click(screen.getByTestId('nav-item-plugin-p-page'));
    expect(await screen.findByText('Open a project to see this.')).toBeTruthy();
    for (const state of ['off', 'on'] as const) {
      usePluginsStore.setState({ installed: [entry('p', state)] });
      rerender(sidebar());
    }
    expect(screen.queryByTestId('plugin-page')).toBeNull();
  });

  it('asks before an action when the daemon review says the plugin spends quota, never from the manifest alone', async () => {
    const runAction = vi.fn(() => Promise.resolve(ok));
    const withAction = (spends: boolean, declared: boolean): PluginListEntry => {
      const e = entry('p', 'on', {
        permissions: { spends_quota: declared },
        contributes: { surfaces: [surface('page', { actions: ['go'] })], actions: [{ id: 'go', label: 'Go', tool: 't' }] },
      });
      return { ...e, trust_review: { ...REVIEW, spends_quota: spends } };
    };
    for (const [spends, declared] of [[true, false], [false, true]] as const) {
      const stable = host({ runAction });
      const { unmount } = render(<PluginSlotHost slot="app_page" scope={{ kind: 'app' }} plugins={[{ entry: withAction(spends, declared) }]} createHost={(): PluginHostApi => stable} />);
      fireEvent.click(await screen.findByTestId('plugin-action-go'));
      if (spends) {
        expect(runAction).not.toHaveBeenCalled();
        expect(screen.getByTestId('plugin-action-confirm')).toBeTruthy();
      } else {
        expect(runAction).toHaveBeenCalledTimes(1);
        expect(screen.queryByTestId('plugin-action-confirm')).toBeNull();
      }
      unmount();
    }
  });

  it('lists a plugin page by the open project\'s choice, not the app-wide state', async () => {
    useProjectStore.setState({ activeProjectId: 'proj' });
    const scope = (id: string, enabled: boolean): PluginScopeEntry => ({
      plugin_id: id, effective: { plugin_id: id, enabled, deciding_layer: 'project', settings: {}, defaulted_keys: [], forced_safe_keys: [] },
    });
    const scopes = vi.fn(() => Promise.resolve({ project_id: 'proj', plugins: [scope('a', false), scope('b', true)] }));
    const pluginsClient = { ...createPluginsApiClient('http://daemon.test'), scopes };
    usePluginsStore.setState({ installed: [entry('a', 'on'), entry('b', 'off')] });
    render(<AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} pluginsClient={pluginsClient} />);
    expect(await screen.findByTestId('nav-item-plugin-b-page')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-plugin-a-page')).toBeNull();
    expect(scopes).toHaveBeenCalledWith('proj', undefined);
    // A page open in one project closes on a switch and stays closed once the next one answers.
    fireEvent.click(screen.getByTestId('nav-item-plugin-b-page'));
    const dialog = await screen.findByTestId('plugin-page');
    expect(dialog).toBeTruthy();
    expect(dialog.className).toContain('max-w-6xl');
    act(() => { useProjectStore.setState({ activeProjectId: 'proj2' }); });
    await waitFor(() => { expect(scopes).toHaveBeenCalledWith('proj2', undefined); });
    expect(await screen.findByTestId('nav-item-plugin-b-page')).toBeTruthy();
    expect(screen.queryByTestId('plugin-page')).toBeNull();
  });

  // Files of a compiled module (`./<module>/…`) import only contracts, ui and libraries canvas
  // already has, and nothing of canvas outside their own folder.
  const sources = import.meta.glob<string>(['./*/**/*.{ts,tsx,js,jsx,mjs}', '!./*/**/*.test.{ts,tsx,js,jsx,mjs}'], { query: '?raw', import: 'default', eager: true });
  const pkgRaw = Object.values(import.meta.glob<string>('../../package.json', { query: '?raw', import: 'default', eager: true }))[0] ?? '{}';
  const deps = /"dependencies"\s*:\s*\{([^}]*)\}/.exec(pkgRaw)?.[1] ?? '';
  const thirdParty = [...deps.matchAll(/"([^"]+)"\s*:/g)].map((m) => m[1] ?? '').filter((d) => !d.startsWith('@prometheon/'));
  const allowed = new Set(['@prometheon/contracts', '@prometheon/ui', ...thirdParty]);
  /** `file` is `./<module>/…`; a relative import must stay under `./<module>/`. */
  function violations(file: string, source: string): string[] {
    const [, mod = ''] = file.split('/');
    const specs = [...source.matchAll(/(?:from\s+|import\s*\(\s*|import\s+)['"]([^'"]+)['"]/g)].map((m) => m[1] ?? '');
    return specs.filter((spec) => {
      if (spec.startsWith('.')) {
        const parts = file.split('/').slice(1, -1);
        for (const seg of spec.split('/')) { if (seg === '..') parts.pop(); else if (seg !== '.') parts.push(seg); }
        return parts[0] !== mod || parts.length < 2;
      }
      const pkg = spec.startsWith('@') ? spec.split('/').slice(0, 2).join('/') : (spec.split('/')[0] ?? spec);
      return !allowed.has(pkg) || (spec !== pkg && pkg.startsWith('@prometheon/'));
    });
  }

  it('keeps compiled plugin modules inside their import boundary', () => {
    expect(thirdParty).toContain('lucide-react');
    expect(violations('./mod/a.tsx', "import { Button } from '@prometheon/ui';\nimport { X } from 'lucide-react';\nimport { y } from './sub/y';")).toEqual([]);
    expect(violations('./mod/a.tsx', "import { s } from '@prometheon/domain';\nimport x from '../PluginSlotHost';\nconst m = import('left-pad');")).toEqual(['@prometheon/domain', '../PluginSlotHost', 'left-pad']);
    for (const [file, source] of Object.entries(sources)) expect(violations(file, source)).toEqual([]);
  });
});
