import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { HarnessId, SessionViewTab } from '@prometheon/contracts';

export type AppPage =
  | 'home'
  | 'dashboard'
  | 'watch'
  | 'agents'
  | 'library'
  | 'flows'
  | 'builder'
  | 'settings';

export const APP_PAGES: readonly AppPage[] = [
  'home',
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

export const useNavigationStore: UseBoundStore<StoreApi<NavigationStoreState>> =
  create<NavigationStoreState>((set, get) => ({
    activePage: 'home',
    activeSessionId: null,
    activeSessionTab: 'summary',
    activeHarnessId: null,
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
      set({
        activePage: 'home',
        activeSessionId: sessionId,
        activeSessionTab: tab ?? 'summary',
      });
    },

    closeSession(): void {
      set({ activeSessionId: null });
    },

    setActiveSessionTab(tab: SessionViewTab): void {
      set({ activeSessionTab: tab });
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
        settingsSectionId: null,
        sidebarCollapsed: false,
        beforeLeaveGuard: null,
      });
    },
  }));
