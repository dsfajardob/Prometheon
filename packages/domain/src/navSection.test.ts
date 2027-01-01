import { describe, expect, it } from 'vitest';
import { navSectionOf, startPageToAppPage } from './navSection';
import type { NavSectionPlace } from './navSection';
import type { AppPage } from './navigationStore';

const at = (activePage: AppPage, activeSessionId: string | null = null): NavSectionPlace => ({ activePage, activeSessionId });

describe('the navigation follows the section of the page shown (W7-LIVE)', () => {
  it('lights Sessions for a session, wherever it was opened from, and each page for itself', () => {
    // A session opens inside Home (from "Running now", the palette, a project): it is Sessions'.
    expect(navSectionOf(at('home', 'ses_1'))).toBe('sessions');
    expect(navSectionOf(at('home'))).toBe('home');
    // A page other than Home keeps its own item, even with a session left open behind it.
    expect(navSectionOf(at('projects', 'ses_1'))).toBe('projects');
    expect(navSectionOf(at('flows'))).toBe('flows');
    expect(navSectionOf(at('agents'))).toBe('agents');
    expect(navSectionOf(at('sessions'))).toBe('sessions');
    // Pages the navigation does not list go to the section they belong to, or stay themselves.
    expect(navSectionOf(at('compare'))).toBe('sessions');
    expect(navSectionOf(at('plans'))).toBe('dashboard');
    expect(navSectionOf(at('settings'))).toBe('settings');
  });

  it('opens Sessions for the start-screen setting saved as Watch', () => {
    expect(startPageToAppPage('watch')).toBe('sessions');
    expect(startPageToAppPage('flows')).toBe('flows');
  });
});
