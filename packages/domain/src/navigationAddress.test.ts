import { describe, expect, it } from 'vitest';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type { NavigationAddress, NavigationPlace } from './navigationAddress';
import {
  HOME_ADDRESS, formatNavigationAddress, isNewNavigationPlace, navigationAddressOf, parseNavigationAddress,
} from './navigationAddress';
import type { AppPage } from './navigationStore';

const ALL_PAGES: readonly AppPage[] = [
  'home', 'projects', 'search', 'dashboard', 'sessions', 'agents', 'library', 'flows', 'builder', 'settings',
  'glossary', 'compare', 'plans', 'diagnostics',
];

const place = (extra: Partial<NavigationPlace>): NavigationPlace => ({
  activePage: 'home', activeSessionId: null, activeSessionTab: 'summary', activeHarnessId: null, settingsSectionId: null, ...extra,
});

const roundTrip = (address: NavigationAddress): NavigationAddress | null => parseNavigationAddress(formatNavigationAddress(address));

describe('navigation addresses (R7)', () => {
  it('round-trips every page, every session view, a CLI screen and a Settings section', () => {
    for (const page of ALL_PAGES) {
      const address = navigationAddressOf(place({ activePage: page }));
      expect([page, roundTrip(address)]).toEqual([page, { kind: 'page', page }]);
    }
    for (const tab of SESSION_VIEW_TABS) {
      const address = navigationAddressOf(place({ activeSessionId: 'ses_1', activeSessionTab: tab }));
      expect(formatNavigationAddress(address)).toBe(`#/session/ses_1/${tab}`);
      expect(roundTrip(address)).toEqual({ kind: 'session', sessionId: 'ses_1', tab });
    }
    expect(formatNavigationAddress(navigationAddressOf(place({ activePage: 'agents', activeHarnessId: 'claude' })))).toBe('#/agents/claude');
    expect(formatNavigationAddress(navigationAddressOf(place({ activePage: 'settings', settingsSectionId: 'appearance' })))).toBe('#/settings/appearance');
    // An id with characters an address cannot hold comes back the same.
    const odd: NavigationAddress = { kind: 'settings', sectionId: 'plugin:a b/c#d?e' };
    expect(roundTrip(odd)).toEqual(odd);
  });

  it('holds what the page shows: a session only on Home, a CLI only on Agents, the turn and the query never', () => {
    expect(navigationAddressOf(place({ activePage: 'flows', activeSessionId: 'ses_1', activeHarnessId: 'claude' }))).toEqual({ kind: 'page', page: 'flows' });
    expect(navigationAddressOf(place({ activePage: 'home', activeHarnessId: 'claude' }))).toEqual(HOME_ADDRESS);
    expect(formatNavigationAddress(HOME_ADDRESS)).toBe('#/');
    expect(parseNavigationAddress('#/session/ses_1/turn?turn=trn_2')).toEqual({ kind: 'session', sessionId: 'ses_1', tab: 'turn' });
  });

  it('reads an unknown page as Home, an unknown view as Summary, and an in-page link as no address', () => {
    expect(parseNavigationAddress('')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#/')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#/nowhere')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#/session')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#/session/%E0%A4%A')).toEqual(HOME_ADDRESS);
    expect(parseNavigationAddress('#/session/ses_1/retrospective')).toEqual({ kind: 'session', sessionId: 'ses_1', tab: 'summary' });
    expect(parseNavigationAddress('#/session/ses_1')).toEqual({ kind: 'session', sessionId: 'ses_1', tab: 'summary' });
    expect(parseNavigationAddress('#/agents')).toEqual({ kind: 'page', page: 'agents' });
    // Watch became Sessions: an old link lands there.
    expect(parseNavigationAddress('#/watch')).toEqual({ kind: 'page', page: 'sessions' });
    expect(parseNavigationAddress('#/settings/')).toEqual({ kind: 'page', page: 'settings' });
    expect(parseNavigationAddress('#main-content')).toBeNull();
    expect(parseNavigationAddress('#specimen')).toBeNull();
  });

  it('gives a page, a session or a CLI screen its own history entry, never a view or a Settings section', () => {
    const session = (id: string, tab: 'summary' | 'board'): NavigationAddress => ({ kind: 'session', sessionId: id, tab });
    expect(isNewNavigationPlace(session('ses_1', 'summary'), session('ses_1', 'board'))).toBe(false);
    expect(isNewNavigationPlace(session('ses_1', 'board'), session('ses_2', 'board'))).toBe(true);
    expect(isNewNavigationPlace(HOME_ADDRESS, session('ses_1', 'summary'))).toBe(true);
    expect(isNewNavigationPlace({ kind: 'page', page: 'settings' }, { kind: 'settings', sectionId: 'keyboard' })).toBe(false);
    expect(isNewNavigationPlace({ kind: 'settings', sectionId: 'appearance' }, { kind: 'settings', sectionId: 'keyboard' })).toBe(false);
    expect(isNewNavigationPlace({ kind: 'page', page: 'agents' }, { kind: 'harness', harnessId: 'codex' })).toBe(true);
    expect(isNewNavigationPlace({ kind: 'page', page: 'flows' }, { kind: 'page', page: 'dashboard' })).toBe(true);
    expect(isNewNavigationPlace(null, HOME_ADDRESS)).toBe(true);
  });
});
