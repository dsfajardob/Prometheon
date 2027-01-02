import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  KEYBOARD_PREFS_STORAGE_KEY, resolveShortcut, useConnectionStore, useNavigationStore, useRunTelemetryStore, useSessionStore,
} from '@prometheon/domain';
import type { AppPage, ShortcutKeyInput } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { LiveAnnouncer } from '@prometheon/ui';
import { AppSidebar, toggleSidebarFromKeyboard } from './AppSidebar';
import { FlowCanvas } from './FlowCanvas';
import { createDefaultPluginRegistry } from './registry';
import { ShellAnnouncements } from './FlowWorkbench';
import KeyboardSection from './settings/KeyboardSection';
import { GO_SEQUENCE_TIMEOUT_MS, KeyboardShortcutsModal, useAppShortcuts } from './search/KeyboardShortcutsModal';

beforeEach(() => {
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
});
afterEach(() => { cleanup(); vi.useRealTimers(); });

const press = (key: string, extra: Partial<ShortcutKeyInput> = {}): ShortcutKeyInput => ({
  key, metaKey: false, ctrlKey: false, altKey: false, editable: false, dialogOpen: false, ...extra,
});

function Shell(props: { readonly calls: string[] }): ReactElement {
  const [open, setOpen] = useState(false);
  useAppShortcuts({
    onPalette: () => { props.calls.push('palette'); },
    onShortcuts: () => { setOpen(true); },
    onSidebar: toggleSidebarFromKeyboard,
    onGo: (page: AppPage) => { props.calls.push(`go:${page}`); },
  });
  return (
    <>
      <input aria-label="Notes" />
      <button type="button">Opener</button>
      <AppSidebar savedFlows={[]} activeFlowId="flow_x" onSelectFlow={vi.fn()} />
      <KeyboardShortcutsModal open={open} onOpenChange={setOpen} />
    </>
  );
}

describe('keyboard shortcuts (ACCESS-02, 1440x900)', () => {
  it('guards every shortcut: Cmd/Ctrl chords pass a text field, single keys never fire while typing, with a modifier, over a dialog or when turned off', () => {
    const cases: readonly [ShortcutKeyInput, boolean, boolean, string | null][] = [
      [press('k', { metaKey: true }), false, true, 'palette'],
      [press('k', { ctrlKey: true, editable: true }), false, true, 'palette'],
      [press('?'), false, true, 'shortcuts'],
      [press('?', { editable: true }), false, true, null],
      [press('[', { ctrlKey: true }), false, true, null],
      [press('[', { dialogOpen: true }), false, true, null],
      [press('['), false, false, null],
      [press('h'), true, true, 'go:home'],
      [press('h', { altKey: true }), true, true, null],
      [press('H'), true, true, null],
      [press('l'), false, true, null],
    ];
    for (const [input, pending, singleOn, expected] of cases) {
      const action = resolveShortcut(input, pending, singleOn).action;
      const got = action === null ? null : action.kind === 'go' ? `go:${action.page}` : action.kind;
      expect([input.key, got]).toEqual([input.key, expected]);
    }
    expect(resolveShortcut(press('g'), false, true).pendingGo).toBe(true);
  });

  it('runs the g sequences once within a second, before a screen key, and not while typing or when turned off', () => {
    vi.useFakeTimers();
    const calls: string[] = [];
    const screenKeys: string[] = [];
    const screenKey = (e: KeyboardEvent): void => { screenKeys.push(e.key); };
    window.addEventListener('keydown', screenKey);
    render(<Shell calls={calls} />);
    for (const [first, second] of [['g', 'f'], ['g', 'e'], ['g', 'a'], ['g', 'l'], ['g', 'h']] as const) {
      fireEvent.keyDown(window, { key: first });
      fireEvent.keyDown(window, { key: second });
    }
    expect(calls).toEqual(['go:flows', 'go:sessions', 'go:agents', 'go:library', 'go:home']);
    // The second key is the shell's: a canvas `f` (fit) never hears it.
    expect(screenKeys).toEqual(['g', 'g', 'g', 'g', 'g']);
    fireEvent.keyDown(window, { key: 'g' });
    act(() => { vi.advanceTimersByTime(GO_SEQUENCE_TIMEOUT_MS + 1); });
    fireEvent.keyDown(window, { key: 'f' });
    const notes = screen.getByLabelText('Notes');
    notes.focus();
    fireEvent.keyDown(notes, { key: 'g' });
    fireEvent.keyDown(notes, { key: 'h' });
    notes.blur();
    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    fireEvent.keyDown(window, { key: 'g' });
    fireEvent.keyDown(window, { key: 'h' });
    expect(calls).toHaveLength(5);
    window.removeEventListener('keydown', screenKey);
  });

  it('keeps the focus on the sidebar fold button after a click and after [', () => {
    render(<Shell calls={[]} />);
    const toggle = screen.getByTestId('sidebar-toggle');
    toggle.focus();
    fireEvent.click(toggle);
    expect(screen.getByTestId('app-sidebar').getAttribute('data-collapsed')).toBe('true');
    expect(document.activeElement).toBe(toggle);
    toggle.blur();
    fireEvent.keyDown(window, { key: '[' });
    expect(screen.getByTestId('app-sidebar').getAttribute('data-collapsed')).toBe('false');
    expect(document.activeElement).toBe(screen.getByTestId('sidebar-toggle'));
  });

  it('lists every registered shortcut by scope and gives the focus back to its trigger on close', () => {
    render(<Shell calls={[]} />);
    const opener = screen.getByText('Opener');
    opener.focus();
    fireEvent.keyDown(opener, { key: '?' });
    const modal = screen.getByTestId('keyboard-shortcuts-modal');
    expect(Array.from(modal.querySelectorAll('section')).map((s) => s.getAttribute('aria-label'))).toEqual(['Everywhere', 'Go to', 'In a session', 'On the Board', 'On a flow canvas']);
    // The Board's keys, in their own group, each in the app's words with its keys.
    const board = screen.getByTestId('shortcuts-scope-board');
    expect(within(board).getByTestId('shortcut-board-peek').textContent).toBe('Peek at the card; again to closeSpace');
    expect(within(board).getByTestId('shortcut-board-display').textContent).toBe('Display options⇧V');
    expect(within(board).getAllByTestId(/^shortcut-/u)).toHaveLength(15);
    expect(screen.getByTestId('shortcuts-scope-go-to').textContent).toContain('Library');
    expect(screen.getByTestId('shortcut-canvas-add').textContent).toContain('/');
    // The chat's C and a card's changes' C, J and K are listed too.
    for (const id of ['chat-toggle', 'diff-comment', 'diff-next-file', 'diff-previous-file']) expect(screen.getByTestId(`shortcut-${id}`)).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
    expect(screen.queryByTestId('keyboard-shortcuts-modal')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it('announces run, turn and connection changes once each, never the offline countdown', () => {
    const turn = makeTurn({ id: 'trn_1', title: 'Review', status: 'Pending' });
    useSessionStore.setState({ sessions: [makeSession({ id: 'ses_1', turns: [turn], active_turn_id: 'trn_1' })] });
    useNavigationStore.setState({ activeSessionId: 'ses_1' });
    render(<><LiveAnnouncer /><ShellAnnouncements /></>);
    const said = (): string => screen.getByTestId('live-announcer').textContent;
    const before = said();
    act(() => {
      const telemetry = useRunTelemetryStore.getState();
      telemetry.beginRun('run_a11y');
      telemetry.applyRunEvent({ RunStateChanged: { run_id: 'run_a11y', status: 'Running', timestamp_unix_ms: 1, error: null } });
    });
    expect(said()).toBe('The run is running.');
    act(() => { useSessionStore.setState({ sessions: [makeSession({ id: 'ses_1', turns: [{ ...turn, status: 'WaitingForYou' }], active_turn_id: 'trn_1' })] }); });
    expect(said()).toBe('Turn “Review” is waiting for you.');
    act(() => { useConnectionStore.setState({ reach: 'offline', nowUtcMs: 1_000 }); });
    expect(said()).toBe('Offline: live views are paused.');
    const heard: string[] = [];
    const watcher = new MutationObserver(() => { heard.push(said()); });
    watcher.observe(screen.getByTestId('live-announcer'), { childList: true, subtree: true, characterData: true });
    act(() => { for (let s = 2; s < 6; s += 1) useConnectionStore.setState({ nowUtcMs: s * 1_000 }); });
    // Back online is said by its toast only; a store reset says nothing either.
    act(() => { useConnectionStore.setState({ reach: 'online', backOnlineAtUtcMs: 6_000, caughtUpAtUtcMs: 6_000 }); });
    act(() => { useConnectionStore.setState({ backOnlineAtUtcMs: null, caughtUpAtUtcMs: null }); });
    watcher.disconnect();
    expect(heard).toEqual([]);
    expect(before).not.toBe(said());
    // Offline a second time is said again, even with nothing said between.
    act(() => { useConnectionStore.setState({ reach: 'offline' }); });
    expect(said().trim()).toBe('Offline: live views are paused.');
    expect(said()).not.toBe('Offline: live views are paused.');
    // Opening another session is no change of its turn: nothing is said.
    const other = makeTurn({ id: 'trn_2', title: 'Build', status: 'Running' });
    act(() => {
      useSessionStore.setState({ sessions: [makeSession({ id: 'ses_1', turns: [turn], active_turn_id: 'trn_1' }), makeSession({ id: 'ses_2', turns: [other], active_turn_id: 'trn_2' })] });
      useNavigationStore.setState({ activeSessionId: 'ses_2' });
    });
    expect(said().trim()).toBe('Offline: live views are paused.');
    act(() => { useSessionStore.setState({ sessions: [makeSession({ id: 'ses_2', turns: [{ ...other, status: 'Done' }], active_turn_id: 'trn_2' })] }); });
    expect(said()).toBe('Turn “Build” is done.');
  });

  it('Settings > Keyboard lists the registry and turns single keys off in this browser', () => {
    render(<KeyboardSection focusedEntryId={null} onDirtyChange={vi.fn()} />);
    expect(screen.getByTestId('settings-shortcut-list').textContent).toContain('Fold or open the sidebar');
    fireEvent.click(screen.getByTestId('settings-single-keys-switch'));
    expect(window.localStorage.getItem(KEYBOARD_PREFS_STORAGE_KEY)).toBe('{"singleKeys":false}');
  });

  it('with single keys off, the flow canvas does not answer its single keys', () => {
    render(<div style={{ width: 1200, height: 800 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" /></div>);
    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();
    window.localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.getByTestId('flow-canvas-quick-add-popover')).toBeTruthy();
  });
});
