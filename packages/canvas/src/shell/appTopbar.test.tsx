import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, FlowSummary, PluginListEntry, Project, ThemeSlotValues, TriggerConfig } from '@prometheon/contracts';
import {
  APP_PAGES, useAttentionStore, useConnectionStore, useNavigationStore,
  usePlanMeterStore, usePluginsStore, useProjectStore, useRunTelemetryStore, useSessionStore,
} from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { clearActiveThemePack, setActiveThemePack } from '@prometheon/ui';
import { ShellLayout } from './ShellLayout';
import { AppContextBar } from './nav/AppContextBar';
import { AppDock } from './nav/AppDock';
import { AppNav, triggerNavFromKeyboard, useAppNavRegions } from './nav/AppNav';
import { AppRail } from './nav/AppRail';
import { AppTopbar, computeVisibleNavCount } from './nav/AppTopbar';

const TRUST_REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };

const packWithSlots = (slots: Partial<ThemeSlotValues>): CompiledThemePack => ({
  id: 'test-nav', version: '1.0.0', modes: ['light', 'dark'], compiled_hash: 'h_nav_03', stylesheet: '', runtime: { slots },
});

const makeProject = (id: string, name: string, extra: Partial<Project> = {}): Project => ({
  id, name, description: '', root_path: `/src/${id}`, asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, ...extra,
});

const makeFlow = (id: string, name: string, extra: Partial<FlowSummary> = {}): FlowSummary => ({
  id, name, description: '', node_count: 2, edge_count: 1, updated_at_ms: 1, ...extra,
});

const makePluginPageEntry = (pluginId: string, surfaceId: string, title: string): PluginListEntry => ({
  manifest: {
    schema_version: 2, plugin_id: pluginId, name: title, version: '1.0.0', description: 'Test plugin',
    capabilities: [], env_names: [], settings_schema: [],
    contributes: { surfaces: [{ id: surfaceId, slot: 'app_page', title, view: 'text', data_file: 'notes.json' }] },
  },
  state: 'on', compatibility: { status: 'compatible' }, trust_review: TRUST_REVIEW, review_hash: 'h1', env: [],
  record: {
    plugin_id: pluginId, source_id: 's1', version: '1.0.0', pin: { kind: 'content_hash', hash: 'c1' },
    approval: { status: 'approved', review: TRUST_REVIEW, approved_at_utc_ms: 1, review_hash: 'h1' }, app_enabled: true,
  },
});

const sampleTrigger: TriggerConfig = {
  id: 'trg_ci', project_id: 'prj_a', name: 'CI watch', enabled: true, daily_ceiling: 2, overlap: 'queue',
  kind: { kind: 'schedule', schedule: { every: 'interval', minutes: 15 } },
  launch: { title: 'CI', brief: '', yolo_enabled: false, turns: [] }, created_at_utc_ms: 1, updated_at_utc_ms: 1,
};

const mockRect = (width: number): DOMRect => ({
  x: 0, y: 0, width, height: 32, top: 0, right: width, bottom: 32, left: 0, toJSON: (): Record<string, number> => ({ width }),
});

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
  useAttentionStore.setState({ items: [] });
  usePluginsStore.setState({ installed: [] });
  usePlanMeterStore.setState({ overview: null });
  useRunTelemetryStore.getState().reset();
  useConnectionStore.setState({ reach: 'online' });
});

afterEach(() => { cleanup(); clearActiveThemePack(); vi.restoreAllMocks(); });

describe('computeVisibleNavCount', () => {
  it('keeps all items when they fit without More, and reserves More width when they overflow', () => {
    expect(computeVisibleNavCount(500, [80, 80, 80], 70, 4)).toBe(3);
    expect(computeVisibleNavCount(248, [80, 80, 80], 70, 4)).toBe(3);
    expect(computeVisibleNavCount(247, [80, 80, 80], 70, 4)).toBe(2);
    expect(computeVisibleNavCount(100, [80, 80, 80], 70, 4)).toBe(0);
    expect(computeVisibleNavCount(0, [80, 80, 80], 70, 4)).toBe(3);
    expect(computeVisibleNavCount(500, [], 70, 4)).toBe(0);
  });
});

describe('AppTopbar (1440x900)', () => {
  it('names the open session with its status (dot and word) and its live duration, and claims no run while unreachable (W7-LIVE)', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    try {
      const now = Date.now();
      useSessionStore.setState({ sessions: [makeSession({ id: 'ses_live', status: 'Running', title: 'Hop physics', created_at_utc_ms: now - 61_000 })] });
      useNavigationStore.getState().openSession('ses_live');
      render(<AppTopbar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
      expect(screen.getByTestId('topbar-session-title').textContent).toBe('Hop physics');
      expect(screen.getByTestId('topbar-session').textContent).toContain('Running');
      expect(screen.getByTestId('topbar-session-dot').className).toContain('animate-pulse');
      expect(screen.getByTestId('topbar-session-duration').textContent).toBe('1:01');
      act(() => { vi.advanceTimersByTime(1_000); });
      expect(screen.getByTestId('topbar-session-duration').textContent).toBe('1:02');
      act(() => { useRunTelemetryStore.setState({ liveUnreachableBySession: { ses_live: true } }); });
      expect(screen.getByTestId('topbar-session-dot').className).not.toContain('animate-pulse');
      expect(screen.getByTestId('topbar-session').textContent).toContain('Last known: Running');
      act(() => { vi.advanceTimersByTime(2_000); });
      expect(screen.getByTestId('topbar-session-duration').textContent).toBe('1:02');
      // Leaving the session page takes the heading away.
      act(() => { useNavigationStore.getState().setActivePage('flows'); });
      expect(screen.queryByTestId('topbar-session')).toBeNull();
    } finally {
      useRunTelemetryStore.setState({ liveUnreachableBySession: {} });
      vi.useRealTimers();
    }
  });

  it('renders brand, all APP_PAGES, plugin pages, attention badge and sessions live dot with matching testids', () => {
    const onSelectProject = vi.fn();
    useAttentionStore.setState({
      items: [{
        id: 'att_1', kind: 'HumanReviewGate', session_id: 'ses_1', session_title: 'Deploy',
        turn_id: 'trn_1', project_id: 'prj_a', project_name: 'Site', sentence: 'Approve', action_label: 'Review', waiting_since_utc_ms: 1,
      }],
    });
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_notes', 'board', 'Notes Board')] });
    useRunTelemetryStore.setState({ runStatus: 'Running' });

    render(<AppTopbar savedFlows={[makeFlow('flow_1', 'Deploy check')]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onSelectWorkspaceProject={onSelectProject} />);

    const bar = screen.getByTestId('app-topbar');
    expect(bar.getAttribute('data-part')).toBe('nav');
    expect(bar.getAttribute('data-variant')).toBe('topbar');
    expect(bar.style.height).toBe('var(--nav-bar-height)');
    expect(bar.querySelector('[data-part="nav-header"]')).not.toBeNull();

    for (const page of APP_PAGES) {
      const btn = screen.getByTestId(`nav-item-${page}`);
      expect(btn.getAttribute('data-part')).toBe('nav-item');
      expect(btn.getAttribute('data-variant')).toBe('topbar');
    }

    const homeBtn = screen.getByTestId('nav-item-home');
    expect(homeBtn.getAttribute('aria-current')).toBe('page');
    expect(homeBtn.getAttribute('data-state')).toContain('current');
    expect(homeBtn.getAttribute('data-state')).toContain('attention');
    expect(screen.getByTestId('nav-home-attention-count').textContent).toBe('1');
    expect(screen.getByTestId('nav-sessions-live-dot')).toBeTruthy();

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');
    expect(screen.getByTestId('nav-item-flows').getAttribute('aria-current')).toBe('page');

    fireEvent.click(screen.getByTestId('nav-item-home'));
    expect(onSelectProject).toHaveBeenCalledWith(null);

    fireEvent.click(screen.getByTestId('nav-item-plugin-acme_notes-board'));
    expect(screen.getByTestId('plugin-page')).toBeTruthy();
  });

  it('moves tabs that do not fit into More by measuring, keeps their testids, and restores them on widen', () => {
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_notes', 'board', 'Notes Board')] });
    let navWidth = 420;
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      if (this.tagName === 'NAV') return mockRect(navWidth);
      if (this.getAttribute('data-topbar-measure-item') === 'true') return mockRect(100);
      if (this.getAttribute('data-topbar-measure-more') === 'true') return mockRect(76);
      return mockRect(0);
    });

    render(<AppTopbar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    expect(screen.getByTestId('nav-item-home')).toBeTruthy();
    expect(screen.getByTestId('nav-item-search')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-flows')).toBeNull();

    const moreTrigger = screen.getByTestId('topbar-more-trigger');
    fireEvent.click(moreTrigger);
    const moreMenu = screen.getByTestId('topbar-more-menu');
    expect(within(moreMenu).getByTestId('nav-item-flows')).toBeTruthy();
    expect(within(moreMenu).getByTestId('nav-item-builder')).toBeTruthy();
    expect(within(moreMenu).getByTestId('nav-item-plugin-acme_notes-board')).toBeTruthy();

    // Menu supports ArrowDown/ArrowUp/Home/End roving focus.
    const menuEl = within(moreMenu).getByRole('menu');
    fireEvent.keyDown(menuEl, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));
    fireEvent.keyDown(menuEl, { key: 'End' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-plugin-acme_notes-board'));
    fireEvent.keyDown(menuEl, { key: 'Home' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));

    fireEvent.click(within(moreMenu).getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');
    expect(screen.queryByTestId('topbar-more-menu')).toBeNull();
    expect(screen.getByTestId('topbar-more-trigger').getAttribute('data-state')).toContain('current');

    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(screen.getByTestId('topbar-more-trigger'));

    navWidth = 1200;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(screen.queryByTestId('topbar-more-trigger')).toBeNull();
    expect(screen.getByTestId('nav-item-flows')).toBeTruthy();
    expect(screen.getByTestId('nav-item-plugin-acme_notes-board')).toBeTruthy();
  });

  it('moves focus across tabs with arrow, Home and End keys and focuses the active tab on [', () => {
    render(<AppTopbar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    act(() => { useNavigationStore.getState().setActivePage('agents'); });

    const agentsTab = screen.getByTestId('nav-item-agents');
    const libraryTab = screen.getByTestId('nav-item-library');
    const homeTab = screen.getByTestId('nav-item-home');
    const builderTab = screen.getByTestId('nav-item-builder');

    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(agentsTab);
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);

    fireEvent.keyDown(agentsTab, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(libraryTab);
    fireEvent.keyDown(libraryTab, { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(agentsTab);
    fireEvent.keyDown(agentsTab, { key: 'End' });
    expect(document.activeElement).toBe(builderTab);
    fireEvent.keyDown(builderTab, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(homeTab);
    fireEvent.keyDown(homeTab, { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(builderTab);
    fireEvent.keyDown(builderTab, { key: 'Home' });
    expect(document.activeElement).toBe(homeTab);
  });

  it('exposes projects, search, sessions, triggers, agent library, saved flows, plan meter, Stop everything and footer', async () => {
    useProjectStore.setState({
      projects: [makeProject('prj_a', 'Site'), makeProject('prj_b', 'Hop'), makeProject('prj_old', 'Old', { archived_at_utc_ms: 5 })],
      activeProjectId: 'prj_a',
    });
    useSessionStore.setState({
      sessions: [makeSession({ id: 'ses_1', project_id: 'prj_a', status: 'Running', title: 'Sound effects' })],
    });
    const nowMs = Date.now();
    usePlanMeterStore.setState({
      overview: {
        limit_events: [], thresholds: { warn_percent: 80, critical_percent: 95 },
        clis: [{ harness_id: 'claude', login: 'signed_in', active_sessions: [], active_agents: [], at_limit_until_utc_ms: null, last_limit_at_utc_ms: null }],
        windows: [{ harness_id: 'claude', read_at_utc_ms: nowMs, level: 'ok', sample: { window_key: '5h', label: '5h', used_percent: 42, resets_at_utc_ms: nowMs + 3_600_000 } }],
      },
    });
    const onSelectFlow = vi.fn();
    const onOpenLibrary = vi.fn();
    const emptyRecovery = { sessions: [], triggers_suspended: false };
    const stopClient: RecoveryClient = {
      getRecoveryBanner: vi.fn(async () => emptyRecovery), resumeAllStopped: vi.fn(async () => emptyRecovery),
      dismissRecoveryBanner: vi.fn(async () => emptyRecovery), resumeTriggers: vi.fn(async () => emptyRecovery),
      emergencyStop: vi.fn(async () => { throw new Error('Daemon offline'); }),
    };

    render(
      <AppTopbar
        savedFlows={[makeFlow('flow_1', 'Ask first'), makeFlow('flow_2', 'Code it'), makeFlow('flow_3', 'Deploy check'), makeFlow('flow_4', 'Trading desk')]}
        activeFlowId="flow_1" onSelectFlow={onSelectFlow} onSelectWorkspaceProject={vi.fn()} onOpenAgentLibrary={onOpenLibrary}
        triggersClient={{ listProjectTriggers: vi.fn(async () => [sampleTrigger]) }} recoveryClient={stopClient}
      />,
    );

    const projectBtn = screen.getByTestId('topbar-project-trigger');
    expect(projectBtn.textContent).toContain('Site');
    fireEvent.click(projectBtn);

    const panel = screen.getByTestId('topbar-project-panel');
    expect(within(panel).getByTestId('workspace-project-switcher')).toBeTruthy();
    expect(within(panel).getByTestId('sidebar-all-workspaces-button')).toBeTruthy();
    expect(within(panel).getByTestId('sidebar-search-input')).toBeTruthy();
    expect(within(panel).getByTestId('sidebar-show-archived')).toBeTruthy();

    fireEvent.click(within(panel).getByTestId('sidebar-project-expand-prj_a'));
    expect(within(panel).getByTestId('sidebar-session-ses_1')).toBeTruthy();
    expect(await within(panel).findByTestId('sidebar-trigger-trg_ci')).toBeTruthy();

    fireEvent.click(within(panel).getByTestId('sidebar-flow-flow_3'));
    expect(onSelectFlow).toHaveBeenCalledWith('flow_3');
    expect(screen.queryByTestId('topbar-project-panel')).toBeNull();

    fireEvent.click(projectBtn);
    fireEvent.click(screen.getByTestId('sidebar-global-agent-library'));
    expect(onOpenLibrary).toHaveBeenCalledTimes(1);

    expect(screen.getByTestId('sidebar-plan-meters')).toBeTruthy();
    expect(screen.getByTestId('sidebar-plan-meter-claude')).toBeTruthy();
    for (const id of ['nav-item-plans', 'nav-item-settings', 'nav-help-menu', 'theme-toggle', 'sidebar-server-status']) {
      expect(screen.getByTestId(id)).toBeTruthy();
    }

    const stopBtn = screen.getByTestId('sidebar-stop-everything');
    expect(stopBtn.closest('[data-protected="guarded"]')).not.toBeNull();
    fireEvent.click(stopBtn);
    await vi.waitFor(() => { expect(screen.getByTestId('sidebar-stop-everything-error').textContent).toContain('Daemon offline'); });
    expect(screen.getByTestId('sidebar-stop-everything-error-dot')).toBeTruthy();
  });
});

describe('AppContextBar', () => {
  it('shows brand mark, screen title, live quota strip and Stop everything without redundant nav controls', () => {
    useProjectStore.setState({ projects: [makeProject('prj_a', 'Hop')], activeProjectId: 'prj_a' });
    const nowMs = Date.now();
    usePlanMeterStore.setState({
      overview: {
        limit_events: [],
        thresholds: { warn_percent: 80, critical_percent: 95 },
        clis: [{ harness_id: 'ClaudeCode', login: 'signed_in', active_sessions: [], active_agents: [], at_limit_until_utc_ms: null, last_limit_at_utc_ms: null }],
        windows: [{ harness_id: 'ClaudeCode', read_at_utc_ms: nowMs, level: 'ok', sample: { window_key: '5h', label: '5h', used_percent: 42, resets_at_utc_ms: nowMs + 3_600_000 } }],
      },
    });

    render(<AppContextBar savedFlows={[makeFlow('flow_1', 'Deploy check')]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onOpenAgentLibrary={vi.fn()} />);

    expect(screen.getByTestId('app-context-bar').getAttribute('data-part')).toBe('context-bar');
    expect(screen.getByTestId('app-context-bar').querySelector('[data-testid="brand-mark-default"] svg')?.getAttribute('data-brand-flame')).toBe('prometheon');
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Home');
    // The title takes the bar's ink, which a theme may set on the part `context-bar`.
    expect(screen.getByTestId('context-bar-title').className).not.toMatch(/(^|\s)text-[a-z-]*foreground(\s|$)/);

    act(() => { useNavigationStore.getState().setActivePage('projects'); });
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Hop');

    act(() => { useNavigationStore.getState().setActivePage('flows'); });
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Flows');

    act(() => {
      useSessionStore.setState({ sessions: [makeSession({ id: 'ses_live', project_id: 'prj_a', status: 'Running', title: 'Hop physics' })] });
      useNavigationStore.getState().openSession('ses_live');
    });
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Hop physics');
    expect(screen.getByTestId('context-bar-session-dot').className).toContain('animate-pulse');
    expect(screen.getByTestId('context-bar-session-duration').className).toContain('tabular-nums');

    expect(screen.queryByTestId('context-bar-project-trigger')).toBeNull();
    expect(screen.queryByTestId('context-bar-flows-trigger')).toBeNull();
    expect(screen.queryByTestId('sidebar-global-agent-library')).toBeNull();

    expect(screen.getByTestId('context-bar-quota-strip')).toBeTruthy();
    expect(screen.getByTestId('quota-pill-value-claude').textContent).toBe('42%');
    expect(screen.getByTestId('quota-pill-antigravity')).toBeTruthy();
    expect(screen.getByTestId('quota-pill-value-codex').textContent).toBe('—');

    fireEvent.click(screen.getByTestId('quota-pill-claude'));
    const popover = screen.getByTestId('quota-popover-claude');
    expect(popover.textContent).toContain('42% used');
    expect(popover.textContent).toContain('58% left');
    fireEvent.click(within(popover).getByTestId('quota-popover-open-plans'));
    expect(useNavigationStore.getState().activePage).toBe('plans');

    expect(screen.getByTestId('sidebar-stop-everything').closest('[data-protected="guarded"]')).not.toBeNull();
  });

  it('shows the open session\'s live duration, a second further each second, and an ended one\'s fixed time (W7-LIVE)', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    try {
      const now = Date.now();
      useSessionStore.setState({ sessions: [
        makeSession({ id: 'ses_live', status: 'Running', title: 'Hop physics', created_at_utc_ms: now - 125_000 }),
        makeSession({ id: 'ses_done', status: 'Completed', title: 'Old', created_at_utc_ms: now - 600_000, updated_at_utc_ms: now - 540_000 }),
      ] });
      useNavigationStore.getState().openSession('ses_live');
      render(<AppContextBar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
      expect(screen.getByTestId('context-bar-session-duration').textContent).toBe('2:05');
      act(() => { vi.advanceTimersByTime(1_000); });
      expect(screen.getByTestId('context-bar-session-duration').textContent).toBe('2:06');
      act(() => { useNavigationStore.getState().openSession('ses_done'); });
      expect(screen.getByTestId('context-bar-title').textContent).toBe('Old');
      expect(screen.getByTestId('context-bar-session-duration').textContent).toBe('1:00');
      expect(screen.getByTestId('context-bar-session-dot').className).not.toContain('animate-pulse');
      // Another page than the session: its name, no session.
      act(() => { useNavigationStore.getState().setActivePage('flows'); });
      expect(screen.queryByTestId('context-bar-session-duration')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('omits Stop everything and brand mark when hideStop is set for rail pairing while keeping quota strip and footer', () => {
    render(<AppContextBar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} hideStop />);
    expect(screen.queryByTestId('sidebar-stop-everything')).toBeNull();
    expect(screen.getByTestId('app-context-bar').querySelector('[data-testid="brand-mark-default"]')).toBeNull();
    expect(screen.getByTestId('context-bar-quota-strip')).toBeTruthy();
    expect(screen.getByTestId('nav-item-settings')).toBeTruthy();

    fireEvent.click(screen.getByTestId('quota-pill-codex'));
    fireEvent.click(within(screen.getByTestId('quota-popover-codex')).getByTestId('quota-popover-open-plans'));
    expect(useNavigationStore.getState().activePage).toBe('plans');
  });
});

describe('AppNav and ShellLayout across all four nav.model values', () => {
  function ShellHarness(props: { readonly chromeless?: boolean }): ReactElement {
    const regions = useAppNavRegions(props.chromeless ?? false, { savedFlows: [makeFlow('flow_1', 'Alpha')], activeFlowId: 'flow_1', onSelectFlow: vi.fn() });
    return <ShellLayout {...regions} main={<div data-testid="main-content">Page</div>} />;
  }

  it('uses dock by default under base theme and switches cleanly to sidebar and topbar regions', () => {
    render(<ShellHarness />);
    const root = screen.getByTestId('flow-workbench');
    expect(root.getAttribute('data-nav-model')).toBe('dock');
    expect(screen.getByTestId('app-context-bar').closest('[data-shell-region="top"]')).not.toBeNull();
    expect(screen.getByTestId('app-dock').closest('[data-shell-region="float-bottom"]')).not.toBeNull();
    expect(screen.getByRole('main').getAttribute('data-dock-clearance')).toBe('true');

    // Switching to sidebar mounts AppSidebar in the nav column and `[` folds it.
    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' })); });
    expect(root.getAttribute('data-nav-model')).toBe('sidebar');
    expect(screen.getByTestId('app-sidebar').closest('[data-shell-region="nav"]')).not.toBeNull();
    expect(screen.getByRole('main').getAttribute('data-dock-clearance')).toBeNull();
    act(() => { triggerNavFromKeyboard(); });
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(true);
    expect(document.activeElement).toBe(screen.getByTestId('sidebar-toggle'));

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'topbar' })); });
    expect(root.getAttribute('data-nav-model')).toBe('topbar');
    expect(screen.getByTestId('app-topbar').closest('[data-shell-region="top"]')).not.toBeNull();
    expect(root.querySelector('[data-shell-region="nav"]')).toBeNull();
    expect(screen.getByRole('main').className).toContain('flex-1');
  });

  it('renders AppRail as rail (NAV-05) and AppDock as dock (NAV-04)', () => {
    const baseProps = { savedFlows: [], activeFlowId: 'flow_1', onSelectFlow: vi.fn() };
    const { rerender } = render(<AppRail {...baseProps} />);
    expect(screen.getByTestId('app-rail')).toBeTruthy();
    rerender(<AppDock {...baseProps} />);
    expect(screen.getByTestId('app-dock')).toBeTruthy();

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'rail' })); });
    rerender(<AppNav {...baseProps} />);
    expect(screen.getByTestId('app-rail')).toBeTruthy();

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'dock' })); });
    rerender(<AppNav {...baseProps} />);
    expect(screen.getByTestId('app-dock')).toBeTruthy();
  });

  it('places rail in nav column (mirroring nav.side) and dock in float-bottom with dock clearance', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'rail', 'nav.side': 'right' }));
    const { rerender } = render(<ShellLayout top={<div data-testid="ctx-top">Context</div>} nav={<div data-testid="rail-nav">Rail</div>} main={<div>Main</div>} />);

    const root = screen.getByTestId('flow-workbench');
    expect(root.getAttribute('data-nav-model')).toBe('rail');
    expect(screen.getByTestId('ctx-top').closest('[data-shell-region="top"]')).not.toBeNull();
    const navRegion = screen.getByTestId('rail-nav').closest('[data-shell-region="nav"]');
    expect(navRegion?.getAttribute('data-side')).toBe('right');
    expect(navRegion?.className).toContain('order-5');

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'dock' })); });
    rerender(<ShellLayout top={<div data-testid="ctx-top">Context</div>} floatBottom={<div data-testid="dock-bar">Dock</div>} main={<div>Main</div>} />);
    expect(root.getAttribute('data-nav-model')).toBe('dock');
    expect(screen.getByTestId('dock-bar').closest('[data-shell-region="float-bottom"]')).not.toBeNull();
    expect(screen.getByRole('main').getAttribute('data-dock-clearance')).toBe('true');
    expect(screen.getByRole('main').style.paddingBottom).toBe('var(--dock-clearance)');

    rerender(<ShellHarness chromeless />);
    const chromelessRoot = screen.getByTestId('flow-workbench');
    expect(chromelessRoot.querySelector('[data-shell-region="top"]')).toBeNull();
    expect(chromelessRoot.querySelector('[data-shell-region="nav"]')).toBeNull();
    expect(chromelessRoot.querySelector('[data-shell-region="float-bottom"]')).toBeNull();
  });

  it('promotes a single nav prop into top for topbar and float-bottom for dock', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'topbar' }));
    const { rerender } = render(<ShellLayout nav={<div data-testid="single-nav">Nav</div>} main={<div>Main</div>} />);
    expect(screen.getByTestId('single-nav').closest('[data-shell-region="top"]')).not.toBeNull();
    expect(screen.getByTestId('flow-workbench').querySelector('[data-shell-region="nav"]')).toBeNull();

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'dock' })); });
    rerender(<ShellLayout nav={<div data-testid="single-nav">Nav</div>} main={<div>Main</div>} />);
    expect(screen.getByTestId('single-nav').closest('[data-shell-region="float-bottom"]')).not.toBeNull();
    expect(screen.getByRole('main').getAttribute('data-dock-clearance')).toBe('true');
  });
});
