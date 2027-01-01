import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, FlowSummary, PluginListEntry, ThemeSlotValues } from '@prometheon/contracts';
import {
  APP_PAGES, useAttentionStore, useConnectionStore, useNavigationStore,
  usePlanMeterStore, usePluginsStore, useProjectStore, useRunTelemetryStore, useRunningLinesStore, useSessionStore,
} from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import {
  Dialog, DialogContent, DialogHeader, DialogTitle, Toaster,
  clearActiveThemePack, clearToasts, setActiveThemePack, toast,
} from '@prometheon/ui';
import { ThemeSpecimen, getSpecimenEntries } from '../settings/ThemeSpecimen';
import { ShellLayout } from './ShellLayout';
import {
  APP_DOCK_IMPLEMENTED, AppDock, DOCK_FULL_WIDTH_BREAKPOINT_PX,
  computeDockVisiblePages, isDockFullWidth, shouldShowDockLabel,
} from './nav/AppDock';
import { triggerNavFromKeyboard, useAppNavRegions } from './nav/AppNav';
import { NavPluginPages } from './nav/NavPluginPages';
import { NavPrimaryItems } from './nav/NavPrimaryItems';
import { navItemClassName, resolveNavLabelPlacement } from './nav/navPageMeta';
import { usePluginPageDialog } from './nav/usePluginPageDialog';

const TRUST_REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };

const packWithSlots = (slots: Partial<ThemeSlotValues>): CompiledThemePack => ({
  id: 'test-dock', version: '1.0.0', modes: ['light', 'dark'], compiled_hash: 'h_nav_04', stylesheet: '', runtime: { slots },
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

const mockRect = (width: number): DOMRect => ({
  x: 0, y: 0, width, height: 40, top: 0, right: width, bottom: 40, left: 0, toJSON: (): Record<string, number> => ({ width }),
});

function setWindowWidth(width: number): void {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: width });
}

beforeEach(() => {
  window.localStorage.clear();
  setWindowWidth(1440);
  clearActiveThemePack();
  clearToasts();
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
  act(() => { clearToasts(); });
  setWindowWidth(1440);
  vi.restoreAllMocks();
});

describe('AppDock pure helpers and NavSectionProps labels', () => {
  it('flips APP_DOCK_IMPLEMENTED to true and evaluates dock.labels, full-width breakpoint and overflow', () => {
    expect(APP_DOCK_IMPLEMENTED).toBe(true);
    expect(shouldShowDockLabel('always', false)).toBe(true);
    expect(shouldShowDockLabel('always', true)).toBe(true);
    expect(shouldShowDockLabel('current', false)).toBe(false);
    expect(shouldShowDockLabel('current', true)).toBe(true);
    expect(shouldShowDockLabel('none', false)).toBe(false);
    expect(shouldShowDockLabel('none', true)).toBe(false);

    expect(isDockFullWidth(DOCK_FULL_WIDTH_BREAKPOINT_PX - 1)).toBe(true);
    expect(isDockFullWidth(1024)).toBe(true);
    expect(isDockFullWidth(DOCK_FULL_WIDTH_BREAKPOINT_PX)).toBe(false);
    expect(isDockFullWidth(1440)).toBe(false);
    expect(isDockFullWidth(0)).toBe(false);

    // Without plugin pages: keeps all 8 when they fit, reserves More width only on overflow.
    expect(computeDockVisiblePages(600, [70, 70, 70], 64, false, 4)).toBe(3);
    expect(computeDockVisiblePages(218, [70, 70, 70], 64, false, 4)).toBe(3);
    expect(computeDockVisiblePages(217, [70, 70, 70], 64, false, 4)).toBe(2);
    // With plugin pages: More is always shown, so More width is reserved up front.
    expect(computeDockVisiblePages(218, [70, 70, 70], 64, true, 4)).toBe(2);
    expect(computeDockVisiblePages(60, [70, 70], 64, true, 4)).toBe(0);
    expect(computeDockVisiblePages(0, [70, 70], 64, true, 4)).toBe(2);
  });

  it('resolves NavSectionProps labels (beside, under, none) with compact fallback', () => {
    expect(resolveNavLabelPlacement({ orientation: 'vertical', compact: false })).toBe('beside');
    expect(resolveNavLabelPlacement({ orientation: 'vertical', compact: true })).toBe('none');
    expect(resolveNavLabelPlacement({ orientation: 'vertical', compact: false, labels: 'under' })).toBe('under');
    expect(resolveNavLabelPlacement({ orientation: 'horizontal', compact: false, labels: 'none' })).toBe('none');
    expect(navItemClassName({ orientation: 'vertical', compact: false, labels: 'under' }, true)).toContain('flex-col');
    expect(navItemClassName({ orientation: 'horizontal', compact: true, labels: 'none' }, false)).toContain('justify-center');
  });
});

describe('AppDock rendering, labels, More overflow and keyboard navigation (1440x900)', () => {
  it('renders all 8 APP_PAGES with matching testids, attention badge, sessions dot and plugin pages under More', () => {
    const onSelectProject = vi.fn();
    useAttentionStore.setState({
      items: [{
        id: 'att_1', kind: 'HumanReviewGate', session_id: 'ses_1', session_title: 'Deploy',
        turn_id: 'trn_1', project_id: 'prj_a', project_name: 'Site', sentence: 'Approve', action_label: 'Review', waiting_since_utc_ms: 1,
      }],
    });
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_notes', 'board', 'Notes Board')] });
    useRunTelemetryStore.setState({ runStatus: 'Running' });

    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onSelectWorkspaceProject={onSelectProject} />);

    const dock = screen.getByTestId('app-dock');
    expect(dock.getAttribute('data-part')).toBe('dock');
    expect(dock.getAttribute('data-labels')).toBe('always');
    expect(dock.getAttribute('data-full-width')).toBe('false');
    expect(dock.className).toContain('rounded-2xl');

    expect(APP_PAGES).toHaveLength(9);
    for (const page of APP_PAGES) {
      const btn = screen.getByTestId(`nav-item-${page}`);
      expect(btn.getAttribute('data-part')).toBe('nav-item');
      expect(btn.getAttribute('data-variant')).toBe('dock');
      expect(btn.textContent.length).toBeGreaterThan(0);
    }

    const homeBtn = screen.getByTestId('nav-item-home');
    expect(homeBtn.getAttribute('aria-current')).toBe('page');
    expect(homeBtn.getAttribute('data-state')).toContain('current');
    expect(homeBtn.getAttribute('data-state')).toContain('attention');
    expect(screen.getByTestId('nav-home-attention-count').textContent).toBe('1');
    // A themable warning badge whose number reads in the foreground ink (the warning colour alone read 3-4:1).
    expect(screen.getByTestId('nav-home-attention-count').getAttribute('data-part')).toBe('badge');
    expect(screen.getByTestId('nav-home-attention-count').className).toContain('text-foreground');
    expect(screen.getByTestId('nav-sessions-live-dot')).toBeTruthy();

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');
    expect(screen.getByTestId('nav-item-flows').getAttribute('aria-current')).toBe('page');

    fireEvent.click(screen.getByTestId('nav-item-home'));
    expect(onSelectProject).toHaveBeenCalledWith(null);

    // Projects opens the last project; clicked again from inside it, the list of projects.
    onSelectProject.mockClear();
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(onSelectProject).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(onSelectProject).toHaveBeenCalledWith(null);

    // Plugin pages live inside the upward More menu.
    const moreTrigger = screen.getByTestId('dock-more-trigger');
    fireEvent.click(moreTrigger);
    const moreMenu = screen.getByTestId('dock-more-menu');
    // Floats above the dock, out of its clipping, kept inside the window.
    expect(moreMenu.style.position).toBe('fixed');
    const pluginItem = within(moreMenu).getByTestId('nav-item-plugin-acme_notes-board');
    fireEvent.click(pluginItem);
    expect(screen.queryByTestId('dock-more-menu')).toBeNull();
    const dialog = screen.getByTestId('plugin-page');
    expect(dialog).toBeTruthy();
    // Dialog portals to document.body outside the dock nav so low-z dock never traps it.
    expect(dock.contains(dialog)).toBe(false);
    expect(moreTrigger.getAttribute('data-state')).toContain('current');
    // Closing the plugin page dialog returns focus cleanly to dock-more-trigger.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('plugin-page')).toBeNull();
    expect(document.activeElement).toBe(moreTrigger);
  });

  it('lights the section of the page shown: Sessions for a session opened from Home, Projects on a project (W7-LIVE)', () => {
    useSessionStore.setState({ sessions: [makeSession({ id: 'ses_run', status: 'Running', title: 'Run' })] });
    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    const current = (): string[] => APP_PAGES.filter((page) => screen.getByTestId(`nav-item-${page}`).getAttribute('aria-current') === 'page');
    expect(current()).toEqual(['home']);
    // A session is open inside Home ("Running now"): the dock says Sessions.
    act(() => { useNavigationStore.getState().openSession('ses_run'); });
    expect(current()).toEqual(['sessions']);
    // The live dot lights only while an agent really works (a step left Running while its cards
    // wait for a review has none).
    expect(screen.queryByTestId('nav-sessions-live-dot')).toBeNull();
    const agent = {
      session_id: 'ses_run', session_title: 'Run', project_name: 'Site', agent_name: 'Coder', elapsed_ms: 1_000, state: null, last_action: null,
      running: { invocation_id: 'inv_1', node_id: 'dev', agent_id: 'agt_starter_backend', started_at_utc_ms: 1 },
    };
    act(() => { useRunningLinesStore.setState({ bySession: { ses_run: [agent] }, loaded: true, stale: false }); });
    expect(screen.getByTestId('nav-sessions-live-dot')).toBeTruthy();
    act(() => { useRunningLinesStore.setState({ stale: true }); });
    expect(screen.queryByTestId('nav-sessions-live-dot')).toBeNull();
    act(() => { useRunningLinesStore.setState({ bySession: {}, lastSeen: {}, loaded: false, stale: false }); });
    act(() => { useNavigationStore.getState().setActivePage('projects'); });
    expect(current()).toEqual(['projects']);
    act(() => { useNavigationStore.getState().setActivePage('flows'); });
    expect(current()).toEqual(['flows']);
    // Pressing Sessions opens the list of every session.
    fireEvent.click(screen.getByTestId('nav-item-sessions'));
    expect(useNavigationStore.getState().activePage).toBe('sessions');
    expect(current()).toEqual(['sessions']);
  });

  it('honours dock.labels (always, current, none) with accessible names when hidden', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'dock', 'dock.labels': 'current' }));
    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    const dock = screen.getByTestId('app-dock');
    expect(dock.getAttribute('data-labels')).toBe('current');
    expect(screen.getByTestId('nav-item-home').textContent).toContain('Home');
    expect(screen.getByTestId('nav-item-flows').textContent).toBe('');
    expect(screen.getByTestId('nav-item-flows').getAttribute('aria-label')).toBe('Flows');

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(screen.getByTestId('nav-item-flows').textContent).toContain('Flows');
    expect(screen.getByTestId('nav-item-home').textContent).toBe('');

    act(() => { setActiveThemePack(packWithSlots({ 'nav.model': 'dock', 'dock.labels': 'none' })); });
    expect(dock.getAttribute('data-labels')).toBe('none');
    for (const page of APP_PAGES) {
      const btn = screen.getByTestId(`nav-item-${page}`);
      expect(btn.textContent).toBe('');
      expect(btn.getAttribute('aria-label')).toBeTruthy();
    }
  });

  it('moves overflowed APP_PAGES into More on narrow widths, keeps testids and restores them on widen', () => {
    let availableWidth = 360;
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      if (this.tagName === 'NAV') return mockRect(availableWidth);
      if (this.getAttribute('data-dock-measure-item') === 'true') return mockRect(80);
      if (this.getAttribute('data-dock-measure-more') === 'true') return mockRect(64);
      return mockRect(0);
    });

    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    expect(screen.getByTestId('nav-item-home')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-builder')).toBeNull();

    const moreTrigger = screen.getByTestId('dock-more-trigger');
    fireEvent.keyDown(moreTrigger, { key: 'ArrowUp' });
    const moreMenu = screen.getByTestId('dock-more-menu');
    expect(within(moreMenu).getByTestId('nav-item-flows')).toBeTruthy();
    expect(within(moreMenu).getByTestId('nav-item-builder')).toBeTruthy();

    const menuEl = within(moreMenu).getByRole('menu');
    fireEvent.keyDown(menuEl, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));
    fireEvent.keyDown(menuEl, { key: 'End' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-builder'));
    fireEvent.keyDown(menuEl, { key: 'Home' });
    expect(document.activeElement).toBe(within(moreMenu).getByTestId('nav-item-dashboard'));

    fireEvent.click(within(moreMenu).getByTestId('nav-item-builder'));
    expect(useNavigationStore.getState().activePage).toBe('builder');
    expect(screen.queryByTestId('dock-more-menu')).toBeNull();
    expect(screen.getByTestId('dock-more-trigger').getAttribute('data-has-current')).toBe('true');

    // `[` focuses dock-more-trigger when the active place sits inside More.
    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(screen.getByTestId('dock-more-trigger'));

    // Escape inside More returns focus to the trigger.
    fireEvent.click(screen.getByTestId('dock-more-trigger'));
    fireEvent.keyDown(within(screen.getByTestId('dock-more-menu')).getByRole('menu'), { key: 'Escape' });
    expect(screen.queryByTestId('dock-more-menu')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('dock-more-trigger'));

    // Widening restores all 8 places and hides More.
    availableWidth = 1200;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(screen.queryByTestId('dock-more-trigger')).toBeNull();
    expect(screen.getByTestId('nav-item-builder')).toBeTruthy();
  });

  it('supports ArrowLeft/ArrowRight/Home/End roving focus and [ shortcut without mutating sidebarCollapsed', () => {
    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    act(() => { useNavigationStore.getState().setActivePage('agents'); });

    const agents = screen.getByTestId('nav-item-agents');
    const library = screen.getByTestId('nav-item-library');
    const home = screen.getByTestId('nav-item-home');
    const builder = screen.getByTestId('nav-item-builder');

    triggerNavFromKeyboard();
    expect(document.activeElement).toBe(agents);
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);

    fireEvent.keyDown(agents, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(library);
    fireEvent.keyDown(library, { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(agents);
    fireEvent.keyDown(agents, { key: 'End' });
    expect(document.activeElement).toBe(builder);
    fireEvent.keyDown(builder, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(home);
    fireEvent.keyDown(home, { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(builder);
    fireEvent.keyDown(builder, { key: 'Home' });
    expect(document.activeElement).toBe(home);
  });

  it('switches to a full-width bottom bar under 1100 px (1024 wide) and back to floating pill at 1440', () => {
    setWindowWidth(1024);
    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    const dock = screen.getByTestId('app-dock');
    expect(dock.getAttribute('data-full-width')).toBe('true');
    expect(dock.className).toContain('w-full');
    expect(dock.className).toContain('rounded-none');

    setWindowWidth(1440);
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(dock.getAttribute('data-full-width')).toBe('false');
    expect(dock.className).toContain('rounded-2xl');
    expect(dock.className).not.toContain('w-full');
  });
});

describe('Dock integration in ShellLayout, NavPrimaryItems/NavPluginPages labels and ThemeSpecimen', () => {
  function DockShellHarness(): ReactElement {
    const regions = useAppNavRegions(false, {
      savedFlows: [makeFlow('flow_1', 'Deploy check')],
      activeFlowId: 'flow_1',
      onSelectFlow: vi.fn(),
    });
    return (
      <ShellLayout
        {...regions}
        main={<div data-testid="main-content">Page body</div>}
        overlays={
          <>
            <Dialog open onOpenChange={vi.fn()}>
              <DialogContent testId="over-dock-dialog">
                <DialogHeader><DialogTitle>Modal</DialogTitle></DialogHeader>
              </DialogContent>
            </Dialog>
            <Toaster />
          </>
        }
      />
    );
  }

  it('places AppContextBar in top, AppDock in float-bottom below drawers/dialogs, keeps dock-clearance and stacks bottom-center toasts above dock', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'dock', 'toast.corner': 'bottom-center' }));
    render(<DockShellHarness />);
    act(() => { toast.info('Saved', { durationMs: 0 }); });

    expect(screen.getByTestId('app-context-bar').closest('[data-shell-region="top"]')).not.toBeNull();
    const floatRegion = screen.getByTestId('app-dock').closest('[data-shell-region="float-bottom"]');
    expect(floatRegion).not.toBeNull();
    // float-bottom sits at z-20 so drawers (z-30/z-40) and dialogs/toasts (z-50) always lie over it.
    expect(floatRegion?.className).toContain('z-20');

    const main = screen.getByRole('main');
    expect(main.getAttribute('data-dock-clearance')).toBe('true');
    expect(main.style.paddingBottom).toBe('var(--dock-clearance)');

    const dialogScrim = screen.getByTestId('over-dock-dialog').parentElement;
    expect(dialogScrim?.className).toContain('z-50');

    const toaster = screen.getByTestId('prometheon-toaster');
    expect(toaster.className).toContain('z-50');
    expect(toaster.style.bottom).toBe('calc(var(--dock-clearance) + 1rem)');
  });

  it('renders NavPrimaryItems and NavPluginPages with labels="under" and labels="none" for NAV-05 reuse', () => {
    useAttentionStore.setState({
      items: [{
        id: 'att_2', kind: 'HumanReviewGate', session_id: 'ses_2', session_title: 'Ship',
        turn_id: 'trn_2', project_id: 'prj_a', project_name: 'Site', sentence: 'Check', action_label: 'Review', waiting_since_utc_ms: 1,
      }],
    });
    usePluginsStore.setState({ installed: [makePluginPageEntry('acme_docs', 'wiki', 'Wiki')] });
    useRunTelemetryStore.setState({ runStatus: 'Running' });

    function SectionHarness(props: { readonly labels: 'beside' | 'under' | 'none' }): ReactElement {
      const dialog = usePluginPageDialog(undefined);
      return (
        <div>
          <NavPrimaryItems orientation="vertical" compact={false} labels={props.labels} itemVariant="rail" focusTarget onOpenProject={vi.fn()} />
          <NavPluginPages orientation="vertical" compact={false} labels={props.labels} itemVariant="rail" focusTarget dialog={dialog} />
        </div>
      );
    }

    const { rerender } = render(<SectionHarness labels="under" />);
    const home = screen.getByTestId('nav-item-home');
    expect(home.getAttribute('data-part')).toBe('nav-item');
    expect(home.getAttribute('data-variant')).toBe('rail');
    expect(home.getAttribute('data-nav-focus-target')).toBe('true');
    expect(home.className).toContain('flex-col');
    expect(home.textContent).toContain('Home');
    expect(screen.getByTestId('nav-home-attention-count').textContent).toBe('1');
    expect(screen.getByTestId('nav-sessions-live-dot')).toBeTruthy();

    const pluginBtn = screen.getByTestId('nav-item-plugin-acme_docs-wiki');
    expect(pluginBtn.getAttribute('data-variant')).toBe('rail');
    expect(pluginBtn.className).toContain('flex-col');
    expect(pluginBtn.textContent).toContain('Wiki');

    rerender(<SectionHarness labels="none" />);
    expect(screen.getByTestId('nav-item-home').textContent).toBe('');
    expect(screen.getByTestId('nav-item-home').getAttribute('aria-label')).toBe('Home');
    expect(screen.getByTestId('nav-item-plugin-acme_docs-wiki').textContent).toBe('');
    expect(screen.getByTestId('nav-item-plugin-acme_docs-wiki').getAttribute('aria-label')).toBe('Wiki');
  });

  it('registers specimen/dock.tsx in ThemeSpecimen via import.meta.glob', () => {
    const dockEntry = getSpecimenEntries().find((e) => e.id === 'dock');
    expect(dockEntry).toBeDefined();
    expect(dockEntry?.parts).toContain('dock');
    expect(dockEntry?.parts).toContain('nav-item');

    render(<ThemeSpecimen pack={packWithSlots({ 'dock.labels': 'current' })} mode="light" />);
    const group = screen.getByTestId('specimen-group-dock');
    expect(group.querySelector('[data-part="dock"]')).not.toBeNull();
    expect(group.querySelectorAll('[data-part="nav-item"][data-variant="dock"]').length).toBeGreaterThanOrEqual(4);
  });

  it('opens the upward circular "+" quick-create radial menu for Project, Session, and Agent with full keyboard & outside-click support', () => {
    const onAddProject = vi.fn();
    const onNewSession = vi.fn();
    const onNewAgent = vi.fn();
    render(
      <AppDock
        savedFlows={[]}
        activeFlowId="flow_1"
        onSelectFlow={vi.fn()}
        onAddProject={onAddProject}
        onNewSession={onNewSession}
        onNewAgent={onNewAgent}
      />,
    );

    const trigger = screen.getByTestId('dock-quick-create-trigger');
    expect(trigger.getAttribute('aria-haspopup')).toBe('menu');
    expect(trigger.getAttribute('aria-expanded')).toBe('false');
    expect(trigger.className).toContain('rounded-full');
    expect(trigger.getAttribute('data-dock-item')).toBeNull();
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();

    // ArrowUp opens the radial menu and focuses the first item (Project)
    trigger.focus();
    fireEvent.keyDown(trigger, { key: 'ArrowUp' });
    const menu = screen.getByTestId('dock-quick-create-menu');
    expect(trigger.getAttribute('aria-expanded')).toBe('true');
    const projectBtn = within(menu).getByTestId('dock-quick-create-project');
    const sessionBtn = within(menu).getByTestId('dock-quick-create-session');
    const agentBtn = within(menu).getByTestId('dock-quick-create-agent');
    expect(document.activeElement).toBe(projectBtn);

    // ArrowRight / ArrowLeft / Home / End rove across the 3 radial items
    fireEvent.keyDown(menu, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(sessionBtn);
    fireEvent.keyDown(menu, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(agentBtn);
    fireEvent.keyDown(menu, { key: 'Home' });
    expect(document.activeElement).toBe(projectBtn);
    fireEvent.keyDown(menu, { key: 'End' });
    expect(document.activeElement).toBe(agentBtn);

    // Escape closes and returns focus to trigger
    fireEvent.keyDown(menu, { key: 'Escape' });
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Click triggers each of the 3 actions and closes menu first
    fireEvent.click(trigger);
    fireEvent.click(screen.getByTestId('dock-quick-create-project'));
    expect(onAddProject).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();

    fireEvent.click(trigger);
    fireEvent.click(screen.getByTestId('dock-quick-create-session'));
    expect(onNewSession).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();

    fireEvent.click(trigger);
    fireEvent.click(screen.getByTestId('dock-quick-create-agent'));
    expect(onNewAgent).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();

    // Outside mousedown closes the menu
    fireEvent.click(trigger);
    expect(screen.getByTestId('dock-quick-create-menu')).toBeTruthy();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByTestId('dock-quick-create-menu')).toBeNull();
  });

  it('subtracts the measured quick-create control width from narrow dock overflow budget', () => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      // Budget = 360 - 16 (pad) = 344. Subtracting gap (4) + quick-create (46) leaves 294.
      // With 80px items + 64px More: 2 items (164) + gap (4) + More (64) = 232 <= 294; 3 items (248) + 68 = 316 > 294 -> 2 visible.
      if (this.tagName === 'NAV') return mockRect(360);
      if (this.getAttribute('data-dock-measure-item') === 'true') return mockRect(80);
      if (this.getAttribute('data-dock-measure-more') === 'true') return mockRect(64);
      if (this.getAttribute('data-dock-measure-quick-create') === 'true') return mockRect(46);
      return mockRect(0);
    });

    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    expect(screen.getByTestId('nav-item-home')).toBeTruthy();
    expect(screen.getByTestId('nav-item-projects')).toBeTruthy();
    expect(screen.queryByTestId('nav-item-search')).toBeNull();
    expect(screen.getByTestId('dock-more-trigger')).toBeTruthy();
    expect(screen.getByTestId('dock-quick-create-trigger')).toBeTruthy();
  });

  it('lifts AppDock float-bottom and bottom-center toasts above CommandLine when nav.model is dock and command.model is line (Bitfire)', () => {
    setActiveThemePack(
      packWithSlots({
        'nav.model': 'dock',
        'command.model': 'line',
        'toast.corner': 'bottom-center',
      }),
    );
    render(<DockShellHarness />);
    act(() => {
      toast.info('Bitfire notice', { durationMs: 0 });
    });

    const floatRegion = screen.getByTestId('app-dock').closest('[data-shell-region="float-bottom"]');
    expect(floatRegion).not.toBeNull();
    expect(floatRegion?.getAttribute('data-command-line-clearance')).toBe('true');
    expect(floatRegion instanceof HTMLElement ? floatRegion.style.bottom : '').toBe(
      'var(--command-line-height)',
    );
    expect(floatRegion?.className).not.toContain('bottom-0');

    const footerRegion = screen
      .getByTestId('flow-workbench')
      .querySelector('[data-shell-region="footer"][data-command-model="line"]');
    expect(footerRegion).not.toBeNull();

    const main = screen.getByRole('main');
    expect(main.getAttribute('data-dock-clearance')).toBe('true');
    expect(main.style.paddingBottom).toBe('var(--dock-clearance)');

    const toaster = screen.getByTestId('prometheon-toaster');
    expect(toaster.style.bottom).toBe(
      'calc(var(--dock-clearance) + var(--command-line-height) + 1rem)',
    );
  });
});
