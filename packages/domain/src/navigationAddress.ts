import type { HarnessId, SessionViewTab } from '@prometheon/contracts';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type { AppPage, NavigationStoreState } from './navigationStore';

/**
 * A place of the app as the page's address holds it, after the `#`: only what the navigation
 * store holds (the page, the open session and its view, the open CLI screen, the Settings
 * section). The query (`?turn=`, the Dashboard's filters) is not part of it.
 *
 *   `#/`                      Home
 *   `#/<page>`                any other page
 *   `#/session/<id>/<view>`   a session, at one of its nine views
 *   `#/agents/<harness id>`   one CLI's screen
 *   `#/settings/<section>`    Settings at one section
 */
export type NavigationAddress =
  | { readonly kind: 'page'; readonly page: AppPage }
  | { readonly kind: 'session'; readonly sessionId: string; readonly tab: SessionViewTab }
  | { readonly kind: 'harness'; readonly harnessId: HarnessId }
  | { readonly kind: 'settings'; readonly sectionId: string };

/** The store fields an address is made of. */
export type NavigationPlace = Pick<
  NavigationStoreState,
  'activePage' | 'activeSessionId' | 'activeSessionTab' | 'activeHarnessId' | 'settingsSectionId'
>;

export const HOME_ADDRESS: NavigationAddress = { kind: 'page', page: 'home' };

// Every page once; a page added to `AppPage` fails to compile until it is named here.
const PAGES: Readonly<Record<AppPage, true>> = {
  home: true, projects: true, search: true, dashboard: true, sessions: true, agents: true, library: true,
  flows: true, builder: true, settings: true, glossary: true, compare: true, plans: true, diagnostics: true,
};

function isAppPage(word: string): word is AppPage {
  return Object.hasOwn(PAGES, word);
}

function sessionTab(word: string | undefined): SessionViewTab {
  return SESSION_VIEW_TABS.find((tab) => tab === word) ?? 'summary';
}

/** The address of what the store shows. A session counts on Home only, a CLI on Agents only. */
export function navigationAddressOf(place: NavigationPlace): NavigationAddress {
  const page = place.activePage;
  if (page === 'home' && place.activeSessionId !== null) {
    return { kind: 'session', sessionId: place.activeSessionId, tab: place.activeSessionTab };
  }
  if (page === 'agents' && place.activeHarnessId !== null) return { kind: 'harness', harnessId: place.activeHarnessId };
  if (page === 'settings' && place.settingsSectionId !== null) return { kind: 'settings', sectionId: place.settingsSectionId };
  return { kind: 'page', page };
}

/** The address as the part after `#`, starting with `#/`. */
export function formatNavigationAddress(address: NavigationAddress): string {
  switch (address.kind) {
    case 'page':
      return address.page === 'home' ? '#/' : `#/${address.page}`;
    case 'session':
      return `#/session/${encodeURIComponent(address.sessionId)}/${address.tab}`;
    case 'harness':
      return `#/agents/${encodeURIComponent(address.harnessId)}`;
    case 'settings':
      return `#/settings/${encodeURIComponent(address.sectionId)}`;
    default:
      return address satisfies never;
  }
}

/**
 * The place a `location.hash` names. An empty hash is Home; an unknown page is Home; an unknown
 * view is the session's Summary. A hash that does not start with `#/` is not an address (an
 * in-page link such as `#main-content`): `null`, and the place stays as it is.
 */
export function parseNavigationAddress(hash: string): NavigationAddress | null {
  const raw = hash.startsWith('#') ? hash.slice(1) : hash;
  if (raw === '') return HOME_ADDRESS;
  if (!raw.startsWith('/')) return null;
  let parts: string[];
  try {
    parts = (raw.slice(1).split('?')[0] ?? '').split('/').filter((part) => part.length > 0).map((part) => decodeURIComponent(part));
  } catch {
    return HOME_ADDRESS;
  }
  const [head, id, view] = parts;
  if (head === undefined) return HOME_ADDRESS;
  if (head === 'session') return id === undefined ? HOME_ADDRESS : { kind: 'session', sessionId: id, tab: sessionTab(view) };
  if (head === 'agents' && id !== undefined) return { kind: 'harness', harnessId: id };
  if (head === 'settings' && id !== undefined) return { kind: 'settings', sectionId: id };
  // Watch became Sessions: an old link or history entry lands there.
  if (head === 'watch') return { kind: 'page', page: 'sessions' };
  return isAppPage(head) ? { kind: 'page', page: head } : HOME_ADDRESS;
}

/** What gets a history entry of its own: a page, a session or a CLI screen. A view or a Settings section does not. */
function placeKey(address: NavigationAddress): string {
  switch (address.kind) {
    case 'page': return `page:${address.page}`;
    case 'session': return `session:${address.sessionId}`;
    case 'harness': return `harness:${address.harnessId}`;
    case 'settings': return 'page:settings';
    default: return address satisfies never;
  }
}

/** Whether going from `from` to `to` is a new history entry (true) or replaces the current one. */
export function isNewNavigationPlace(from: NavigationAddress | null, to: NavigationAddress): boolean {
  return from === null || placeKey(from) !== placeKey(to);
}
