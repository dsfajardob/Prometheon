import type { NavigationAddress } from './navigationAddress';
import {
  formatNavigationAddress, isNewNavigationPlace, navigationAddressOf, parseNavigationAddress,
} from './navigationAddress';
import { useNavigationStore } from './navigationStore';
import type { NavigationStoreState } from './navigationStore';
import { isRecord } from './wireHelpers';

/**
 * Moves the store to `address` through its own actions, so a leave guard is asked as it is for
 * a click. Nothing is done when the store already shows that place.
 */
function applyAddress(nav: NavigationStoreState, address: NavigationAddress): void {
  if (formatNavigationAddress(navigationAddressOf(nav)) === formatNavigationAddress(address)) return;
  switch (address.kind) {
    case 'session':
      if (nav.activePage === 'home' && nav.activeSessionId === address.sessionId) nav.setActiveSessionTab(address.tab);
      else nav.openSession(address.sessionId, address.tab, 'history');
      return;
    case 'harness':
      nav.openHarness(address.harnessId);
      return;
    case 'settings':
      nav.openSettings(address.sectionId);
      return;
    case 'page':
      nav.setActivePage(address.page);
      return;
    default:
      address satisfies never;
  }
}

/** The address shown now, with an empty hash read as Home's `#/`. */
function shownHash(): string {
  const hash = window.location.hash;
  return hash === '' || hash === '#' ? '#/' : hash;
}

let running: (() => void) | null = null;
/** The next write replaces the current history entry (see `replacingNavigationEntry`). */
let replaceNext = false;
/** Marks the history entries this page pushed (kept through a replace), as told from a reload's or a pasted link's. */
const PUSHED_HERE = `prometheon-nav-${String(Date.now())}`;

/** The gone session being taken back (its Back not landed yet): a second close of it does nothing. */
let leaving: string | null = null;
let leavingTimer: ReturnType<typeof setTimeout> | null = null;
function leftSession(): void {
  leaving = null;
  if (leavingTimer !== null) { clearTimeout(leavingTimer); leavingTimer = null; }
}

/** Whether the current history entry was pushed by this page, since it loaded. */
function pushedHere(): boolean {
  const state: unknown = window.history.state;
  return isRecord(state) && state['prometheonPushed'] === PUSHED_HERE;
}

/**
 * Closes the open session `sessionId` that turned out gone (the daemon does not know it), so Back
 * never returns to it: an entry a click pushed in this page is taken back (the browser goes Back
 * to the page it was opened from); an entry the page started on (a reload, a pasted link) is
 * replaced by the page it was opened from. Nothing when another place shows.
 */
export function leaveGoneSession(sessionId: string): void {
  const nav = useNavigationStore.getState();
  // Its page no longer shows, or its Back is on the way (its own read and the page's both say 404).
  if (nav.activePage !== 'home' || nav.activeSessionId !== sessionId || leaving === sessionId) return;
  if (running !== null && pushedHere()) {
    const here = parseNavigationAddress(window.location.hash);
    if (here?.kind === 'session' && here.sessionId === sessionId) {
      leaving = sessionId;
      // The browser's Back lands as an address change; a Back that never lands frees it too.
      leavingTimer = setTimeout(leftSession, 2_000);
      window.history.back();
      return;
    }
  }
  replacingNavigationEntry(() => { nav.leaveSession(); });
}

/**
 * Runs `change` (store actions) so the place it leads to replaces the current history entry
 * instead of adding one: a place that turned out not to exist (a session the daemon does not
 * know) leaves no entry that Back would return to.
 */
export function replacingNavigationEntry(change: () => void): void {
  replaceNext = true;
  try {
    change();
  } finally {
    // The store's change queued its write first; a change that moved nothing leaves no flag behind.
    queueMicrotask(() => { replaceNext = false; });
  }
}

/**
 * Keeps the page's address (`#/…`) and the navigation store in step, so Back, Forward, a reload
 * and a pasted link keep the place. Started once, before the first render; the store itself
 * never reads or writes the address, so without this call nothing changes.
 *
 * - On start, an address in the page's hash moves the store there (an empty hash leaves the
 *   start screen as it is).
 * - A change of page, session or CLI screen is a new history entry; a change of a session's
 *   view or of the Settings section replaces the current one, as does a change made through
 *   `replacingNavigationEntry`. Changes made in one go (close the session, then open the
 *   Dashboard) are one entry.
 * - Back and Forward move the store through its actions. When a leave guard refuses, the place
 *   stays and its address is pushed again, so the address matches the screen and the next Back
 *   asks again. Arriving at an address never writes a history entry.
 * - Only the hash is written: the query (`?turn=`, the Dashboard's filters) and the path stay as
 *   they are, and the page is never reloaded nor sent elsewhere (`pushState` and `replaceState`
 *   only, never `location`).
 *
 * Returns the function that stops it.
 */
export function startNavigationAddressSync(): () => void {
  if (running !== null) return running;
  if (typeof window === 'undefined' || typeof window.history?.pushState !== 'function') return (): void => {};
  let stopped = false;
  let queued = false;

  // Writes the store's place into the address: nothing when it is there already.
  const write = (asked: 'auto' | 'replace'): void => {
    queued = false;
    const mode = replaceNext ? 'replace' : asked;
    replaceNext = false;
    if (stopped) return;
    const target = navigationAddressOf(useNavigationStore.getState());
    const hash = formatNavigationAddress(target);
    if (shownHash() === hash) return;
    const here = parseNavigationAddress(window.location.hash);
    const url = `${window.location.pathname}${window.location.search}${hash}`;
    try {
      if (mode === 'auto' && isNewNavigationPlace(here, target)) window.history.pushState({ prometheonPushed: PUSHED_HERE }, '', url);
      else window.history.replaceState(window.history.state, '', url);
    } catch {
      // An address that cannot change keeps the place in the store only.
    }
  };

  // The browser moved (Back, Forward, an edited address): move the store, then settle the address.
  const onAddress = (): void => {
    leftSession();
    if (stopped) return;
    const address = parseNavigationAddress(window.location.hash);
    if (address === null) return;
    applyAddress(useNavigationStore.getState(), address);
    write('auto');
  };

  const initial = window.location.hash === '' ? null : parseNavigationAddress(window.location.hash);
  if (initial !== null) applyAddress(useNavigationStore.getState(), initial);
  write('replace');

  const unsubscribe = useNavigationStore.subscribe((state, prev) => {
    if (queued || formatNavigationAddress(navigationAddressOf(state)) === formatNavigationAddress(navigationAddressOf(prev))) return;
    queued = true;
    queueMicrotask(() => { write('auto'); });
  });
  window.addEventListener('popstate', onAddress);
  // A browser that changes only the hash without `popstate` still moves the store; with both, the second finds it there.
  window.addEventListener('hashchange', onAddress);

  const stop = (): void => {
    stopped = true;
    running = null;
    unsubscribe();
    window.removeEventListener('popstate', onAddress);
    window.removeEventListener('hashchange', onAddress);
  };
  running = stop;
  return stop;
}
