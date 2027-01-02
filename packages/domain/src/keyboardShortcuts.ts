import type { AttentionRow } from './attentionApiClient';
import { getLocalStorage } from './navigationStore';
import type { AppPage } from './navigationStore';

/** Where a shortcut works; the shortcuts list groups by it. */
export type ShortcutScope = 'everywhere' | 'go-to' | 'session' | 'board' | 'canvas';

/** What a shortcut the app shell answers does. A shortcut without one is answered by its screen. */
export type ShortcutAction =
  | { readonly kind: 'palette' }
  | { readonly kind: 'shortcuts' }
  | { readonly kind: 'sidebar' }
  | { readonly kind: 'safe-theme' }
  | { readonly kind: 'go'; readonly page: AppPage }
  /** Opens the next item of "Needs you" that belongs to a session, oldest first. */
  | { readonly kind: 'next-needs-you' };

export interface KeyboardShortcut {
  readonly id: string;
  readonly scope: ShortcutScope;
  /** Key caps in the order they are pressed together or one after the other; `Mod` is ⌘ or Ctrl. */
  readonly keys: readonly string[];
  readonly description: string;
  /** One key with no modifier (or a `g` sequence): the Keyboard setting can turn these off. */
  readonly singleKey: boolean;
  readonly action?: ShortcutAction | undefined;
}

const SHORTCUT_SCOPES: readonly ShortcutScope[] = ['everywhere', 'go-to', 'session', 'board', 'canvas'];

const goTo = (letter: string, page: AppPage, label: string): KeyboardShortcut => ({
  id: `go-${page}`, scope: 'go-to', keys: ['G', letter], description: label, singleKey: true, action: { kind: 'go', page },
});

/**
 * Every keyboard shortcut of the app, once. The shell answers the ones with an `action`; the others
 * are answered by their screen (a dialog's Esc, a session's review keys, the flow canvas).
 */
export const KEYBOARD_SHORTCUTS: readonly KeyboardShortcut[] = [
  { id: 'palette', scope: 'everywhere', keys: ['Mod', 'K'], description: 'Search and jump to anything', singleKey: false, action: { kind: 'palette' } },
  { id: 'command-line', scope: 'everywhere', keys: ['/'], description: 'Type a command in the command line', singleKey: true },
  { id: 'shortcuts', scope: 'everywhere', keys: ['?'], description: 'Show these shortcuts', singleKey: true, action: { kind: 'shortcuts' } },
  { id: 'sidebar', scope: 'everywhere', keys: ['['], description: 'Fold or open the sidebar', singleKey: true, action: { kind: 'sidebar' } },
  { id: 'safe-theme', scope: 'everywhere', keys: ['Mod', 'Alt', '⇧', '0'], description: 'Show the built-in theme at once, even while typing', singleKey: false, action: { kind: 'safe-theme' } },
  { id: 'close', scope: 'everywhere', keys: ['Esc'], description: 'Close a dialog or a drawer', singleKey: false },
  goTo('H', 'home', 'Home'),
  { id: 'go-needs-you', scope: 'go-to', keys: ['G', 'N'], description: 'The next thing that needs you', singleKey: true, action: { kind: 'next-needs-you' } },
  goTo('P', 'projects', 'Projects'),
  goTo('F', 'flows', 'Flows'),
  goTo('E', 'sessions', 'Sessions'),
  goTo('A', 'agents', 'Agents'),
  goTo('L', 'library', 'Library'),
  goTo('D', 'dashboard', 'Dashboard'),
  goTo('S', 'search', 'Search'),
  goTo('B', 'builder', 'Builder'),
  { id: 'review-next', scope: 'session', keys: ['J'], description: 'Next card waiting for review', singleKey: true },
  { id: 'review-previous', scope: 'session', keys: ['K'], description: 'Previous card waiting for review', singleKey: true },
  { id: 'review-open', scope: 'session', keys: ['Enter'], description: 'Open the chosen card’s changes', singleKey: false },
  { id: 'chat-toggle', scope: 'session', keys: ['C'], description: 'Open or close the chat', singleKey: true },
  { id: 'diff-comment', scope: 'session', keys: ['C'], description: 'Comment on the chosen line of a card’s changes', singleKey: true },
  { id: 'diff-next-file', scope: 'session', keys: ['J'], description: 'Next file of a card’s changes', singleKey: true },
  { id: 'diff-previous-file', scope: 'session', keys: ['K'], description: 'Previous file of a card’s changes', singleKey: true },
  // The Board answers these itself, on the card of its cursor (else the one under the pointer).
  { id: 'board-next', scope: 'board', keys: ['J'], description: 'Next card', singleKey: true },
  { id: 'board-previous', scope: 'board', keys: ['K'], description: 'Previous card', singleKey: true },
  { id: 'board-next-stage', scope: 'board', keys: ['L'], description: 'Next stage', singleKey: true },
  { id: 'board-previous-stage', scope: 'board', keys: ['H'], description: 'Previous stage', singleKey: true },
  { id: 'board-open', scope: 'board', keys: ['Enter'], description: 'Open the card beside the Board', singleKey: false },
  { id: 'board-peek', scope: 'board', keys: ['Space'], description: 'Peek at the card; again to close', singleKey: false },
  { id: 'board-choose', scope: 'board', keys: ['X'], description: 'Tick the card for the round', singleKey: true },
  { id: 'board-new', scope: 'board', keys: ['N'], description: 'Add a card', singleKey: true },
  { id: 'board-edit', scope: 'board', keys: ['E'], description: 'Edit the card', singleKey: true },
  { id: 'board-changes', scope: 'board', keys: ['D'], description: 'View its changes', singleKey: true },
  { id: 'board-return', scope: 'board', keys: ['B'], description: 'Return it to the Backlog', singleKey: true },
  { id: 'board-menu', scope: 'board', keys: ['M'], description: 'Card actions', singleKey: true },
  { id: 'board-filter', scope: 'board', keys: ['F'], description: 'Filter the cards', singleKey: true },
  { id: 'board-clear-filters', scope: 'board', keys: ['⇧', 'F'], description: 'Clear the filters', singleKey: true },
  { id: 'board-display', scope: 'board', keys: ['⇧', 'V'], description: 'Display options', singleKey: true },
  { id: 'canvas-add', scope: 'canvas', keys: ['/'], description: 'Add a node', singleKey: true },
  { id: 'canvas-fit', scope: 'canvas', keys: ['F'], description: 'Fit the flow to the screen', singleKey: true },
  { id: 'canvas-duplicate', scope: 'canvas', keys: ['Mod', 'D'], description: 'Duplicate the selected node', singleKey: false },
  { id: 'canvas-undo', scope: 'canvas', keys: ['Mod', 'Z'], description: 'Undo', singleKey: false },
  { id: 'canvas-redo', scope: 'canvas', keys: ['Mod', '⇧', 'Z'], description: 'Redo', singleKey: false },
  { id: 'canvas-save', scope: 'canvas', keys: ['Mod', 'S'], description: 'Save the flow', singleKey: false },
  { id: 'canvas-delete', scope: 'canvas', keys: ['Delete'], description: 'Remove the selection', singleKey: false },
  { id: 'canvas-clear', scope: 'canvas', keys: ['Esc'], description: 'Clear the selection', singleKey: false },
];

/** The registry by scope, in the order the scopes and the shortcuts are listed. */
export function shortcutsByScope(): readonly { readonly scope: ShortcutScope; readonly shortcuts: readonly KeyboardShortcut[] }[] {
  return SHORTCUT_SCOPES.map((scope) => ({
    scope, shortcuts: KEYBOARD_SHORTCUTS.filter((s) => s.scope === scope),
  }));
}

/** A key press as the shell sees it. */
export interface ShortcutKeyInput {
  readonly key: string;
  readonly code?: string | undefined;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey?: boolean | undefined;
  /** A text field, a select or editable content has the focus (`isEditableElementFocused`). */
  readonly editable: boolean;
  /** A dialog is open: single keys belong to it. */
  readonly dialogOpen: boolean;
}

export interface ShortcutResolution {
  readonly action: ShortcutAction | null;
  /** `g` was pressed and waits for its second key. */
  readonly pendingGo: boolean;
}

/**
 * The shell's one decision for a key press. Single keys never fire while typing, with a modifier
 * held, over a dialog, or when the Keyboard setting has turned them off.
 */
export function resolveShortcut(input: ShortcutKeyInput, pendingGo: boolean, singleKeysOn: boolean): ShortcutResolution {
  const none: ShortcutResolution = { action: null, pendingGo: false };
  const key = input.key;
  // Safe theme (Mod+Alt+Shift+0) works everywhere: while typing, over a dialog, and with single keys off.
  // Check `code === 'Digit0'` too because Alt+Shift+0 produces a dead/symbol character on macOS (`‚`) and `)` on US Shift.
  if (
    (input.metaKey || input.ctrlKey) &&
    input.altKey &&
    input.shiftKey === true &&
    (input.code === 'Digit0' || key === '0' || key === ')')
  ) {
    return { action: { kind: 'safe-theme' }, pendingGo: false };
  }
  // A Cmd or Ctrl chord types nothing, so it passes the text-field guard; a single key never does.
  if ((input.metaKey || input.ctrlKey) && !input.altKey) {
    return { action: key.toLowerCase() === 'k' ? { kind: 'palette' } : null, pendingGo: false };
  }
  if (input.editable || input.metaKey || input.ctrlKey || input.altKey || input.dialogOpen || !singleKeysOn) return none;
  if (pendingGo) {
    const go = KEYBOARD_SHORTCUTS.find((s) => s.scope === 'go-to' && s.keys[1]?.toLowerCase() === key);
    if (go?.action !== undefined) return { action: go.action, pendingGo: false };
  }
  if (key === 'g') return { action: null, pendingGo: true };
  if (key === '?') return { action: { kind: 'shortcuts' }, pendingGo: false };
  if (key === '[') return { action: { kind: 'sidebar' }, pendingGo: false };
  return none;
}

/** The item of "Needs you" a `g n` opens. */
export type NeedsYouStop = Pick<AttentionRow, 'id' | 'session_id' | 'waiting_since_utc_ms'>;

const byWaitingSince = (a: NeedsYouStop, b: NeedsYouStop): number =>
  a.waiting_since_utc_ms - b.waiting_since_utc_ms || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

/**
 * What `g n` opens: the oldest item that belongs to a session, then on each press the one that
 * waited next after `after` (the item opened last), back to the oldest after the newest. An
 * item that left the list in between is passed by its place in that order. `null` when no item
 * of a session waits.
 */
export function nextNeedsYouItem<T extends NeedsYouStop>(items: readonly T[], after: NeedsYouStop | null): T | null {
  const stops = items.filter((item) => item.session_id.length > 0).sort(byWaitingSince);
  const first = stops[0] ?? null;
  if (after === null) return first;
  return stops.find((item) => byWaitingSince(item, after) > 0) ?? first;
}

/** The Keyboard setting, kept per browser: no app-settings field holds it. */
export const KEYBOARD_PREFS_STORAGE_KEY: string = 'prometheon.keyboard.v1';

/** Whether single-key shortcuts are on (the default). */
export function readSingleKeyShortcuts(storage: Storage | null): boolean {
  if (storage === null) return true;
  try {
    const parsed: unknown = JSON.parse(storage.getItem(KEYBOARD_PREFS_STORAGE_KEY) ?? '{}');
    return !(typeof parsed === 'object' && parsed !== null && 'singleKeys' in parsed && parsed.singleKeys === false);
  } catch {
    return true;
  }
}

/** Read by every listener that answers a single key (the shell, the flow canvas, a session's review keys). */
export function singleKeyShortcutsEnabled(): boolean {
  return readSingleKeyShortcuts(getLocalStorage());
}

export function writeSingleKeyShortcuts(storage: Storage | null, on: boolean): void {
  if (storage === null) return;
  try {
    storage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: on }));
  } catch {
    // A browser that refuses storage keeps the choice for this visit only.
  }
}
