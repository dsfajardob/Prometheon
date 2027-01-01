import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, PluginListEntry, ThemeSlotValues } from '@prometheon/contracts';
import {
  KEYBOARD_PREFS_STORAGE_KEY,
  readSingleKeyShortcuts,
  useAttentionStore,
  useConnectionStore,
  useNavigationStore,
  usePlanMeterStore,
  usePluginsStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
  writeSingleKeyShortcuts,
} from '@prometheon/domain';
import type { AppPage } from '@prometheon/domain';
import {
  Dialog,
  DialogContent,
  DialogTitle,
  clearActiveThemePack,
  isEditableElementFocused,
  setActiveThemePack,
} from '@prometheon/ui';
import { GO_SEQUENCE_TIMEOUT_MS, useAppShortcuts } from '../../search/KeyboardShortcutsModal';
import { AppDock } from '../../shell/nav/AppDock';
import { AppRail } from '../../shell/nav/AppRail';
import { AppTopbar } from '../../shell/nav/AppTopbar';

const TRUST_REVIEW = {
  runs: [],
  reads_env: [],
  writes: [],
  network_hosts: [],
  uses_grants: [],
  spends_quota: false,
  script_files: [],
};

function makePack(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'char-nav-pack',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_char_nav',
    stylesheet: '',
    runtime: { slots },
  };
}

function makePluginPage(pluginId: string, surfaceId: string, title: string): PluginListEntry {
  return {
    manifest: {
      schema_version: 2,
      plugin_id: pluginId,
      name: title,
      version: '1.0.0',
      description: 'Test plugin page',
      capabilities: [],
      env_names: [],
      settings_schema: [],
      contributes: {
        surfaces: [
          { id: surfaceId, slot: 'app_page', title, view: 'text', data_file: 'notes.json' },
        ],
      },
    },
    state: 'on',
    compatibility: { status: 'compatible' },
    trust_review: TRUST_REVIEW,
    review_hash: 'h_plug_1',
    env: [],
    record: {
      plugin_id: pluginId,
      source_id: 's1',
      version: '1.0.0',
      pin: { kind: 'content_hash', hash: 'c1' },
      approval: {
        status: 'approved',
        review: TRUST_REVIEW,
        approved_at_utc_ms: 1,
        review_hash: 'h_plug_1',
      },
      app_enabled: true,
    },
  };
}

function makeRect(width: number, height: number): DOMRect {
  return {
    x: 0,
    y: 0,
    width,
    height,
    top: 0,
    right: width,
    bottom: height,
    left: 0,
    toJSON: (): Record<string, number> => ({ width, height }),
  };
}

function resetCanvasState(): void {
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
}

beforeEach(() => {
  resetCanvasState();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetCanvasState();
});

describe('isEditableElementFocused and keyboard shortcut guard characterization', () => {
  it('classifies inputs, textareas, selects, and contenteditable hosts/descendants as editable, and non-editable targets as false', () => {
    render(
      <div>
        <input data-testid="el-input" aria-label="Text" />
        <textarea data-testid="el-textarea" aria-label="Notes" />
        <select data-testid="el-select" aria-label="Choice">
          <option value="a">A</option>
        </select>
        <div data-testid="el-editable-host" contentEditable suppressContentEditableWarning>
          <span data-testid="el-editable-child">Nested text</span>
        </div>
        <button type="button" data-testid="el-button">
          Click
        </button>
        <a href="#section" data-testid="el-link">
          Jump
        </a>
        <div tabIndex={0} data-testid="el-div">
          Focusable box
        </div>
        <svg data-testid="el-svg" />
      </div>,
    );

    const editableTargets = [
      screen.getByTestId('el-input'),
      screen.getByTestId('el-textarea'),
      screen.getByTestId('el-select'),
      screen.getByTestId('el-editable-host'),
      screen.getByTestId('el-editable-child'),
    ];

    for (const el of editableTargets) {
      expect(isEditableElementFocused(el), el.dataset['testid']).toBe(true);
    }

    // Falls back to document.activeElement when target is omitted or null.
    const input = screen.getByTestId('el-input');
    input.focus();
    expect(isEditableElementFocused()).toBe(true);
    expect(isEditableElementFocused(null)).toBe(true);

    // Explicit non-editable target overrides currently focused editable element.
    const button = screen.getByTestId('el-button');
    expect(isEditableElementFocused(button)).toBe(false);

    // Non-editable elements and non-HTMLElement EventTargets return false.
    button.focus();
    expect(isEditableElementFocused()).toBe(false);
    expect(isEditableElementFocused(screen.getByTestId('el-link'))).toBe(false);
    expect(isEditableElementFocused(screen.getByTestId('el-div'))).toBe(false);
    expect(isEditableElementFocused(screen.getByTestId('el-svg'))).toBe(false);
    expect(isEditableElementFocused(document.body)).toBe(false);
    expect(isEditableElementFocused(window)).toBe(false);
    expect(isEditableElementFocused(document)).toBe(false);
  });

  it('blocks single-key shortcuts inside input, textarea, select, and contenteditable while keeping Mod+K and safe-theme active', () => {
    const events: string[] = [];

    function ShortcutHarness(): ReactElement {
      const [dialogOpen, setDialogOpen] = useState(false);
      useAppShortcuts({
        onPalette: () => {
          events.push('palette');
        },
        onShortcuts: () => {
          events.push('shortcuts');
        },
        onSidebar: () => {
          events.push('sidebar');
        },
        onGo: (page: AppPage) => {
          events.push(`go:${page}`);
        },
        onSafeTheme: () => {
          events.push('safe-theme');
        },
      });
      return (
        <div>
          <input data-testid="field-input" aria-label="Field" />
          <textarea data-testid="field-textarea" aria-label="Area" />
          <select data-testid="field-select" aria-label="Select">
            <option value="1">One</option>
          </select>
          <div data-testid="field-ce" contentEditable suppressContentEditableWarning>
            <span data-testid="field-ce-inner">Rich</span>
          </div>
          <button type="button" data-testid="plain-btn" onClick={(): void => setDialogOpen(true)}>
            Open dialog
          </button>
          <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
            <DialogContent testId="blocking-dialog">
              <DialogTitle>Modal</DialogTitle>
            </DialogContent>
          </Dialog>
        </div>
      );
    }

    const { unmount } = render(<ShortcutHarness />);

    // Single-key shortcuts MUST NOT fire from any editable surface.
    for (const id of ['field-input', 'field-textarea', 'field-select', 'field-ce', 'field-ce-inner']) {
      const target = screen.getByTestId(id);
      fireEvent.keyDown(target, { key: '?' });
      fireEvent.keyDown(target, { key: '[' });
      fireEvent.keyDown(target, { key: 'g' });
      fireEvent.keyDown(target, { key: 'f' });
    }
    expect(events).toEqual([]);

    // Mod+K and safe-theme escape hatch STILL fire while focused inside an input.
    const input = screen.getByTestId('field-input');
    fireEvent.keyDown(input, { key: 'k', metaKey: true });
    fireEvent.keyDown(input, {
      key: '‚',
      code: 'Digit0',
      metaKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(events).toEqual(['palette', 'safe-theme']);

    // Plain button allows single-key shortcuts.
    const plainBtn = screen.getByTestId('plain-btn');
    fireEvent.keyDown(plainBtn, { key: '?' });
    fireEvent.keyDown(plainBtn, { key: '[' });
    fireEvent.keyDown(plainBtn, { key: 'g' });
    fireEvent.keyDown(plainBtn, { key: 'h' });
    expect(events).toEqual(['palette', 'safe-theme', 'shortcuts', 'sidebar', 'go:home']);

    // Open dialog blocks single keys, while safe-theme still works over it.
    fireEvent.click(plainBtn);
    expect(screen.getByTestId('blocking-dialog')).toBeTruthy();
    fireEvent.keyDown(window, { key: '[' });
    fireEvent.keyDown(window, {
      key: '0',
      code: 'Digit0',
      ctrlKey: true,
      altKey: true,
      shiftKey: true,
    });
    expect(events).toEqual([
      'palette',
      'safe-theme',
      'shortcuts',
      'sidebar',
      'go:home',
      'safe-theme',
    ]);

    // Persisted single-key preference disables single keys cleanly.
    fireEvent.keyDown(window, { key: 'Escape' });
    writeSingleKeyShortcuts(window.localStorage, false);
    expect(readSingleKeyShortcuts(window.localStorage)).toBe(false);
    expect(window.localStorage.getItem(KEYBOARD_PREFS_STORAGE_KEY)).toBe('{"singleKeys":false}');
    fireEvent.keyDown(plainBtn, { key: '?' });
    expect(events).toHaveLength(6);

    // Unmounting removes the capture listener cleanly.
    writeSingleKeyShortcuts(window.localStorage, true);
    unmount();
    fireEvent.keyDown(window, { key: '?' });
    expect(events).toHaveLength(6);
  });

  it('expires pending g-sequence after GO_SEQUENCE_TIMEOUT_MS', () => {
    vi.useFakeTimers();
    const pages: AppPage[] = [];

    function GoHarness(): ReactElement {
      useAppShortcuts({
        onPalette: vi.fn(),
        onShortcuts: vi.fn(),
        onSidebar: vi.fn(),
        onGo: (page) => {
          pages.push(page);
        },
      });
      return <button type="button">Target</button>;
    }

    render(<GoHarness />);
    fireEvent.keyDown(window, { key: 'g' });
    act(() => {
      vi.advanceTimersByTime(GO_SEQUENCE_TIMEOUT_MS + 10);
    });
    fireEvent.keyDown(window, { key: 'e' });
    expect(pages).toEqual([]);

    fireEvent.keyDown(window, { key: 'g' });
    act(() => {
      vi.advanceTimersByTime(GO_SEQUENCE_TIMEOUT_MS - 10);
    });
    fireEvent.keyDown(window, { key: 'e' });
    expect(pages).toEqual(['sessions']);
  });
});

describe('roving-focus arrow-key navigation across AppDock, AppRail, and AppTopbar (pre-consolidation)', () => {
  it('AppDock: supports ArrowRight/ArrowLeft/Home/End wrapping, ignores unrelated keys and unfocused nav events, and roves More menu', () => {
    let availableWidth = 360;
    usePluginsStore.setState({
      installed: [makePluginPage('acme_notes', 'board', 'Notes Board')],
    });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
      function (this: HTMLElement): DOMRect {
        if (this.tagName === 'NAV') return makeRect(availableWidth, 40);
        if (this.getAttribute('data-dock-measure-item') === 'true') return makeRect(80, 40);
        if (this.getAttribute('data-dock-measure-more') === 'true') return makeRect(64, 40);
        return makeRect(0, 0);
      },
    );

    render(<AppDock savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    const dock = screen.getByTestId('app-dock');
    const visibleItems = Array.from(dock.querySelectorAll<HTMLButtonElement>('[data-dock-item="true"]'));
    expect(visibleItems.length).toBeGreaterThanOrEqual(2);
    const first = visibleItems[0];
    const second = visibleItems[1];
    const last = visibleItems[visibleItems.length - 1];
    if (first === undefined || second === undefined || last === undefined) {
      throw new Error('Expected at least two dock items');
    }

    // requireFocusedMember=true: pressing ArrowRight on nav while focus is outside does NOT hijack focus.
    document.body.focus();
    expect(fireEvent.keyDown(dock, { key: 'ArrowRight' })).toBe(true);
    expect(document.activeElement).not.toBe(first);

    // Focused member roves with ArrowRight/ArrowLeft/Home/End, calling preventDefault().
    first.focus();
    expect(fireEvent.keyDown(first, { key: 'ArrowRight' })).toBe(false);
    expect(document.activeElement).toBe(second);
    expect(fireEvent.keyDown(second, { key: 'ArrowLeft' })).toBe(false);
    expect(document.activeElement).toBe(first);
    // Wraps backward from first -> last.
    expect(fireEvent.keyDown(first, { key: 'ArrowLeft' })).toBe(false);
    expect(document.activeElement).toBe(last);
    // Wraps forward from last -> first.
    expect(fireEvent.keyDown(last, { key: 'ArrowRight' })).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: 'End' })).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: 'Home' })).toBe(false);
    expect(document.activeElement).toBe(first);

    // Perpendicular ArrowDown is NOT handled by horizontal dock bar.
    expect(fireEvent.keyDown(first, { key: 'ArrowDown' })).toBe(true);
    expect(document.activeElement).toBe(first);

    // Overflow More menu (requireFocusedMember=false): ArrowUp from unfocused menu lands on last item,
    // ArrowDown from unfocused lands on first item, and Escape returns focus to trigger.
    const moreTrigger = screen.getByTestId('dock-more-trigger');
    moreTrigger.focus();
    fireEvent.keyDown(moreTrigger, { key: 'ArrowUp' });
    const moreMenu = within(screen.getByTestId('dock-more-menu')).getByRole('menu');
    const menuItems = Array.from(moreMenu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
    const firstMenu = menuItems[0];
    const lastMenu = menuItems[menuItems.length - 1];
    if (firstMenu === undefined || lastMenu === undefined) {
      throw new Error('Expected overflow menu items');
    }

    // Active element is still trigger (outside menu): ArrowUp picks last item!
    expect(fireEvent.keyDown(moreMenu, { key: 'ArrowUp' })).toBe(false);
    expect(document.activeElement).toBe(lastMenu);
    expect(fireEvent.keyDown(lastMenu, { key: 'ArrowDown' })).toBe(false);
    expect(document.activeElement).toBe(firstMenu);

    // Escape closes and returns focus to dock-more-trigger.
    fireEvent.keyDown(moreMenu, { key: 'Escape' });
    expect(screen.queryByTestId('dock-more-menu')).toBeNull();
    expect(document.activeElement).toBe(moreTrigger);

    // Widen dock restores overflowed items into the primary bar roving sequence.
    availableWidth = 1200;
    act(() => {
      window.dispatchEvent(new Event('resize'));
    });
    const restoredItems = Array.from(dock.querySelectorAll<HTMLButtonElement>('[data-dock-item="true"]'));
    expect(restoredItems.length).toBeGreaterThan(visibleItems.length);
    const restoredFirst = restoredItems[0];
    const restoredLast = restoredItems[restoredItems.length - 1];
    if (restoredFirst === undefined || restoredLast === undefined) {
      throw new Error('Expected restored dock items');
    }
    restoredFirst.focus();
    expect(fireEvent.keyDown(restoredFirst, { key: 'End' })).toBe(false);
    expect(document.activeElement).toBe(restoredLast);
  });

  it('AppRail: supports vertical ArrowDown/ArrowUp/Home/End wrapping, guards non-member focus, and roves More menu', () => {
    usePluginsStore.setState({
      installed: [makePluginPage('acme_notes', 'board', 'Notes Board')],
    });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
      function (this: HTMLElement): DOMRect {
        if (this.tagName === 'NAV') return makeRect(88, 210);
        if (this.getAttribute('data-rail-measure-item') === 'true') return makeRect(88, 48);
        if (this.getAttribute('data-rail-measure-more') === 'true') return makeRect(88, 48);
        return makeRect(0, 0);
      },
    );

    render(<AppRail savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    const railNav = screen.getByTestId('app-rail').querySelector('nav');
    expect(railNav).not.toBeNull();
    if (railNav === null) return;

    const railItems = Array.from(railNav.querySelectorAll<HTMLButtonElement>('[data-rail-item="true"]'));
    const first = railItems[0];
    const second = railItems[1];
    const last = railItems[railItems.length - 1];
    if (first === undefined || second === undefined || last === undefined) {
      throw new Error('Expected rail items');
    }

    // Unfocused nav does not hijack focus.
    document.body.focus();
    expect(fireEvent.keyDown(railNav, { key: 'ArrowDown' })).toBe(true);
    expect(document.activeElement).not.toBe(first);

    first.focus();
    expect(fireEvent.keyDown(first, { key: 'ArrowDown' })).toBe(false);
    expect(document.activeElement).toBe(second);
    expect(fireEvent.keyDown(second, { key: 'ArrowUp' })).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: 'ArrowUp' })).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: 'ArrowDown' })).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: 'End' })).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: 'Home' })).toBe(false);
    expect(document.activeElement).toBe(first);

    // Perpendicular ArrowRight on a normal page button is ignored.
    expect(fireEvent.keyDown(first, { key: 'ArrowRight' })).toBe(true);
    expect(document.activeElement).toBe(first);

    // ArrowRight on left-side rail-more-trigger opens More menu and menu roves vertically.
    const moreTrigger = screen.getByTestId('rail-more-trigger');
    moreTrigger.focus();
    fireEvent.keyDown(moreTrigger, { key: 'ArrowRight' });
    const moreMenu = within(screen.getByTestId('rail-more-menu')).getByRole('menu');
    const menuItems = Array.from(moreMenu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
    const firstMenu = menuItems[0];
    const lastMenu = menuItems[menuItems.length - 1];
    if (firstMenu === undefined || lastMenu === undefined) {
      throw new Error('Expected rail overflow items');
    }

    expect(fireEvent.keyDown(moreMenu, { key: 'ArrowDown' })).toBe(false);
    expect(document.activeElement).toBe(firstMenu);
    expect(fireEvent.keyDown(firstMenu, { key: 'ArrowUp' })).toBe(false);
    expect(document.activeElement).toBe(lastMenu);
    fireEvent.keyDown(moreMenu, { key: 'Escape' });
    expect(screen.queryByTestId('rail-more-menu')).toBeNull();
    expect(document.activeElement).toBe(moreTrigger);
  });

  it('AppTopbar: supports horizontal ArrowRight/ArrowLeft/Home/End wrapping, guards non-member focus, and roves More menu', () => {
    setActiveThemePack(makePack({ 'nav.model': 'topbar' }));
    usePluginsStore.setState({
      installed: [makePluginPage('acme_notes', 'board', 'Notes Board')],
    });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(
      function (this: HTMLElement): DOMRect {
        if (this.tagName === 'NAV') return makeRect(420, 32);
        if (this.getAttribute('data-topbar-measure-item') === 'true') return makeRect(100, 32);
        if (this.getAttribute('data-topbar-measure-more') === 'true') return makeRect(76, 32);
        return makeRect(0, 0);
      },
    );

    render(<AppTopbar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);

    const topbarNav = screen.getByTestId('app-topbar').querySelector('nav');
    expect(topbarNav).not.toBeNull();
    if (topbarNav === null) return;

    const tabs = Array.from(topbarNav.querySelectorAll<HTMLButtonElement>('[data-topbar-tab="true"]'));
    const first = tabs[0];
    const second = tabs[1];
    const last = tabs[tabs.length - 1];
    if (first === undefined || second === undefined || last === undefined) {
      throw new Error('Expected topbar tabs');
    }

    // requireFocusedMember=true: events when focus is outside tabs are ignored.
    document.body.focus();
    expect(fireEvent.keyDown(topbarNav, { key: 'ArrowRight' })).toBe(true);
    expect(document.activeElement).not.toBe(first);

    first.focus();
    expect(fireEvent.keyDown(first, { key: 'ArrowRight' })).toBe(false);
    expect(document.activeElement).toBe(second);
    expect(fireEvent.keyDown(second, { key: 'ArrowLeft' })).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: 'ArrowLeft' })).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: 'ArrowRight' })).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(fireEvent.keyDown(first, { key: 'End' })).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(fireEvent.keyDown(last, { key: 'Home' })).toBe(false);
    expect(document.activeElement).toBe(first);

    // Perpendicular ArrowDown is ignored on topbar tabs.
    expect(fireEvent.keyDown(first, { key: 'ArrowDown' })).toBe(true);
    expect(document.activeElement).toBe(first);

    // Opening More menu supports ArrowDown/ArrowUp/Home/End roving focus across overflow items.
    fireEvent.click(screen.getByTestId('topbar-more-trigger'));
    const moreMenu = within(screen.getByTestId('topbar-more-menu')).getByRole('menu');
    const menuItems = Array.from(moreMenu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
    const firstMenu = menuItems[0];
    const lastMenu = menuItems[menuItems.length - 1];
    if (firstMenu === undefined || lastMenu === undefined) {
      throw new Error('Expected topbar overflow items');
    }

    expect(fireEvent.keyDown(moreMenu, { key: 'ArrowUp' })).toBe(false);
    expect(document.activeElement).toBe(lastMenu);
    expect(fireEvent.keyDown(lastMenu, { key: 'ArrowDown' })).toBe(false);
    expect(document.activeElement).toBe(firstMenu);
    expect(fireEvent.keyDown(firstMenu, { key: 'End' })).toBe(false);
    expect(document.activeElement).toBe(lastMenu);
    expect(fireEvent.keyDown(lastMenu, { key: 'Home' })).toBe(false);
    expect(document.activeElement).toBe(firstMenu);
  });
});
