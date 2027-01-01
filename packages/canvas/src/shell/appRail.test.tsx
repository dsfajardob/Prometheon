import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, FlowSummary, PluginListEntry, ThemeSlotValues } from '@prometheon/contracts';
import {
  APP_PAGES, useAttentionStore, useConnectionStore, useNavigationStore,
  usePlanMeterStore, usePluginsStore, useProjectStore, useRunTelemetryStore, useSessionStore,
} from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { clearActiveThemePack, setActiveThemePack } from '@prometheon/ui';
import { ThemeSpecimen, getSpecimenEntries } from '../settings/ThemeSpecimen';
import { ShellLayout } from './ShellLayout';
import { triggerNavFromKeyboard, useAppNavRegions } from './nav/AppNav';
import { APP_RAIL_IMPLEMENTED, AppRail } from './nav/AppRail';

const TRUST_REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };

const packWithSlots = (slots: Partial<ThemeSlotValues>): CompiledThemePack => ({
  id: 'test-rail', version: '1.0.0', modes: ['light', 'dark'], compiled_hash: 'h_nav_05', stylesheet: '', runtime: { slots },
});

const makeFlow = (id: string, name: string): FlowSummary => ({
  id, name, description: '', node_count: 2, edge_count: 1, updated_at_ms: 1,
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

const mockRect = (height: number, width = 88): DOMRect => ({
  x: 0, y: 0, width, height, top: 0, right: width, bottom: height, left: 0, toJSON: (): Record<string, number> => ({ width, height }),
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

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  vi.restoreAllMocks();
});

describe('AppRail rendering, testids and nav.side (1440x900)', () => {
  it('flips APP_RAIL_IMPLEMENTED to true and renders all APP_PAGES, plugin pages, attention badge and sessions dot icon-over-label', () => {
    expect(APP_RAIL_IMPLEMENTED).toBe(true);
    const onSelectProject = vi.fn();
    useAttentionStore.setState({
      items: [{
        id: 'att_1', kind: 'HumanReviewGate', session_id: 'ses_1', session_title: 'Deploy',
        turn_id: 'trn_1', project_id: 'prj_a', project_name: 'Site', sentence: 'Approve', action_label: 'Review', waiting_since_utc_ms: 1,
      }],
    });
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_notes', 'board', 'Notes Board')] });
    useRunTelemetryStore.setState({ runStatus: 'Running' });

    render(<AppRail savedFlows={[makeFlow('flow_1', 'Deploy check')]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onSelectWorkspaceProject={onSelectProject} />);

    const rail = screen.getByTestId('app-rail');
    expect(rail.getAttribute('data-part')).toBe('rail');
    expect(rail.getAttribute('data-side')).toBe('left');
    expect(rail.style.width).toBe('var(--nav-rail-width)');
    expect(rail.className).toContain('border-r');
    expect(rail.querySelector('[data-part="nav-header"]')).not.toBeNull();

    for (const page of APP_PAGES) {
      const btn = screen.getByTestId(`nav-item-${page}`);
      expect(btn.getAttribute('data-part')).toBe('nav-item');
      expect(btn.getAttribute('data-variant')).toBe('rail');
      expect(btn.className).toContain('flex-col');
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

  it('moves places that do not fit the rail height into More, keeps their testids, supports arrow keys, and restores them on grow', () => {
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_notes', 'board', 'Notes Board')] });
    let navHeight = 210;
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      if (this.tagName === 'NAV') return mockRect(navHeight);
      if (this.getAttribute('data-rail-measure-item') === 'true') return mockRect(48);
      if (this.getAttribute('data-rail-measure-more') === 'true') return mockRect(48);
      return mockRect(0, 0);
    });

    render(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    expect(screen.getByTestId('nav-item-home')).toBeTruthy();
    expect(screen.getByTestId('nav-item-search')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-flows')).toBeNull();

    const moreTrigger = screen.getByTestId('rail-more-trigger');
    expect(moreTrigger.getAttribute('data-part')).toBe('nav-item');
    expect(moreTrigger.getAttribute('data-variant')).toBe('rail');

    // ArrowRight opens More on a left-side rail.
    moreTrigger.focus();
    fireEvent.keyDown(moreTrigger, { key: 'ArrowRight' });
    const moreMenu = screen.getByTestId('rail-more-menu');
    expect(moreMenu.className).toContain('left-full!');
    expect(within(moreMenu).getByTestId('nav-item-flows')).toBeTruthy();
    expect(within(moreMenu).getByTestId('nav-item-builder')).toBeTruthy();
    expect(within(moreMenu).getByTestId('nav-item-plugin-acme_notes-board')).toBeTruthy();

    // Menu supports ArrowDown/ArrowUp/Home/End/Escape roving focus.
    const menuEl = within(moreMenu).getByRole('menu');
    fireEvent.keyDown(menuEl, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));
    fireEvent.keyDown(menuEl, { key: 'End' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-plugin-acme_notes-board'));
    fireEvent.keyDown(menuEl, { key: 'Home' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));
    fireEvent.keyDown(menuEl, { key: 'Escape' });
    expect(screen.queryByTestId('rail-more-menu')).toBeNull();
    expect(document.activeElement).toBe(moreTrigger);

    // Reopen and pick an overflowed page; More reflects current state and `[` focuses it.
    fireEvent.click(moreTrigger);
    fireEvent.click(within(screen.getByTestId('rail-more-menu')).getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');
    expect(screen.queryByTestId('rail-more-menu')).toBeNull();
    expect(moreTrigger.getAttribute('data-has-current')).toBe('true');
    expect(moreTrigger.getAttribute('data-state')).toContain('current');

    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(moreTrigger);

    // Growing the rail height restores all places directly.
    navHeight = 1000;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(screen.queryByTestId('rail-more-trigger')).toBeNull();
    expect(screen.getByTestId('nav-item-flows')).toBeTruthy();
    expect(screen.getByTestId('nav-item-plugin-acme_notes-board')).toBeTruthy();
  });

  it('supports vertical ArrowDown/ArrowUp/Home/End roving focus and focuses the active key on [', () => {
    render(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    act(() => { useNavigationStore.getState().setActivePage('agents'); });

    const agentsKey = screen.getByTestId('nav-item-agents');
    const libraryKey = screen.getByTestId('nav-item-library');
    const homeKey = screen.getByTestId('nav-item-home');
    const builderKey = screen.getByTestId('nav-item-builder');

    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(agentsKey);
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);

    fireEvent.keyDown(agentsKey, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(libraryKey);
    fireEvent.keyDown(libraryKey, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(agentsKey);
    fireEvent.keyDown(agentsKey, { key: 'End' });
    expect(document.activeElement).toBe(builderKey);
    fireEvent.keyDown(builderKey, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(homeKey);
    fireEvent.keyDown(homeKey, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(builderKey);
    fireEvent.keyDown(builderKey, { key: 'Home' });
    expect(document.activeElement).toBe(homeKey);
  });

  it('mirrors to the right side under nav.side: right and opens More to the left with ArrowLeft', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'rail', 'nav.side': 'right' }));
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      if (this.tagName === 'NAV') return mockRect(160);
      if (this.getAttribute('data-rail-measure-item') === 'true') return mockRect(48);
      if (this.getAttribute('data-rail-measure-more') === 'true') return mockRect(48);
      return mockRect(0, 0);
    });

    render(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    const rail = screen.getByTestId('app-rail');
    expect(rail.getAttribute('data-side')).toBe('right');
    expect(rail.className).toContain('border-l');

    const moreTrigger = screen.getByTestId('rail-more-trigger');
    fireEvent.keyDown(moreTrigger, { key: 'ArrowLeft' });
    const moreMenu = screen.getByTestId('rail-more-menu');
    expect(moreMenu.className).toContain('right-full!');
  });
});

describe('AppRail Stop everything (stop.model) and ShellLayout pairing', () => {
  it('renders guarded Stop everything as standard button by default and as round destructive button when stop.model is round', async () => {
    const emptyRecovery = { sessions: [], triggers_suspended: false };
    const stopClient: RecoveryClient = {
      getRecoveryBanner: vi.fn(async () => emptyRecovery),
      resumeAllStopped: vi.fn(async () => emptyRecovery),
      dismissRecoveryBanner: vi.fn(async () => emptyRecovery),
      resumeTriggers: vi.fn(async () => emptyRecovery),
      emergencyStop: vi.fn(async () => { throw new Error('Daemon offline'); }),
    };

    const { rerender } = render(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} recoveryClient={stopClient} />);
    expect(screen.getByTestId('app-rail').getAttribute('data-stop-model')).toBe('button');
    const defaultStop = screen.getByTestId('sidebar-stop-everything');
    expect(defaultStop.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(defaultStop.className).not.toContain('rounded-full');

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'rail', 'stop.model': 'round' })); });
    rerender(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} recoveryClient={stopClient} />);

    expect(screen.getByTestId('app-rail').getAttribute('data-stop-model')).toBe('round');
    const roundStop = screen.getByTestId('sidebar-stop-everything');
    expect(roundStop.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(roundStop.className).toContain('rounded-full');
    expect(roundStop.className).toContain('bg-destructive');

    fireEvent.click(roundStop);
    await vi.waitFor(() => {
      expect(screen.getByTestId('sidebar-stop-everything-error').textContent).toContain('Daemon offline');
    });
    expect(screen.getByTestId('sidebar-stop-everything-error-dot')).toBeTruthy();
  });

  it('pairs AppRail with AppContextBar hideStop so sidebar-stop-everything appears exactly once', () => {
    function RailShell(): ReactElement {
      const regions = useAppNavRegions(false, { savedFlows: [makeFlow('flow_1', 'Alpha')], activeFlowId: 'flow_1', onSelectFlow: vi.fn() });
      return <ShellLayout {...regions} main={<div data-testid="main-content">Page</div>} />;
    }

    setActiveThemePack(packWithSlots({ 'nav.model': 'rail', 'nav.side': 'right', 'stop.model': 'round' }));
    render(<RailShell />);

    expect(screen.getByTestId('app-context-bar').closest('[data-shell-region="top"]')).not.toBeNull();
    const navRegion = screen.getByTestId('app-rail').closest('[data-shell-region="nav"]');
    expect(navRegion?.getAttribute('data-side')).toBe('right');
    expect(navRegion?.className).toContain('order-5');

    const stops = screen.getAllByTestId('sidebar-stop-everything');
    expect(stops).toHaveLength(1);
    expect(screen.getByTestId('app-rail').contains(stops[0] ?? null)).toBe(true);
    expect(screen.getByTestId('app-context-bar').contains(stops[0] ?? null)).toBe(false);
  });

  it('registers the rail specimen entry via import.meta.glob and renders rail + nav-item parts', () => {
    const entry = getSpecimenEntries().find((e) => e.id === 'rail');
    expect(entry).toBeDefined();
    expect(entry?.parts).toContain('rail');
    expect(entry?.parts).toContain('nav-item');

    render(<ThemeSpecimen pack={packWithSlots({ 'nav.model': 'rail', 'stop.model': 'round' })} mode="light" />);
    const group = screen.getByTestId('specimen-group-rail');
    expect(group.querySelector('[data-part="rail"]')).not.toBeNull();
    expect(group.querySelector('[data-part="nav-item"][data-variant="rail"]')).not.toBeNull();
  });
});
