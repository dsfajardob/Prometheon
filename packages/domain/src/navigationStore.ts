import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { HarnessId, SessionViewTab } from '@prometheon/contracts';

export type AppPage =
  | 'home'
  | 'search'
  | 'dashboard'
  | 'watch'
  | 'agents'
  | 'library'
  | 'flows'
  | 'builder'
  | 'settings'
  /** Two sessions of one flow side by side; opened from Home's and Dashboard's menus. */
  | 'compare'
  /** Each CLI's plan windows and limits; opened from the sidebar's meter strip. */
  | 'plans'
  /** The prerequisite checks (Git, CLIs, ports, data folder); opened from Settings > About and the palette. */
  | 'diagnostics';

export const APP_PAGES: readonly AppPage[] = [
  'home',
  'search',
  'dashboard',
  'watch',
  'agents',
  'library',
  'flows',
  'builder',
];

export interface NavigationStoreState {
  readonly activePage: AppPage;
  readonly activeSessionId: string | null;
  readonly activeSessionTab: SessionViewTab;
  readonly activeHarnessId: HarnessId | null;
  /** The turn picked on the open session's turn line; mirrored in the address as `?turn=`. */
  readonly activeTurnId: string | null;
  /** The Settings section open last; kept when Settings is opened again without one. */
  readonly settingsSectionId: string | null;
  readonly sidebarCollapsed: boolean;
  readonly beforeLeaveGuard: ((proceed: () => void) => boolean) | null;
  readonly setActivePage: (page: AppPage) => void;
  readonly setBeforeLeaveGuard: (
    guard: ((proceed: () => void) => boolean) | null,
  ) => void;
  readonly openSession: (sessionId: string, tab?: SessionViewTab) => void;
  readonly closeSession: () => void;
  readonly setActiveSessionTab: (tab: SessionViewTab) => void;
  readonly setActiveTurnId: (turnId: string | null) => void;
  readonly openHarness: (harnessId: HarnessId) => void;
  readonly closeHarness: () => void;
  /** Opens Settings at one section, so another screen can link to a setting. */
  readonly openSettings: (sectionId: string) => void;
  readonly toggleSidebar: () => void;
  readonly setSidebarCollapsed: (collapsed: boolean) => void;
  readonly resetNavigation: () => void;
}

export function getLocalStorage(): Storage | null {
  try {
    const storage = globalThis.localStorage;
    if (
      typeof storage === 'object' &&
      storage !== null &&
      typeof storage.getItem === 'function' &&
      typeof storage.setItem === 'function' &&
      typeof storage.removeItem === 'function'
    ) {
      return storage;
    }
    return null;
  } catch {
    return null;
  }
}

const TURN_QUERY = 'turn';

/** The `?turn=` of the page's address, or `null` outside a page. */
export function readTurnQuery(): string | null {
  if (typeof window === 'undefined') return null;
  return new URLSearchParams(window.location.search).get(TURN_QUERY);
}

/** Writes `turnId` into the address as `?turn=` without a new history entry. */
function writeTurnQuery(turnId: string | null): void {
  if (typeof window === 'undefined') return;
  try {
    const url = new URL(window.location.href);
    if (turnId === null) url.searchParams.delete(TURN_QUERY);
    else url.searchParams.set(TURN_QUERY, turnId);
    window.history.replaceState(window.history.state, '', url);
  } catch {
    // An address that cannot change keeps the turn in the store only.
  }
}

export const useNavigationStore: UseBoundStore<StoreApi<NavigationStoreState>> =
  create<NavigationStoreState>((set, get) => ({
    activePage: 'home',
    activeSessionId: null,
    activeSessionTab: 'summary',
    activeHarnessId: null,
    activeTurnId: readTurnQuery(),
    settingsSectionId: null,
    sidebarCollapsed: false,
    beforeLeaveGuard: null,

    setBeforeLeaveGuard(guard: ((proceed: () => void) => boolean) | null): void {
      set({ beforeLeaveGuard: guard });
    },

    setActivePage(page: AppPage): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && page !== activePage && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().setActivePage(page); })) {
        return;
      }
      if (page === 'home') {
        set({ activePage: 'home', activeSessionId: null });
        return;
      }
      if (page === 'agents') {
        set({ activePage: 'agents', activeHarnessId: null });
        return;
      }
      set({ activePage: page });
    },

    openSession(sessionId: string, tab?: SessionViewTab): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'home' && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().openSession(sessionId, tab); })) {
        return;
      }
      // Another session's turn does not carry over; the first session opened keeps `?turn=`.
      const previous = get().activeSessionId;
      const otherSession = previous !== null && previous !== sessionId;
      if (otherSession) writeTurnQuery(null);
      set({
        activePage: 'home',
        activeSessionId: sessionId,
        activeSessionTab: tab ?? 'summary',
        ...(otherSession ? { activeTurnId: null } : {}),
      });
    },

    closeSession(): void {
      set({ activeSessionId: null });
    },

    setActiveSessionTab(tab: SessionViewTab): void {
      set({ activeSessionTab: tab });
    },

    setActiveTurnId(turnId: string | null): void {
      writeTurnQuery(turnId);
      set({ activeTurnId: turnId });
    },

    openHarness(harnessId: HarnessId): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'agents' && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().openHarness(harnessId); })) {
        return;
      }
      set({
        activePage: 'agents',
        activeHarnessId: harnessId,
      });
    },

    closeHarness(): void {
      set({ activeHarnessId: null });
    },

    openSettings(sectionId: string): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'settings' && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().openSettings(sectionId); })) {
        return;
      }
      set({ activePage: 'settings', settingsSectionId: sectionId });
    },

    toggleSidebar(): void {
      set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed }));
    },

    setSidebarCollapsed(collapsed: boolean): void {
      set({ sidebarCollapsed: collapsed });
    },

    resetNavigation(): void {
      set({
        activePage: 'home',
        activeSessionId: null,
        activeSessionTab: 'summary',
        activeHarnessId: null,
        activeTurnId: null,
        settingsSectionId: null,
        sidebarCollapsed: false,
        beforeLeaveGuard: null,
      });
      writeTurnQuery(null);
    },
  }));
