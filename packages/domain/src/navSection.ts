import type { StartPage } from '@prometheon/contracts';
import type { AppPage, NavigationStoreState } from './navigationStore';

/** The store fields the navigation reads to know which of its items is the current section. */
export type NavSectionPlace = Pick<NavigationStoreState, 'activePage' | 'activeSessionId'>;

/**
 * The navigation item that stands for the page shown, whatever way it was reached. A session is
 * drawn inside Home, yet belongs to Sessions (opened from Home's "Running now", the palette or a
 * project, it lights Sessions); comparing two sessions belongs there too, and a CLI's plan windows
 * belong to the Dashboard. Every other page is its own section; a page the navigation does not
 * list (Settings, the Glossary, Diagnostics) lights none of its items.
 */
export function navSectionOf(place: NavSectionPlace): AppPage {
  const page = place.activePage;
  if (page === 'home' && place.activeSessionId !== null) return 'sessions';
  switch (page) {
    case 'compare': return 'sessions';
    case 'plans': return 'dashboard';
    case 'home': case 'projects': case 'search': case 'dashboard': case 'sessions': case 'agents': case 'library':
    case 'flows': case 'builder': case 'settings': case 'glossary': case 'diagnostics':
      return page;
    default: return page satisfies never;
  }
}

/** `navSectionOf` as a store selector: a component re-renders only when the section changes. */
export const selectNavSection = (state: NavSectionPlace): AppPage => navSectionOf(state);

/**
 * The page a start-screen setting opens. The settings file still names Sessions by its old word,
 * `watch`, so a setting saved before the rename keeps working without a change to the file.
 */
export function startPageToAppPage(start: StartPage): AppPage {
  switch (start) {
    case 'watch': return 'sessions';
    case 'home': case 'flows': case 'builder': case 'agents': case 'library': case 'dashboard': return start;
    default: return start satisfies never;
  }
}
