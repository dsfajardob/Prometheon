import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CompiledThemePack,
  DashboardResponse,
  FlowSummary,
  ThemeSlotValues,
} from '@prometheon/contracts';
import {
  useAttentionStore,
  useConnectionStore,
  useNavigationStore,
  usePlanMeterStore,
  usePluginsStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import { clearActiveThemePack, setActiveThemePack } from '@prometheon/ui';
import { AppSidebar } from '../AppSidebar';
import { BigNumbers } from '../dashboard/DashboardChartsAndKpis';
import { HomeHero } from '../home/HomeHero';
import { createDefaultPluginRegistry } from '../registry';
import { SettingsPage } from '../settings/SettingsPage';
import { AgentImportJsonModal } from '../workspace/agentsTab/AgentImportJsonModal';
import { AppContextBar } from './nav/AppContextBar';
import { AppTopbar } from './nav/AppTopbar';

const packWithSlots = (slots: Partial<ThemeSlotValues>): CompiledThemePack => ({
  id: 'test-vp13',
  version: '1.0.0',
  modes: ['light', 'dark'],
  compiled_hash: 'h_vp13',
  stylesheet: '',
  runtime: { slots },
});

const makeFlow = (id: string, name: string): FlowSummary => ({
  id,
  name,
  description: '',
  node_count: 2,
  edge_count: 1,
  updated_at_ms: 1,
});

const mockRect = (width: number): DOMRect => ({
  x: 0,
  y: 0,
  width,
  height: 32,
  top: 0,
  right: width,
  bottom: 32,
  left: 0,
  toJSON: (): Record<string, number> => ({ width }),
});

describe('Phase 13 Shell, Home, Settings, Dashboard & Agents viewport hardening', () => {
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

  it('AppContextBar compacts non-essential labels below 860px and preserves accessible names, title floor, theme toggle, and settings (VP-002)', () => {
    render(
      <AppContextBar
        savedFlows={[makeFlow('flow_1', 'Deploy check')]}
        activeFlowId="flow_1"
        onSelectFlow={vi.fn()}
      />,
    );

    const bar = screen.getByTestId('app-context-bar');
    expect(bar.className).toContain('min-w-0');
    expect(bar.className).toContain('gap-1.5');
    expect(bar.className).toContain('min-[860px]:gap-2');

    const title = screen.getByTestId('context-bar-title');
    expect(title.className).toContain('min-w-16');
    expect(title.className).toContain('flex-1');

    const projectTrigger = screen.getByTestId('context-bar-project-trigger');
    expect(projectTrigger.className).toContain('max-w-28');
    expect(projectTrigger.className).toContain('md:max-w-44');
    expect(projectTrigger.getAttribute('aria-label')).toBeTruthy();

    const flowsTrigger = screen.getByTestId('context-bar-flows-trigger');
    expect(flowsTrigger.getAttribute('aria-label')).toBeTruthy();
    const flowsText = flowsTrigger.querySelector('span');
    expect(flowsText?.className).toContain('hidden');
    expect(flowsText?.className).toContain('min-[860px]:inline');

    const agentLibBtn = screen.getByTestId('sidebar-global-agent-library');
    expect(agentLibBtn.getAttribute('aria-label')).toBeTruthy();
    expect(agentLibBtn.getAttribute('title')).toBeTruthy();
    const agentLibText = agentLibBtn.querySelector('span');
    expect(agentLibText?.className).toContain('hidden');
    expect(agentLibText?.className).toContain('min-[860px]:inline');

    expect(screen.getByTestId('nav-item-settings')).toBeTruthy();
    expect(screen.getByTestId('theme-toggle')).toBeTruthy();
  });

  it('AppTopbar restores focus to topbar-more-trigger when closing the More menu with Escape', () => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
      function (this: HTMLElement): DOMRect {
        if (this.tagName === 'NAV') return mockRect(320);
        if (this.getAttribute('data-topbar-measure-item') === 'true') {
          return mockRect(100);
        }
        if (this.getAttribute('data-topbar-measure-more') === 'true') {
          return mockRect(76);
        }
        return mockRect(0);
      },
    );

    render(
      <AppTopbar
        savedFlows={[]}
        activeFlowId="flow_1"
        onSelectFlow={vi.fn()}
      />,
    );

    const moreTrigger = screen.getByTestId('topbar-more-trigger');
    moreTrigger.focus();
    fireEvent.click(moreTrigger);

    const moreMenu = within(screen.getByTestId('topbar-more-menu')).getByRole(
      'menu',
    );
    fireEvent.keyDown(moreMenu, { key: 'ArrowDown' });
    expect(document.activeElement).not.toBe(moreTrigger);

    fireEvent.keyDown(moreMenu, { key: 'Escape' });
    expect(screen.queryByTestId('topbar-more-menu')).toBeNull();
    expect(document.activeElement).toBe(moreTrigger);
  });

  it('AppSidebar isolates collapsed primary nav + NavProjects in a scrollable region (VP-004) and keeps resize handle flush inside edge (VP-011)', () => {
    const view = render(
      <AppSidebar
        savedFlows={[makeFlow('flow_1', 'Deploy check')]}
        activeFlowId="flow_1"
        onSelectFlow={vi.fn()}
      />,
    );

    // Expanded left-side handle sits flush at right-0 (no protruding -right-1).
    const leftHandle = screen.getByTestId('sidebar-resize-handle');
    expect(leftHandle.className).toContain('right-0');
    expect(leftHandle.className).not.toContain('-right-1');

    // Right-side theme mirrors handle flush at left-0 (no protruding -left-1).
    act(() => {
      setActiveThemePack(packWithSlots({ 'nav.side': 'right' }));
    });
    const rightHandle = screen.getByTestId('sidebar-resize-handle');
    expect(rightHandle.className).toContain('left-0');
    expect(rightHandle.className).not.toContain('-left-1');

    // Collapsed mode places primary nav and workspace-project-switcher inside an overflow-y-auto scroll container.
    act(() => {
      useNavigationStore.getState().setSidebarCollapsed(true);
    });
    const collapsedScroll = screen.getByTestId('sidebar-collapsed-scroll');
    expect(collapsedScroll.className).toContain('min-h-0');
    expect(collapsedScroll.className).toContain('flex-1');
    expect(collapsedScroll.className).toContain('overflow-y-auto');
    expect(collapsedScroll.className).toContain('overflow-x-hidden');
    expect(
      within(collapsedScroll).getByTestId('workspace-project-switcher'),
    ).toBeTruthy();
    expect(
      within(collapsedScroll).getByTestId('projects-expand-button'),
    ).toBeTruthy();

    view.unmount();
  });

  it('SettingsPage and Dashboard BigNumbers apply responsive narrow-viewport grid breakpoints (VP-010)', () => {
    const registry = createDefaultPluginRegistry();
    render(<SettingsPage registry={registry} />);

    const layoutGrid = screen.getByTestId('settings-layout-grid');
    expect(layoutGrid.className).toContain('grid-cols-1');
    expect(layoutGrid.className).toContain('md:grid-cols-[13rem_minmax(0,1fr)]');

    const response: DashboardResponse = {
      level: 'all',
      from_day: '2026-12-17',
      to_day: '2026-12-24',
      bucket: 'day',
      tokens: { current: 1000, previous: 500, change_percent: 100 },
      billed_usd: { current: 1.5, previous: 1, change_percent: 50 },
      api_equivalent_usd: { current: 2.0, previous: 1, change_percent: 100 },
      sessions: { current: 4, previous: 2, change_percent: 100 },
      runs: 4,
      tokens_not_reported: 0,
      money: {
        billed_usd: 1.5,
        plan_api_equivalent_usd: 2.0,
        unpriced_runs: 0,
      },
      omitted: [],
      kpis: [],
      chart: [],
      rows: [],
      active_run_count: 0,
    };
    const { container } = render(<BigNumbers response={response} />);
    const dl = container.querySelector('dl');
    expect(dl?.className).toContain('grid-cols-1');
    expect(dl?.className).toContain('sm:grid-cols-2');
    expect(dl?.className).toContain('lg:grid-cols-4');
  });

  it('HomeHero clamps display typography tokens inside narrow containers via @container/hero (VP-017)', () => {
    render(<HomeHero sessions={[]} />);
    const hero = screen.getByTestId('home-hero');
    expect(hero.className).toContain('@container/hero');
    expect(hero.className).toContain('overflow-hidden');
    const heroValue = screen.getByTestId('home-hero-value');
    expect(heroValue.className).toContain('break-words');
    const clampedWrapper = heroValue.closest('[class*="@max-2xl/hero"]');
    expect(clampedWrapper).not.toBeNull();
  });

  it('AgentImportJsonModal uses @prometheon/ui Dialog with scrim, aria-labelledby, and Escape dismissal (VP-007)', () => {
    const onClose = vi.fn();
    render(
      <AgentImportJsonModal
        open
        installedPlugins={[]}
        onCreateAgent={vi.fn()}
        onImported={vi.fn()}
        onClose={onClose}
      />,
    );

    const dialog = screen.getByTestId('agent-import-json-modal');
    expect(dialog.getAttribute('role')).toBe('dialog');
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    expect(dialog.getAttribute('aria-labelledby')).toBeTruthy();
    expect(dialog.closest('[data-part="scrim"]')).not.toBeNull();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
