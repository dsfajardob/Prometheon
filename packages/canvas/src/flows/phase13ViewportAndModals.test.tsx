import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  CompiledThemePack,
  DeliveryRecord,
  FlowGraph,
  Project,
  Session,
  ThemeSlotValues,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type { TakeBackApiClient } from '@prometheon/domain';
import { makeSession as makeTestSession, makeTurn } from '@prometheon/domain/testing';
import {
  clearActiveThemePack,
  setActiveThemePack,
  setLanguagePack,
  setLocale,
} from '@prometheon/ui';
import { FlowCanvas } from '../FlowCanvas';
import { LazyInspectorHost } from '../LazyInspectorHost';
import { createDefaultPluginRegistry } from '../registry';
import { DisableImpactConfirmModal } from './DisableImpactConfirmModal';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowConfirmModal } from './FlowConfirmModal';
import { FlowImportModal } from './FlowImportModal';
import { FlowPaletteHost } from './FlowPaletteHost';
import { FlowRoundsManagerPopover } from './FlowRoundsManagerPopover';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import { NewFlowModal } from './NewFlowModal';
import { NewSessionModal } from '../session/NewSessionModal';
import { PersonalizedTurnDialog } from '../session/PersonalizedTurnDialog';
import { ReplayView } from '../session/ReplayView';
import { ScreenshotGallery } from '../session/ScreenshotGallery';
import { SessionWorkspace } from '../session/SessionWorkspace';
import { TakeBackDeliveryModal } from '../session/TakeBackDeliveryModal';

function packWithSlots(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'test-phase13-vp',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_phase13',
    stylesheet: '',
    runtime: { slots },
  };
}

function makeProject(): Project {
  return {
    id: 'prj_vp13',
    name: 'Viewport Project',
    description: '',
    root_path: '/tmp/vp13',
    asset_output_subdir: 'assets',
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    linked_folders: [],
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
  };
}

function makeSession(overrides?: Partial<Session>): Session {
  return makeTestSession({
    id: 'ses_vp13',
    project_id: 'prj_vp13',
    project_name: 'Viewport Project',
    flow_id: 'tpl_software_factory',
    title: 'Long Session Title That Must Never Crush To Zero Pixels',
    brief: 'Verify viewport containment and formatting.',
    status: 'Running',
    turns: [
      makeTurn({
        id: 'turn_1',
        session_id: 'ses_vp13',
        order_index: 1,
        round: 1,
        title: 'Build Feature',
        status: 'Running',
      }),
    ],
    cards: [],
    ...overrides,
  });
}

function loadStarterFlow(): FlowGraph {
  const graph = findBuiltInFlowGraphTemplate('tpl_software_factory');
  useFlowGraphStore.getState().loadFlow(graph);
  return useFlowGraphStore.getState().toFlowGraph();
}

beforeEach(() => {
  setLanguagePack(null);
  setLocale('en');
  clearActiveThemePack();
  useRunTelemetryStore.getState().reset();
  useAgentRosterStore.setState({
    agents: [...createStarterAgents(1_700_000_000_000)],
    errorMessage: null,
    fieldErrors: {},
  });
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setLanguagePack(null);
  setLocale('en');
  useSessionStore.getState().setTakeBackClient(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('Phase 13 VP-007: Flow & Session modal migration to Dialog / AlertDialog', () => {
  it('renders FlowConfirmModal and DisableImpactConfirmModal as guarded AlertDialogs and localizes checking label', () => {
    const onCancelConfirm = vi.fn<() => void>();
    render(
      <FlowConfirmModal
        isOpen
        action="delete"
        targetKind="flow"
        targetName="Release Pipeline"
        targetId="flw_release"
        onCancel={onCancelConfirm}
        onConfirm={vi.fn()}
      />,
    );

    const confirmModal = screen.getByTestId('flow-confirm-modal');
    expect(confirmModal.getAttribute('role')).toBe('alertdialog');
    expect(confirmModal.getAttribute('aria-modal')).toBe('true');
    expect(confirmModal.getAttribute('data-part')).toBe('dialog');
    expect(confirmModal.closest('[data-protected="guarded"]')).not.toBeNull();

    // Backdrop click does NOT close an alertdialog
    const confirmScrim = confirmModal.closest('[data-part="scrim"]');
    expect(confirmScrim).not.toBeNull();
    if (confirmScrim !== null) {
      fireEvent.click(confirmScrim);
    }
    expect(onCancelConfirm).not.toHaveBeenCalled();

    // Escape closes alertdialog
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCancelConfirm).toHaveBeenCalledTimes(1);

    cleanup();

    const onCancelImpact = vi.fn<() => void>();
    render(
      <DisableImpactConfirmModal
        open
        mode="disable_node"
        targetLabel="Builder"
        effects={[]}
        loading
        onConfirm={vi.fn()}
        onCancel={onCancelImpact}
      />,
    );

    const impactModal = screen.getByTestId('disable-impact-confirm-modal');
    expect(impactModal.getAttribute('role')).toBe('alertdialog');
    expect(impactModal.getAttribute('aria-modal')).toBe('true');
    expect(impactModal.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(screen.getByTestId('disable-impact-confirm-button').textContent).toBe('Checking...');

    act(() => {
      setLanguagePack({
        language: 'es',
        name: 'Español',
        messages_hash: 'h_es_vp13',
        messages: { 'flowGraph.validation.checking': 'Comprobando...' },
      });
      setLocale('es');
    });
    expect(screen.getByTestId('disable-impact-confirm-button').textContent).toBe('Comprobando...');
    act(() => {
      setLanguagePack(null);
      setLocale('en');
    });

    const impactScrim = impactModal.closest('[data-part="scrim"]');
    if (impactScrim !== null) {
      fireEvent.click(impactScrim);
    }
    expect(onCancelImpact).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCancelImpact).toHaveBeenCalledTimes(1);
  });

  it('renders migrated Flow & Session standard modals on @prometheon/ui Dialog with scrim dismissal, Escape, and min-h-0 scroll bodies', () => {
    const graph = loadStarterFlow();
    const project = makeProject();

    const onCloseConfig = vi.fn<() => void>();
    render(<FlowConfigModal isOpen graph={graph} onClose={onCloseConfig} />);
    const configModal = screen.getByTestId('flow-config-json-modal');
    expect(configModal.getAttribute('role')).toBe('dialog');
    expect(configModal.getAttribute('aria-modal')).toBe('true');
    expect(configModal.getAttribute('data-part')).toBe('dialog');
    const configScrim = configModal.closest('[data-part="scrim"]');
    expect(configScrim).not.toBeNull();
    if (configScrim !== null) fireEvent.click(configScrim);
    expect(onCloseConfig).toHaveBeenCalledTimes(1);
    cleanup();

    const onCloseImport = vi.fn<() => void>();
    render(<FlowImportModal isOpen onClose={onCloseImport} />);
    const importModal = screen.getByTestId('flow-import-json-modal');
    expect(importModal.getAttribute('role')).toBe('dialog');
    expect(importModal.closest('[data-part="scrim"]')).not.toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCloseImport).toHaveBeenCalledTimes(1);
    cleanup();

    const onCloseRounds = vi.fn<() => void>();
    render(<FlowRoundsManagerPopover isOpen onClose={onCloseRounds} />);
    const roundsModal = screen.getByTestId('flow-rounds-manager-popover');
    expect(roundsModal.getAttribute('role')).toBe('dialog');
    expect(roundsModal.querySelector('.min-h-0.flex-1.overflow-y-auto')).not.toBeNull();
    const roundsScrim = roundsModal.closest('[data-part="scrim"]');
    if (roundsScrim !== null) fireEvent.click(roundsScrim);
    expect(onCloseRounds).toHaveBeenCalledTimes(1);
    cleanup();

    const onCloseNewFlow = vi.fn<() => void>();
    render(
      <NewFlowModal
        isOpen
        templates={[]}
        onClose={onCloseNewFlow}
        onCreateBlankFlow={vi.fn()}
        onTemplateInstantiated={vi.fn()}
      />,
    );
    const newFlowModal = screen.getByTestId('new-flow-modal');
    expect(newFlowModal.getAttribute('role')).toBe('dialog');
    expect(newFlowModal.closest('[data-part="scrim"]')).not.toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCloseNewFlow).toHaveBeenCalledTimes(1);
    cleanup();

    const onCloseNewSession = vi.fn<() => void>();
    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={[]}
        flows={[]}
        onClose={onCloseNewSession}
        onCreated={vi.fn()}
      />,
    );
    const newSessionModal = screen.getByTestId('new-session-modal');
    expect(newSessionModal.getAttribute('role')).toBe('dialog');
    expect(newSessionModal.querySelector('.min-h-0.flex-1.space-y-6.overflow-y-auto')).not.toBeNull();
    expect(newSessionModal.querySelector('[data-testid="new-session-more-options"][aria-expanded="false"]')).not.toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCloseNewSession).toHaveBeenCalledTimes(1);
    cleanup();

    const onCloseTurnDialog = vi.fn<() => void>();
    render(
      <PersonalizedTurnDialog
        isOpen
        mode="create"
        defaultRound={1}
        agents={[]}
        onClose={onCloseTurnDialog}
        onCreateTurn={vi.fn()}
      />,
    );
    const turnDialog = screen.getByTestId('personalized-turn-dialog');
    expect(turnDialog.getAttribute('role')).toBe('dialog');
    expect(turnDialog.querySelector('.min-h-0.flex-1.space-y-5.overflow-y-auto')).not.toBeNull();
    expect(turnDialog.querySelector('.grid.grid-cols-1.gap-3.sm\\:grid-cols-3')).not.toBeNull();
    const turnScrim = turnDialog.closest('[data-part="scrim"]');
    if (turnScrim !== null) fireEvent.click(turnScrim);
    expect(onCloseTurnDialog).toHaveBeenCalledTimes(1);
  });
});

describe('Phase 13 VP-008 & VP-012: FlowCanvas parts/MiniMap, Timeline fade, Floating Palette, Inspector tablist', () => {
  it('attaches data-part="graph-controls" and data-part="minimap" and hides MiniMap on narrow canvas containers', () => {
    loadStarterFlow();
    const registry = createDefaultPluginRegistry();
    const { container } = render(<FlowCanvas registry={registry} edgeMode="Forward" />);

    const controls = container.querySelector('.react-flow__controls');
    expect(controls?.getAttribute('data-part')).toBe('graph-controls');

    const minimap = container.querySelector('.react-flow__minimap');
    expect(minimap?.getAttribute('data-part')).toBe('minimap');
    expect(minimap?.className).toContain('@max-3xl/canvas:hidden');
  });

  it('scopes timeline edge fades inside the horizontal scroll-track wrapper so right-aligned pills are never clipped', () => {
    loadStarterFlow();
    render(
      <FlowUpperTimelineHeader
        activeTurnFilter={null}
        onSelectTurn={vi.fn()}
        onToggleValidationPanel={vi.fn()}
      />,
    );

    const header = screen.getByTestId('flow-upper-timeline');
    const scroller = header.querySelector('.overflow-x-auto');
    expect(scroller).not.toBeNull();
    const scrollWrapper = scroller?.parentElement;
    expect(scrollWrapper?.className).toContain('relative');
    expect(scrollWrapper?.className).toContain('min-w-0');
    expect(scrollWrapper?.className).toContain('flex-1');

    // Validation pill sits in its own sibling group outside the scroll wrapper
    const validationPill = screen.getByTestId('flow-validation-status-pill');
    expect(scrollWrapper?.contains(validationPill)).toBe(false);
  });

  it('auto-collapses floating palettes below 900px while remaining manually toggleable', () => {
    setActiveThemePack(packWithSlots({ 'palette.model': 'floating', 'palette.side': 'left' }));
    const onEffectiveCollapsedChange = vi.fn<(collapsed: boolean) => void>();

    let resizeCallback: ResizeObserverCallback | null = null;
    class MockResizeObserver implements ResizeObserver {
      constructor(cb: ResizeObserverCallback) {
        resizeCallback = cb;
      }
      observe(): void { /* noop */ }
      unobserve(): void { /* noop */ }
      disconnect(): void { /* noop */ }
    }
    vi.stubGlobal('ResizeObserver', MockResizeObserver);

    const { container } = render(
      <div className="relative h-[560px] w-[676px]">
        <FlowPaletteHost
          rosterAgents={[]}
          onAddNodeKind={vi.fn()}
          onAddAgent={vi.fn()}
          collapsed={false}
          onToggleCollapse={vi.fn()}
          onEffectiveCollapsedChange={onEffectiveCollapsedChange}
        />
      </div>,
    );

    const wrapper = container.firstElementChild;
    expect(wrapper).not.toBeNull();
    if (wrapper === null) {
      return;
    }
    act(() => {
      resizeCallback?.(
        [
          {
            target: wrapper,
            contentRect: {
              width: 676,
              height: 560,
              top: 0,
              left: 0,
              bottom: 560,
              right: 676,
              x: 0,
              y: 0,
              toJSON: () => ({}),
            },
            borderBoxSize: [],
            contentBoxSize: [],
            devicePixelContentBoxSize: [],
          },
        ],
        new MockResizeObserver(() => undefined),
      );
    });

    // Auto-collapsed at 676px (< 900px)
    const toggleBtn = screen.getByTestId('flow-toggle-palette-sidebar');
    expect(toggleBtn.getAttribute('aria-expanded')).toBe('false');
    expect(toggleBtn.getAttribute('data-palette-auto-collapsed')).toBe('true');
    expect(screen.queryByTestId('flow-palette-floating-nodes')).toBeNull();
    expect(onEffectiveCollapsedChange).toHaveBeenLastCalledWith(true);

    // User can still manually expand while narrow
    fireEvent.click(toggleBtn);
    expect(screen.getByTestId('flow-palette-floating-nodes')).toBeTruthy();
    expect(screen.getByTestId('flow-palette-floating-agents')).toBeTruthy();
    expect(onEffectiveCollapsedChange).toHaveBeenLastCalledWith(false);

    // And manually collapse again
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.queryByTestId('flow-palette-floating-nodes')).toBeNull();
    expect(onEffectiveCollapsedChange).toHaveBeenLastCalledWith(true);
  });

  it('walks past display:contents wrappers for ResizeObserver and auto-collapses floating palettes on window resize', () => {
    setActiveThemePack(packWithSlots({ 'palette.model': 'floating', 'palette.side': 'left' }));
    const onEffectiveCollapsedChange = vi.fn<(collapsed: boolean) => void>();

    const originalInnerWidth = window.innerWidth;
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });

    const observedTargets: Element[] = [];
    let disconnected = false;
    class TrackingResizeObserver implements ResizeObserver {
      observe(target: Element): void {
        observedTargets.push(target);
      }
      unobserve(): void { /* noop */ }
      disconnect(): void {
        disconnected = true;
      }
    }
    vi.stubGlobal('ResizeObserver', TrackingResizeObserver);

    try {
      const { unmount } = render(
        <div data-testid="floating-layout-ancestor" className="relative flex min-h-0 min-w-0 flex-1 overflow-hidden">
          <div data-testid="floating-contents-wrapper" className="contents" style={{ display: 'contents' }}>
            <FlowPaletteHost
              rosterAgents={[]}
              onAddNodeKind={vi.fn()}
              onAddAgent={vi.fn()}
              collapsed={false}
              onToggleCollapse={vi.fn()}
              onEffectiveCollapsedChange={onEffectiveCollapsedChange}
            />
          </div>
        </div>,
      );

      // Must observe the real layout ancestor, never the display:contents wrapper
      const layoutAncestor = screen.getByTestId('floating-layout-ancestor');
      const contentsWrapper = screen.getByTestId('floating-contents-wrapper');
      expect(observedTargets).toContain(layoutAncestor);
      expect(observedTargets).not.toContain(contentsWrapper);

      // Starts expanded at 1440px
      expect(screen.getByTestId('flow-palette-floating-nodes')).toBeTruthy();

      // Resizing window down to 676px triggers the window resize listener and auto-collapses
      Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 676 });
      act(() => {
        window.dispatchEvent(new Event('resize'));
      });

      const toggleBtn = screen.getByTestId('flow-toggle-palette-sidebar');
      expect(toggleBtn.getAttribute('aria-expanded')).toBe('false');
      expect(toggleBtn.getAttribute('data-palette-auto-collapsed')).toBe('true');
      expect(screen.queryByTestId('flow-palette-floating-nodes')).toBeNull();
      expect(onEffectiveCollapsedChange).toHaveBeenLastCalledWith(true);

      // Widening back to 1440px re-expands
      Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
      act(() => {
        window.dispatchEvent(new Event('resize'));
      });
      expect(screen.getByTestId('flow-palette-floating-nodes')).toBeTruthy();
      expect(onEffectiveCollapsedChange).toHaveBeenLastCalledWith(false);

      unmount();
      expect(disconnected).toBe(true);
    } finally {
      Object.defineProperty(window, 'innerWidth', {
        configurable: true,
        writable: true,
        value: originalInnerWidth,
      });
    }
  });

  it('supports ArrowLeft/ArrowRight/Home/End roving focus and focus-visible rings on LazyInspectorHost mode tabs with relaxed drawer floor', () => {
    const graph = loadStarterFlow();
    const backendNode = graph.nodes.find((node) => node.id === 'agent-backend-dev');
    expect(backendNode).toBeDefined();
    if (backendNode === undefined) return;

    const registry = createDefaultPluginRegistry();
    render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );

    const host = screen.getByTestId('lazy-inspector-host');
    expect(host.className).toContain('max-w-[min(calc(100vw-2rem),max(46vw,22rem))]');

    const tablist = screen.getByRole('tablist');
    const inspectTab = screen.getByTestId('inspector-host-tab-inspect');
    const replaceTab = screen.getByTestId('inspector-host-tab-replace');

    expect(inspectTab.getAttribute('tabindex')).toBe('0');
    expect(replaceTab.getAttribute('tabindex')).toBe('-1');
    expect(inspectTab.className).toContain('focus-visible:ring-2');
    expect(replaceTab.className).toContain('focus-visible:ring-2');

    // ArrowRight cycles to next tab (config or replace) and moves focus
    inspectTab.focus();
    fireEvent.keyDown(tablist, { key: 'ArrowRight' });
    const configTab = screen.queryByTestId('inspector-host-tab-config');
    if (configTab !== null) {
      expect(configTab.getAttribute('aria-selected')).toBe('true');
      expect(configTab.getAttribute('tabindex')).toBe('0');
      expect(document.activeElement).toBe(configTab);
      fireEvent.keyDown(tablist, { key: 'End' });
    }
    expect(replaceTab.getAttribute('aria-selected')).toBe('true');
    expect(replaceTab.getAttribute('tabindex')).toBe('0');
    expect(document.activeElement).toBe(replaceTab);

    // Home returns to first tab (inspect)
    fireEvent.keyDown(tablist, { key: 'Home' });
    expect(inspectTab.getAttribute('aria-selected')).toBe('true');
    expect(inspectTab.getAttribute('tabindex')).toBe('0');
    expect(document.activeElement).toBe(inspectTab);

    // ArrowLeft wraps to last tab (replace)
    fireEvent.keyDown(tablist, { key: 'ArrowLeft' });
    expect(replaceTab.getAttribute('aria-selected')).toBe('true');
    expect(document.activeElement).toBe(replaceTab);
  });
});

describe('Phase 13 VP-009, VP-010, VP-015 & VP-018: Session header/board containment, responsive grids, and Intl formatting', () => {
  it('enforces title readability floor, min-w-0 containment, and Intl.DateTimeFormat locale formatting in SessionWorkspace and TakeBackDeliveryModal', async () => {
    const fixedUtcMs = Date.UTC(2026, 4, 15, 14, 30);
    const session = makeSession({
      trigger_attribution: {
        trigger_id: 'trg_1',
        trigger_name: 'Nightly',
        fired_at_utc_ms: fixedUtcMs,
        idempotency_key: 'idem_1',
      },
    });
    setLanguagePack({
      language: 'es',
      name: 'Español',
      messages_hash: 'h_es_vp13',
      messages: {},
    });
    setLocale('es');
    const expectedEs = new Intl.DateTimeFormat('es', {
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(fixedUtcMs);

    render(
      <SessionWorkspace
        session={session}
        agents={[]}
        activeTab="board"
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );

    const workspace = screen.getByTestId('session-workspace');
    expect(workspace.className).toContain('min-w-0');
    const viewRegion = screen.getByTestId('session-view-region');
    expect(viewRegion.className).toContain('min-w-0');
    expect(viewRegion.className).toContain('min-h-0');

    const title = screen.getByTestId('session-title');
    expect(title.parentElement?.className).toContain('min-w-[min(100%,8rem)]');
    expect(screen.getByTestId('session-trigger-attribution').textContent).toContain(expectedEs);

    cleanup();

    const delivery: DeliveryRecord = {
      delivery_id: 'del_1',
      repo: '/tmp/vp13',
      target_branch: 'main',
      previous_head: '1111111',
      delivered_head: '2222222',
      delivered_at_utc_ms: fixedUtcMs,
      folder_id: null,
      cards: ['crd_1'],
      taken_back: null,
    };
    const takeBackClient: TakeBackApiClient = {
      listDeliveries: vi.fn<TakeBackApiClient['listDeliveries']>().mockResolvedValue([delivery]),
      previewTakeBack: vi.fn<TakeBackApiClient['previewTakeBack']>(),
      takeBack: vi.fn<TakeBackApiClient['takeBack']>(),
      requeueTakenBack: vi.fn<TakeBackApiClient['requeueTakenBack']>(),
    };
    useSessionStore.getState().setTakeBackClient(takeBackClient);

    render(
      <TakeBackDeliveryModal
        session={session}
        folders={[]}
        documentsOfRecord={false}
        onClose={vi.fn()}
        onTakenBack={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('take-back-dialog').textContent).toContain(expectedEs);
    });
  });

  it('uses responsive grid classes in ReplayView and ScreenshotGallery', () => {
    const session = makeSession();
    const { container: replayContainer } = render(
      <ReplayView
        session={session}
        agents={[]}
        flows={[]}
        visibleViewIds={['board', 'replay']}
        selectedTurnId={null}
        onSelectTurn={vi.fn()}
        onOpenView={vi.fn()}
        onAddTurn={vi.fn()}
      />,
    );
    expect(replayContainer.querySelector('.grid.grid-cols-1.gap-5.lg\\:grid-cols-12')).not.toBeNull();

    const { container: galleryContainer } = render(
      <ScreenshotGallery
        images={[{ artifact_id: 'art_1', name: 'home.png', mime: 'image/png', relative_path: 'home.png' }]}
        contentUrl={(id) => `/blob/${id}`}
        testIdPrefix="shot"
      />,
    );
    expect(galleryContainer.querySelector('ul.grid.grid-cols-1.gap-2.sm\\:grid-cols-2.md\\:grid-cols-3')).not.toBeNull();
  });
});
