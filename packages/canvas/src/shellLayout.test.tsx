import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { THEME_PROTECTED_FILES } from '@prometheon/contracts';
import type {
  CompiledThemePack,
  FlowNode,
  FlowSummary,
  ThemeSlotValues,
} from '@prometheon/contracts';
import {
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogHeader,
  AlertDialogTitle,
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DrawerShell,
  Icon,
  Protected,
  Toaster,
  clearActiveThemePack,
  clearToasts,
  setActiveThemePack,
  toast,
  useIconContext,
} from '@prometheon/ui';
import { AppSidebar } from './AppSidebar';
import { LazyInspectorHost } from './LazyInspectorHost';
import { DedicatedFlowGraphView } from './flows/DedicatedFlowGraphView';
import { FlowGraphPaletteSidebar } from './flows/FlowGraphPaletteSidebar';
import { createDefaultPluginRegistry } from './registry';
import { ShellLayout } from './shell/ShellLayout';
import { NavStopAlert, NavStopButton } from './shell/nav/NavFooterActions';
import type { StopEverything } from './shell/nav/useStopEverything';

function packWithSlots(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'test-shell',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_shell_1',
    stylesheet: '',
    runtime: { slots },
  };
}

function makeFlow(id: string, name: string): FlowSummary {
  return {
    id,
    name,
    description: '',
    node_count: 2,
    edge_count: 1,
    updated_at_ms: 1,
  };
}

function makeAgentNode(id: string): FlowNode {
  return {
    id,
    label: 'Writer',
    kind: {
      Agent: {
        agent_id: 'agent_writer',
        output_globs: [],
      },
    },
    position: { x: 120, y: 120 },
    inputs: [{ id: 'in', label: 'In', data_type: 'Text', required: false, is_loop_feedback: false }],
    outputs: [{ id: 'out', label: 'Out', data_type: 'Text', required: false, is_loop_feedback: false }],
  };
}

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
  clearToasts();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  act(() => {
    clearToasts();
  });
});

describe('ShellLayout regions and mirror slots', () => {
  it('renders all named regions and places nav and inspector by sidebar slots', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    render(
      <ShellLayout
        mainId="prometheon-main"
        mainLive="online"
        skipLink={<a href="#prometheon-main">Skip</a>}
        top={<div data-testid="r-top">Top</div>}
        nav={<div data-testid="r-nav">Nav</div>}
        main={<div data-testid="r-main">Main</div>}
        inspector={<div data-testid="r-inspector">Inspector</div>}
        footer={<div data-testid="r-footer">Footer</div>}
        floatBottom={<div data-testid="r-float">Dock</div>}
        overlays={<div data-testid="r-overlays">Overlays</div>}
      />,
    );

    const root = screen.getByTestId('flow-workbench');
    expect(root.getAttribute('data-nav-side')).toBe('left');
    expect(root.getAttribute('data-inspector-side')).toBe('right');

    const top = screen.getByTestId('r-top').parentElement;
    const nav = screen.getByTestId('r-nav').parentElement;
    const main = screen.getByRole('main');
    const inspector = screen.getByTestId('r-inspector').parentElement;
    const footer = screen.getByTestId('r-footer').parentElement;
    const floatBottom = screen.getByTestId('r-float').parentElement;

    expect(top?.getAttribute('data-shell-region')).toBe('top');
    expect(nav?.getAttribute('data-shell-region')).toBe('nav');
    expect(nav?.getAttribute('data-side')).toBe('left');
    expect(nav?.className).toContain('order-1');
    expect(main.getAttribute('data-shell-region')).toBe('main');
    expect(main.getAttribute('data-live')).toBe('online');
    expect(main.className).toContain('order-3');
    expect(inspector?.getAttribute('data-shell-region')).toBe('inspector');
    expect(inspector?.getAttribute('data-side')).toBe('right');
    expect(inspector?.className).toContain('order-4');
    expect(footer?.getAttribute('data-shell-region')).toBe('footer');
    expect(floatBottom?.getAttribute('data-shell-region')).toBe('float-bottom');
    expect(screen.getByTestId('r-overlays')).toBeTruthy();
  });

  it('mirrors nav and inspector without unmounting stateful children when slots flip', () => {
    function CounterNav(): ReactElement {
      const [count, setCount] = useState(0);
      return (
        <button type="button" data-testid="nav-counter" onClick={(): void => { setCount((c) => c + 1); }}>
          {String(count)}
        </button>
      );
    }

    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    render(
      <ShellLayout
        nav={<CounterNav />}
        main={<div>Main</div>}
        inspector={<div data-testid="r-inspector">Inspector</div>}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-counter'));
    expect(screen.getByTestId('nav-counter').textContent).toBe('1');

    act(() => {
      setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar', 'nav.side': 'right', 'inspector.side': 'left' }));
    });

    const root = screen.getByTestId('flow-workbench');
    expect(root.getAttribute('data-nav-side')).toBe('right');
    expect(root.getAttribute('data-inspector-side')).toBe('left');
    // Child component kept its state across the slot change.
    expect(screen.getByTestId('nav-counter').textContent).toBe('1');
    const navRegion = screen.getByTestId('nav-counter').parentElement;
    const inspectorRegion = screen.getByTestId('r-inspector').parentElement;
    expect(navRegion?.className).toContain('order-5');
    expect(inspectorRegion?.className).toContain('order-2');
  });

  it('provides nav icon context to top, nav and floatBottom regions while main stays default', () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    function Probe(props: { readonly id: string }): ReactElement {
      return <span data-testid={props.id}>{useIconContext()}</span>;
    }

    render(
      <ShellLayout
        top={<Probe id="ctx-top" />}
        nav={<Probe id="ctx-nav" />}
        main={
          <>
            <Probe id="ctx-main" />
            <Icon name="home" data-testid="main-icon" />
          </>
        }
        floatBottom={<Probe id="ctx-float" />}
      />,
    );

    expect(screen.getByTestId('ctx-top').textContent).toBe('nav');
    expect(screen.getByTestId('ctx-nav').textContent).toBe('nav');
    expect(screen.getByTestId('ctx-float').textContent).toBe('nav');
    expect(screen.getByTestId('ctx-main').textContent).toBe('default');
  });
});

describe('AppSidebar nav.side mirroring, shell parts and guarded stop', () => {
  it('tags nav, nav-header and resize-handle and mirrors border, handle, resize and collapse on right side', () => {
    const flows = [makeFlow('flow_alpha', 'Alpha flow')];
    render(
      <AppSidebar
        savedFlows={flows}
        activeFlowId="flow_alpha"
        onSelectFlow={vi.fn()}
      />,
    );

    const aside = screen.getByTestId('app-sidebar');
    expect(aside.getAttribute('data-part')).toBe('nav');
    expect(aside.getAttribute('data-variant')).toBe('sidebar');
    expect(aside.getAttribute('data-side')).toBe('left');
    expect(aside.className).toContain('border-r');
    expect(aside.querySelector('[data-part="nav-header"]')).not.toBeNull();
    // Capture testids stay intact.
    expect(screen.getByTestId('nav-item-settings')).toBeTruthy();
    expect(screen.getByTestId('sidebar-flow-flow_alpha')).toBeTruthy();

    const handle = screen.getByTestId('sidebar-resize-handle');
    expect(handle.getAttribute('data-part')).toBe('resize-handle');
    expect(handle.getAttribute('data-variant')).toBe('vertical');
    expect(handle.className).toContain('right-0');
    expect(handle.className).not.toContain('-right-1');
    expect(handle.getAttribute('data-state')).toBeNull();

    // Dragging sets data-state="dragging" and clears it on pointer up.
    fireEvent.pointerDown(handle, { clientX: 240, pointerId: 1 });
    expect(handle.getAttribute('data-state')).toBe('dragging');
    fireEvent.pointerUp(handle, { clientX: 240, pointerId: 1 });
    expect(handle.getAttribute('data-state')).toBeNull();

    // Flip to right side.
    act(() => {
      setActiveThemePack(packWithSlots({ 'nav.side': 'right' }));
    });

    expect(aside.getAttribute('data-side')).toBe('right');
    expect(aside.className).toContain('border-l');
    expect(aside.className).not.toContain('border-r');
    expect(handle.className).toContain('left-0');
    expect(handle.className).not.toContain('-left-1');
    expect(aside.querySelector('[data-part="nav-header"]')?.className).toContain('flex-row-reverse');
    expect(screen.getByTestId('sidebar-toggle').querySelector('svg')?.getAttribute('class')).toContain('-scale-x-100');

    // On the right side, ArrowLeft widens and ArrowRight narrows; dragging left widens.
    const startWidth = Number(handle.getAttribute('aria-valuenow'));
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(Number(handle.getAttribute('aria-valuenow'))).toBe(startWidth + 16);
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(Number(handle.getAttribute('aria-valuenow'))).toBe(startWidth);

    fireEvent.pointerDown(handle, { clientX: 1200, pointerId: 2 });
    fireEvent.pointerMove(handle, { clientX: 1160, pointerId: 2 });
    fireEvent.pointerUp(handle, { clientX: 1160, pointerId: 2 });
    // Collapsing on the right side keeps border-l and mirrors the expand icon too.
    fireEvent.click(screen.getByTestId('sidebar-toggle'));
    expect(aside.getAttribute('data-collapsed')).toBe('true');
    expect(aside.className).toContain('border-l');
    expect(screen.getByTestId('sidebar-toggle').querySelector('svg')?.getAttribute('class')).toContain('-scale-x-100');
  });

  it('wraps NavStopButton and NavStopAlert in guarded Protected on every render path (CONTRACT-04)', () => {
    expect(THEME_PROTECTED_FILES['packages/canvas/src/shell/nav/NavFooterActions.tsx']).toBe('guarded');

    const cases: readonly { readonly compact: boolean; readonly stop: StopEverything }[] = [
      { compact: false, stop: { stopping: false, error: null, hint: 'Ctrl+Shift+X', stop: vi.fn() } },
      { compact: true, stop: { stopping: false, error: 'Daemon down', hint: 'Daemon down', stop: vi.fn() } },
      { compact: false, stop: { stopping: true, error: null, hint: 'Stopping', stop: vi.fn() } },
      { compact: false, stop: { stopping: false, error: 'Failed', hint: 'Failed', stop: vi.fn() } },
    ];

    for (const c of cases) {
      cleanup();
      render(
        <>
          <NavStopAlert orientation="vertical" compact={c.compact} stop={c.stop} />
          <NavStopButton orientation="vertical" compact={c.compact} stop={c.stop} />
        </>,
      );
      const alert = screen.getByTestId('sidebar-stop-everything-error');
      const stopBtn = screen.getByTestId('sidebar-stop-everything');
      expect(alert.getAttribute('data-protected')).toBe('guarded');
      expect(stopBtn.closest('[data-protected="guarded"]')).not.toBeNull();
    }
  });
});

describe('DrawerShell and LazyInspectorHost follow inspector.side', () => {
  it('mirrors border, resize handle side and drag direction on DrawerShell', () => {
    render(
      <DrawerShell title="Details" testId="test-drawer" defaultWidth={400} minWidth={300} maxWidth={600} onClose={vi.fn()}>
        Body
      </DrawerShell>,
    );

    const drawer = screen.getByTestId('test-drawer');
    const handle = screen.getByTestId('drawer-resize-handle');
    expect(drawer.getAttribute('data-side')).toBe('right');
    expect(drawer.className).toContain('border-l');
    expect(handle.getAttribute('data-part')).toBe('resize-handle');
    expect(handle.className).toContain('-left-1');

    // Right-docked: dragging left widens.
    fireEvent.mouseDown(handle, { clientX: 1000 });
    expect(handle.getAttribute('data-state')).toBe('dragging');
    fireEvent.mouseMove(window, { clientX: 960 });
    fireEvent.mouseUp(window);
    expect(handle.getAttribute('data-state')).toBeNull();
    expect(drawer.style.width).toBe('440px');

    act(() => {
      setActiveThemePack(packWithSlots({ 'inspector.side': 'left' }));
    });

    expect(drawer.getAttribute('data-side')).toBe('left');
    expect(drawer.className).toContain('border-r');
    expect(handle.className).toContain('-right-1');

    // Left-docked: dragging right widens.
    fireEvent.mouseDown(handle, { clientX: 440 });
    fireEvent.mouseMove(window, { clientX: 490 });
    fireEvent.mouseUp(window);
    expect(drawer.style.width).toBe('490px');
  });

  it('honours an explicit side prop on DrawerShell over the inspector.side slot', () => {
    setActiveThemePack(packWithSlots({ 'inspector.side': 'left' }));
    render(
      <DrawerShell title="Pinned" testId="pinned-drawer" side="right" onClose={vi.fn()}>
        Pinned
      </DrawerShell>,
    );
    const drawer = screen.getByTestId('pinned-drawer');
    expect(drawer.getAttribute('data-side')).toBe('right');
    expect(drawer.className).toContain('border-l');
  });

  it('mirrors LazyInspectorHost mode bar border with inspector.side', () => {
    const registry = createDefaultPluginRegistry();
    const node = makeAgentNode('node_writer');
    render(
      <LazyInspectorHost
        node={node}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:0"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
        invocationsClient={null}
      />,
    );

    const host = screen.getByTestId('lazy-inspector-host');
    const bar = screen.getByTestId('inspector-host-mode-bar');
    expect(host.getAttribute('data-side')).toBe('right');
    expect(bar.className).toContain('border-l');

    act(() => {
      setActiveThemePack(packWithSlots({ 'inspector.side': 'left' }));
    });

    expect(host.getAttribute('data-side')).toBe('left');
    expect(bar.className).toContain('border-r');
  });
});

describe('Flow editor palette.side and inspector.side slots', () => {
  it('tags FlowGraphPaletteSidebar as panel and mirrors side and border', () => {
    render(
      <FlowGraphPaletteSidebar
        rosterAgents={[]}
        onAddNodeKind={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );

    const palette = screen.getByTestId('flow-graph-palette-sidebar');
    expect(palette.getAttribute('data-part')).toBe('panel');
    expect(palette.getAttribute('data-side')).toBe('left');
    expect(palette.className).toContain('order-1');
    expect(palette.className).toContain('border-r');

    act(() => {
      setActiveThemePack(packWithSlots({ 'palette.side': 'right' }));
    });

    expect(palette.getAttribute('data-side')).toBe('right');
    expect(palette.className).toContain('order-5');
    expect(palette.className).toContain('border-l');
  });

  it('mirrors palette toggle and under-1280px inspector overlay in DedicatedFlowGraphView', () => {
    const registry = createDefaultPluginRegistry();
    const node = makeAgentNode('node_insp');
    useFlowGraphStore.setState({
      flowId: 'flow_test',
      name: 'Test flow',
      description: '',
      nodes: [node],
      edges: [],
    });

    render(
      <DedicatedFlowGraphView
        registry={registry}
        apiBaseUrl="http://127.0.0.1:0"
        handoversClient={{ listFlowUsages: vi.fn(async () => []) }}
        rosterAgents={[]}
        savedFlows={[]}
        edgeMode="Forward"
        edgeInteraction="OutputHandoff"
        activeTurnFilter={null}
        hideTalkLines={false}
        isSaving={false}
        isStartingRun={false}
        isCancellingRun={false}
        selectedNode={node}
        bannerTitle=""
        bannerMessages={[]}
        canDismissBanner={false}
        onBackToFlows={vi.fn()}
        onChangeEdgeMode={vi.fn()}
        onChangeEdgeInteraction={vi.fn()}
        onChangeTurnFilter={vi.fn()}
        onToggleHideTalkLines={vi.fn()}
        onRefreshSavedFlows={vi.fn()}
        onSave={vi.fn()}
        onRun={vi.fn()}
        onCancel={vi.fn()}
        onBrowseDirectory={vi.fn()}
        onCheckDirectory={vi.fn()}
        onCreateDirectory={vi.fn()}
        onCloseInspector={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
        onDismissBanner={vi.fn()}
        invocationsClient={null}
      />,
    );

    const toggle = screen.getByTestId('flow-toggle-palette-sidebar');
    const inspectorWrap = screen.getByTestId('lazy-inspector-host').parentElement;
    expect(toggle.className).toContain('left-0');
    expect(toggle.className).toContain('rounded-r-md');
    expect(inspectorWrap?.getAttribute('data-inspector-side')).toBe('right');
    expect(inspectorWrap?.className).toContain('max-xl:right-0');
    expect(inspectorWrap?.className).toContain('xl:order-4');

    act(() => {
      setActiveThemePack(packWithSlots({ 'palette.side': 'right', 'inspector.side': 'left' }));
    });

    expect(toggle.className).toContain('right-0');
    expect(toggle.className).toContain('rounded-l-md');
    expect(inspectorWrap?.getAttribute('data-inspector-side')).toBe('left');
    expect(inspectorWrap?.className).toContain('max-xl:left-0');
    expect(inspectorWrap?.className).toContain('xl:order-2');
  });
});

describe('Toaster toast.corner and Dialog dialog.placement slots', () => {
  it.each([
    ['bottom-right', ['bottom-4', 'right-4']],
    ['bottom-left', ['bottom-4', 'left-4']],
    ['top-right', ['top-4', 'right-4']],
    ['top-left', ['top-4', 'left-4']],
    ['bottom-center', ['bottom-4', 'left-1/2', '-translate-x-1/2']],
  ] as const)('places Toaster at %s', (corner, expectedClasses) => {
    setActiveThemePack(packWithSlots({ 'toast.corner': corner }));
    render(<Toaster />);
    act(() => {
      toast.info('Saved', { durationMs: 0 });
    });
    const el = screen.getByTestId('prometheon-toaster');
    expect(el.getAttribute('data-corner')).toBe(corner);
    for (const cls of expectedClasses) expect(el.className).toContain(cls);
  });

  it('offsets bottom-center Toaster above dock clearance when nav.model is dock', () => {
    setActiveThemePack(packWithSlots({ 'toast.corner': 'bottom-center', 'nav.model': 'dock' }));
    render(<Toaster />);
    act(() => {
      toast.info('Docked notice', { durationMs: 0 });
    });
    const el = screen.getByTestId('prometheon-toaster');
    expect(el.style.bottom).toBe('calc(var(--dock-clearance) + 1rem)');
  });

  it('places normal Dialog at top when dialog.placement is top, but keeps guarded AlertDialog and locked Dialog centered', () => {
    setActiveThemePack(packWithSlots({ 'dialog.placement': 'top' }));
    render(
      <>
        <Dialog open onOpenChange={vi.fn()}>
          <DialogContent testId="plain-dialog">
            <DialogHeader><DialogTitle>Plain</DialogTitle></DialogHeader>
          </DialogContent>
        </Dialog>
        <AlertDialog open onOpenChange={vi.fn()}>
          <AlertDialogContent testId="guarded-alert">
            <AlertDialogHeader><AlertDialogTitle>Delete?</AlertDialogTitle></AlertDialogHeader>
          </AlertDialogContent>
        </AlertDialog>
        <Protected level="locked" as="div">
          <Dialog open onOpenChange={vi.fn()}>
            <DialogContent testId="locked-dialog">
              <DialogHeader><DialogTitle>Notice</DialogTitle></DialogHeader>
            </DialogContent>
          </Dialog>
        </Protected>
      </>,
    );

    const plain = screen.getByTestId('plain-dialog');
    expect(plain.getAttribute('data-placement')).toBe('top');
    expect(plain.parentElement?.className).toContain('items-start');
    expect(plain.parentElement?.className).toContain('pt-16');

    const guarded = screen.getByTestId('guarded-alert');
    expect(guarded.getAttribute('data-placement')).toBe('center');
    expect(guarded.parentElement?.className).toContain('items-center');
    expect(guarded.closest('[data-protected="guarded"]')).not.toBeNull();

    const locked = screen.getByTestId('locked-dialog');
    expect(locked.getAttribute('data-placement')).toBe('center');
    expect(locked.parentElement?.className).toContain('items-center');
  });
});
