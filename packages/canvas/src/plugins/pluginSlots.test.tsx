import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type {
  PluginHostApi, PluginListEntry, PluginScopeEntry, PluginState, PluginSurfaceDef, PluginToolResult, PluginUiPlugin, PluginViewData, PrometheonPluginManifest,
} from '@prometheon/contracts';
import { createPluginsApiClient, usePluginsStore, useProjectStore } from '@prometheon/domain';
import { PluginViewBody, PluginViewRenderer } from '@prometheon/inspectors';
import { AppSidebar } from '../AppSidebar';
import { PluginSlotHost } from './PluginSlotHost';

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

  it('renders nothing at all without a surface, and loads no compiled module while its plugin is off', () => {
    const load = vi.fn(() => Promise.resolve({ components: {} }));
    const ui: PluginUiPlugin = { uiModule: 'mod', load };
    for (const plugins of [[], [entry('p', 'off', { ui_module: 'mod' })], [entry('p', 'needs_approval', { ui_module: 'mod' })]]) {
      const { container, unmount } = render(<PluginSlotHost slot="app_page" scope={{ kind: 'app' }} plugins={plugins.map((e) => ({ entry: e }))} createHost={(): PluginHostApi => host()} getPluginUi={(): PluginUiPlugin => ui} />);
      expect(container.innerHTML).toBe('');
      unmount();
    }
    expect(load).not.toHaveBeenCalled();
  });

  it('draws a surface through its compiled module when there is one, else from its data, loading the module once', async () => {
    const load = vi.fn(() => Promise.resolve({ components: { page: (): ReactElement => <p>compiled page</p> } }));
    const ui: PluginUiPlugin = { uiModule: 'mod', load };
    const plugin = entry('p', 'on', { ui_module: 'mod', contributes: { surfaces: [surface('page'), surface('other')] } });
    const stable = host();
    render(<PluginSlotHost slot="app_page" scope={{ kind: 'app' }} plugins={[{ entry: plugin }]} createHost={(): PluginHostApi => stable} getPluginUi={(m): PluginUiPlugin | undefined => (m === 'mod' ? ui : undefined)} />);
    expect(await screen.findByText('compiled page')).toBeTruthy();
    expect(await screen.findByText('from data')).toBeTruthy();
    expect(load).toHaveBeenCalledTimes(1);
  });

  it.each<[PluginViewData, string]>([
    [{ kind: 'table', columns: ['Name', 'Score'], rows: [['<b>a</b>', 3], [{ x: 1 }, null]] }, 'NameScore<b>a</b>3{"x":1}'],
    [{ kind: 'key_value', entries: [{ label: 'Model', value: 'm-1' }] }, 'Modelm-1'],
    [{ kind: 'cards', cards: [{ title: 'Card', body: 'Body', badges: ['new'] }] }, 'CardBodynew'],
    [{ kind: 'text', text: '**not markdown**' }, '**not markdown**'],
    [{ kind: 'diff', before: 'old', after: 'new', path: 'a.txt' }, 'a.txtBeforeoldAfternew'],
    [{ kind: 'trace', steps: [{ label: 'read', detail: 'file' }] }, '1readfile'],
    [{ kind: 'graph', nodes: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], edges: [{ from: 'a', to: 'b', label: 'then' }] }, 'Aleads to B (then)B'],
  ])('draws the %s view as plain text', (data, text) => {
    const { container } = render(<PluginViewBody data={data} />);
    expect(container.textContent).toBe(text);
    expect(container.querySelector('b')).toBeNull();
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

  it('disables an action whose arguments need a form, keeps defaulted ones sendable, and reads the data again after it ran', async () => {
    const field = { key: 'q', label: 'Q', field_type: 'string' } as const;
    const formOnly = { id: 'ask', label: 'Ask', tool: 't', arguments: [field] };
    const { unmount } = render(<PluginViewRenderer surface={surface('f')} actions={[formOnly]} confirmActions={false} host={host()} />);
    expect(screen.getByTestId<HTMLButtonElement>('plugin-action-ask').disabled).toBe(true);
    expect(screen.getByTestId('plugin-action-needs-form-ask').textContent).toBe('Ask: This action needs a form that is not built yet.');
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

  it('lists a plugin page in the sidebar only while its plugin is on', async () => {
    useProjectStore.setState({ activeProjectId: null });
    const sidebar = (): ReactElement => <AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onCreateNewFlowForProject={vi.fn()} onApplyProjectRepo={vi.fn()} />;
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
    render(<AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onCreateNewFlowForProject={vi.fn()} onApplyProjectRepo={vi.fn()} pluginsClient={pluginsClient} />);
    expect(await screen.findByTestId('nav-item-plugin-b-page')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-plugin-a-page')).toBeNull();
    expect(scopes).toHaveBeenCalledWith('proj', undefined);
    // A page open in one project closes on a switch and stays closed once the next one answers.
    fireEvent.click(screen.getByTestId('nav-item-plugin-b-page'));
    expect(await screen.findByTestId('plugin-page')).toBeTruthy();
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
