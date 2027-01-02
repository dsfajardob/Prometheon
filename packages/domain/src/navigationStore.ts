import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { FlowId, HarnessId, ProjectId, Session, SessionStatus, SessionViewTab } from '@prometheon/contracts';
import { clampSidebarWidth, readSidebarPrefs, sortPinnedFirst, toggleId, writeSidebarPrefs } from './sidebarPrefs';
import type { ArchivedList } from './sidebarPrefs';
import type { SidebarPrefs } from './sidebarPrefs';

export type AppPage =
  | 'home'
  | 'projects'
  | 'search'
  | 'dashboard'
  /** Every session across projects: running, needing you and finished; it took Watch's place. */
  | 'sessions'
  | 'agents'
  | 'library'
  | 'flows'
  | 'builder'
  | 'settings'
  /** The words the app uses, explained; term hints link here. */
  | 'glossary'
  /** Two sessions of one flow side by side; opened from Home's and Dashboard's menus. */
  | 'compare'
  /** Each CLI's plan windows and limits; opened from the sidebar's meter strip. */
  | 'plans'
  /** The prerequisite checks (Git, CLIs, ports, data folder); opened from Settings > About and the palette. */
  | 'diagnostics';

export const APP_PAGES: readonly AppPage[] = [
  'home',
  'projects',
  'search',
  'dashboard',
  'sessions',
  'agents',
  'library',
  'flows',
  'builder',
];

export interface NavigationStoreState {
  readonly activePage: AppPage;
  readonly activeSessionId: string | null;
  readonly activeSessionTab: SessionViewTab;
  /**
   * The page the open session was opened from: its back button goes there. A session opened from
   * the open one keeps its way back, and so does Back or Forward into the session last opened;
   * on a reload or a pasted link it is the page shown when the session opens (the start screen).
   */
  readonly sessionOpenedFrom: AppPage;
  readonly activeHarnessId: HarnessId | null;
  /** The turn picked on the open session's turn line; mirrored in the address as `?turn=`. */
  readonly activeTurnId: string | null;
  /** The Settings section open last; kept when Settings is opened again without one. */
  readonly settingsSectionId: string | null;
  /** The Glossary term to show and focus; kept in the store only, never in the address. */
  readonly glossaryTermId: string | null;
  /** Counts presses on the nav item of the page already open: a page with screens inside it goes back to its first. */
  readonly pageReselectSeq: number;
  /** The sidebar as drawn: the person's choice, or folded to its rail while the window is narrow. */
  readonly sidebarCollapsed: boolean;
  /** The person's own choice, the one saved; a narrow window never writes it. */
  readonly sidebarCollapsedPreference: boolean;
  readonly sidebarWidthPx: number;
  readonly pinnedProjectIds: readonly ProjectId[];
  readonly pinnedFlowIds: readonly FlowId[];
  readonly expandedProjectIds: readonly ProjectId[];
  readonly showArchived: boolean;
  readonly archivedShownIn: readonly ArchivedList[];
  readonly beforeLeaveGuard: ((proceed: () => void) => boolean) | null;
  readonly setActivePage: (page: AppPage) => void;
  /** The open page's nav item pressed again (see `pageReselectSeq`). */
  readonly reselectPage: () => void;
  readonly setBeforeLeaveGuard: (
    guard: ((proceed: () => void) => boolean) | null,
  ) => void;
  /** `via: 'history'` is Back, Forward or an address: the session keeps the way back it was opened with. */
  readonly openSession: (sessionId: string, tab?: SessionViewTab, via?: 'history') => void;
  readonly closeSession: () => void;
  /** The session page's back button: back to the page it was opened from. */
  readonly leaveSession: () => void;
  readonly setActiveSessionTab: (tab: SessionViewTab) => void;
  readonly setActiveTurnId: (turnId: string | null) => void;
  readonly openHarness: (harnessId: HarnessId) => void;
  readonly closeHarness: () => void;
  /** Opens Settings at one section, so another screen can link to a setting. */
  readonly openSettings: (sectionId: string) => void;
  /** Opens the Glossary page, at one term or (null) at its top. */
  readonly openGlossary: (termId: string | null) => void;
  readonly toggleSidebar: () => void;
  readonly setSidebarCollapsed: (collapsed: boolean) => void;
  /** The window crossed the narrow width: fold to the rail (narrow) or back to the saved choice. Saves nothing. */
  readonly fitSidebarToWindow: (narrow: boolean) => void;
  /** `persist: false` while dragging: the width is saved once, when the drag ends. */
  readonly setSidebarWidth: (px: number, persist?: boolean) => void;
  readonly togglePinnedProject: (projectId: ProjectId) => void;
  readonly togglePinnedFlow: (flowId: FlowId) => void;
  readonly toggleExpandedProject: (projectId: ProjectId) => void;
  readonly setShowArchived: (showArchived: boolean) => void;
  /** Turns a list's own Show archived on or off, kept with the sidebar's preferences. */
  readonly toggleArchivedShown: (list: ArchivedList) => void;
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

/** What the sidebar lists of a project or a flow. */
export interface SidebarListItem {
  readonly id: string;
  readonly name: string;
  readonly archived_at_utc_ms?: number | null;
  readonly deleted_at_utc_ms?: number | null;
}

export interface SidebarListOptions<T> {
  readonly query: string;
  readonly showArchived: boolean;
  readonly pinnedIds: readonly string[];
  /** More text the search looks in besides the name. */
  readonly searchText?: (item: T) => string;
}

/** One sidebar list: never a deleted item, an archived one only when asked, those the search matches, pinned first. */
export function sidebarListItems<T extends SidebarListItem>(items: readonly T[], options: SidebarListOptions<T>): readonly T[] {
  const query = options.query.trim().toLowerCase();
  const shown = items.filter((item) =>
    item.deleted_at_utc_ms == null &&
    (options.showArchived || item.archived_at_utc_ms == null) &&
    (query.length === 0 || `${item.name} ${options.searchText?.(item) ?? ''}`.toLowerCase().includes(query)));
  return sortPinnedFirst(shown, options.pinnedIds, (item) => item.id);
}

/** Some listed item is archived: only then does the sidebar offer Show archived. */
export function anySidebarItemArchived(items: readonly SidebarListItem[]): boolean {
  return items.some((item) => item.deleted_at_utc_ms == null && item.archived_at_utc_ms != null);
}

const GOING_ON: readonly SessionStatus[] = ['Running', 'Pausing', 'BetweenRounds', 'NeedsYou', 'BlockedNeedsYou'];

/** The top sessions an expanded project row shows: those still going on first, then the newest. */
export function projectRowSessions(
  sessions: readonly Session[],
  projectId: ProjectId,
  limit: number,
): { readonly shown: readonly Session[]; readonly total: number } {
  const own = sessions
    .filter((s) => s.project_id === projectId && s.child_of == null && s.deleted_at_utc_ms == null && s.archived_at_utc_ms == null)
    .sort((a, b) => Number(GOING_ON.includes(b.status)) - Number(GOING_ON.includes(a.status)) || b.updated_at_utc_ms - a.updated_at_utc_ms);
  return { shown: own.slice(0, limit), total: own.length };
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

function sidebarFields(prefs: SidebarPrefs): Pick<
  NavigationStoreState,
  'sidebarCollapsed' | 'sidebarCollapsedPreference' | 'sidebarWidthPx' | 'pinnedProjectIds' | 'pinnedFlowIds' | 'expandedProjectIds' | 'showArchived' | 'archivedShownIn'
> {
  return {
    sidebarCollapsed: prefs.collapsed,
    sidebarCollapsedPreference: prefs.collapsed,
    sidebarWidthPx: prefs.sidebarWidthPx,
    pinnedProjectIds: prefs.pinnedProjectIds,
    pinnedFlowIds: prefs.pinnedFlowIds,
    expandedProjectIds: prefs.expandedProjectIds,
    showArchived: prefs.showArchived,
    archivedShownIn: prefs.archivedShownIn,
  };
}

function saveSidebar(state: NavigationStoreState): void {
  writeSidebarPrefs(getLocalStorage(), {
    collapsed: state.sidebarCollapsedPreference,
    sidebarWidthPx: state.sidebarWidthPx,
    pinnedProjectIds: state.pinnedProjectIds,
    pinnedFlowIds: state.pinnedFlowIds,
    expandedProjectIds: state.expandedProjectIds,
    showArchived: state.showArchived,
    archivedShownIn: state.archivedShownIn,
  });
}

export const useNavigationStore: UseBoundStore<StoreApi<NavigationStoreState>> =
  create<NavigationStoreState>((set, get) => {
  // Where each session was last opened from (the latest few), kept after it closes so that Back
  // or Forward into it keeps its way back, whatever page the browser left.
  const openedFrom = new Map<string, AppPage>();
  return {
    activePage: 'home',
    activeSessionId: null,
    activeSessionTab: 'summary',
    sessionOpenedFrom: 'home',
    activeHarnessId: null,
    activeTurnId: readTurnQuery(),
    settingsSectionId: null,
    glossaryTermId: null,
    pageReselectSeq: 0,
    ...sidebarFields(readSidebarPrefs(getLocalStorage())),
    beforeLeaveGuard: null,

    reselectPage(): void {
      set({ pageReselectSeq: get().pageReselectSeq + 1 });
    },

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
      if (page === 'glossary') {
        set({ activePage: 'glossary', glossaryTermId: null });
        return;
      }
      set({ activePage: page });
    },

    openSession(sessionId: string, tab?: SessionViewTab, via?: 'history'): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'home' && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().openSession(sessionId, tab, via); })) {
        return;
      }
      // Another session's turn does not carry over; the first session opened keeps `?turn=`.
      const previous = get().activeSessionId;
      const otherSession = previous !== null && previous !== sessionId;
      if (otherSession) writeTurnQuery(null);
      // A session opened from another session (inside it, its tree) keeps the first one's way back.
      const remembered = via === 'history' ? openedFrom.get(sessionId) : undefined;
      const from = remembered ?? (activePage !== 'home' ? activePage : previous !== null ? get().sessionOpenedFrom : 'home');
      openedFrom.delete(sessionId);
      openedFrom.set(sessionId, from);
      if (openedFrom.size > 50) openedFrom.delete(openedFrom.keys().next().value ?? sessionId);
      set({
        activePage: 'home',
        activeSessionId: sessionId,
        activeSessionTab: tab ?? 'summary',
        sessionOpenedFrom: from,
        ...(otherSession ? { activeTurnId: null } : {}),
      });
    },

    closeSession(): void {
      set({ activeSessionId: null, sessionOpenedFrom: 'home' });
    },

    leaveSession(): void {
      const from = get().sessionOpenedFrom;
      set({ activeSessionId: null, sessionOpenedFrom: 'home' });
      if (from !== 'home') get().setActivePage(from);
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

    openGlossary(termId: string | null): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'glossary' && !beforeLeaveGuard(() => { set({ beforeLeaveGuard: null }); get().openGlossary(termId); })) {
        return;
      }
      set({ activePage: 'glossary', glossaryTermId: termId });
    },

    toggleSidebar(): void {
      get().setSidebarCollapsed(!get().sidebarCollapsed);
    },

    setSidebarCollapsed(collapsed: boolean): void {
      set({ sidebarCollapsed: collapsed, sidebarCollapsedPreference: collapsed });
      saveSidebar(get());
    },

    fitSidebarToWindow(narrow: boolean): void {
      set((state) => ({ sidebarCollapsed: narrow || state.sidebarCollapsedPreference }));
    },

    setSidebarWidth(px: number, persist = true): void {
      set({ sidebarWidthPx: clampSidebarWidth(px) });
      if (persist) saveSidebar(get());
    },

    togglePinnedProject(projectId: ProjectId): void {
      set((state) => ({ pinnedProjectIds: toggleId(state.pinnedProjectIds, projectId) }));
      saveSidebar(get());
    },

    togglePinnedFlow(flowId: FlowId): void {
      set((state) => ({ pinnedFlowIds: toggleId(state.pinnedFlowIds, flowId) }));
      saveSidebar(get());
    },

    toggleExpandedProject(projectId: ProjectId): void {
      set((state) => ({ expandedProjectIds: toggleId(state.expandedProjectIds, projectId) }));
      saveSidebar(get());
    },

    setShowArchived(showArchived: boolean): void {
      set({ showArchived });
      saveSidebar(get());
    },

    toggleArchivedShown(list: ArchivedList): void {
      set((state) => ({ archivedShownIn: toggleId(state.archivedShownIn, list) }));
      saveSidebar(get());
    },

    resetNavigation(): void {
      openedFrom.clear();
      set({
        activePage: 'home',
        activeSessionId: null,
        activeSessionTab: 'summary',
        sessionOpenedFrom: 'home',
        activeHarnessId: null,
        activeTurnId: null,
        settingsSectionId: null,
        glossaryTermId: null,
        // The sidebar's preferences are the browser's: a reset reads them back, it never clears them.
        ...sidebarFields(readSidebarPrefs(getLocalStorage())),
        beforeLeaveGuard: null,
      });
      writeTurnQuery(null);
    },
  };
  });
