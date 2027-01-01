import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { leaveGoneSession, replacingNavigationEntry, startNavigationAddressSync } from './navigationAddressSync';
import { useNavigationStore } from './navigationStore';

// The sync writes after the store's changes of one go have landed.
const settle = (): Promise<void> => new Promise((resolve) => { setTimeout(resolve, 0); });
const nav = (): ReturnType<typeof useNavigationStore.getState> => useNavigationStore.getState();
const at = (): string => window.location.hash;
const entries = (): number => window.history.length;

let stop: (() => void) | null = null;
const start = (): void => { stop = startNavigationAddressSync(); };

beforeEach(() => {
  window.history.replaceState(null, '', '/');
  nav().resetNavigation();
});
afterEach(() => {
  stop?.();
  stop = null;
});

describe('the address follows the place (R7)', () => {
  it('gives each page and session one entry, a view none, and a close-then-open in one go one', async () => {
    start();
    const before = entries();
    nav().setActivePage('flows');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/flows', 1]);
    nav().openSession('ses_1');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/session/ses_1/summary', 2]);
    nav().setActiveSessionTab('board');
    nav().setActiveSessionTab('timeline');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/session/ses_1/timeline', 2]);
    nav().closeSession();
    nav().setActivePage('dashboard');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/dashboard', 3]);
    nav().openSettings('appearance');
    await settle();
    nav().openSettings('keyboard');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/settings/keyboard', 4]);
  });

  it('replaces the entry of a session that turned out not to exist, so Back does not return to it', async () => {
    start();
    const before = entries();
    nav().setActivePage('sessions');
    await settle();
    nav().openSession('ses_gone');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/session/ses_gone/summary', 2]);
    replacingNavigationEntry(() => { nav().leaveSession(); });
    await settle();
    expect([at(), entries() - before]).toEqual(['#/sessions', 2]);
    // The next move is a new entry again.
    nav().setActivePage('flows');
    await settle();
    expect([at(), entries() - before]).toEqual(['#/flows', 3]);
  });

  it('takes back the entry a click pushed for a gone session, and replaces the one the page started on', async () => {
    start();
    const before = entries();
    nav().setActivePage('sessions');
    await settle();
    nav().openSession('ses_gone');
    await settle();
    // Its own read and the page's both find it gone: one Back, not two (out of the app).
    leaveGoneSession('ses_gone');
    leaveGoneSession('ses_gone');
    await settle();
    expect([at(), nav().activePage]).toEqual(['#/sessions', 'sessions']);
    expect(entries() - before).toBe(2);
    // On another page now: nothing happens.
    leaveGoneSession('ses_gone');
    await settle();
    expect(at()).toBe('#/sessions');
    stop?.();
    stop = null;

    // A pasted link: the entry the page started on is replaced by where the session was opened from.
    window.history.replaceState(null, '', '/#/session/ses_pasted/summary');
    nav().resetNavigation();
    start();
    expect(nav().activeSessionId).toBe('ses_pasted');
    const pasted = entries();
    leaveGoneSession('ses_pasted');
    await settle();
    expect([at(), nav().activeSessionId, entries()]).toEqual(['#/', null, pasted]);
    // Another session open: nothing happens.
    nav().openSession('ses_other');
    leaveGoneSession('ses_gone');
    expect(nav().activeSessionId).toBe('ses_other');
  });

  it('never changes the query or the path', async () => {
    window.history.replaceState(null, '', '/app/?turn=trn_1&level=project');
    nav().resetNavigation();
    window.history.replaceState(null, '', '/app/?turn=trn_1&level=project');
    start();
    nav().openSession('ses_1', 'turn');
    await settle();
    nav().setActiveSessionTab('board');
    await settle();
    nav().setActivePage('dashboard');
    await settle();
    window.history.back();
    await settle();
    expect([window.location.pathname, window.location.search, nav().activeSessionId]).toEqual(['/app/', '?turn=trn_1&level=project', 'ses_1']);
    expect(at()).toBe('#/session/ses_1/board');
  });

  it('moves the store on Back and Forward without writing an entry of its own', async () => {
    start();
    nav().setActivePage('flows');
    await settle();
    nav().openSession('ses_1', 'board');
    await settle();
    const count = entries();
    window.history.back();
    await settle();
    expect([nav().activePage, at(), entries()]).toEqual(['flows', '#/flows', count]);
    window.history.forward();
    await settle();
    expect([nav().activeSessionId, nav().activeSessionTab, at(), entries()]).toEqual(['ses_1', 'board', '#/session/ses_1/board', count]);
    window.history.go(-2);
    await settle();
    // The first entry had no hash: that is Home too, and it is left as it was.
    expect([nav().activePage, nav().activeSessionId, at(), entries()]).toEqual(['home', null, '', count]);
  });

  it('keeps the place when a leave guard refuses Back, asks again on the next Back, and leaves once allowed', async () => {
    start();
    nav().setActivePage('settings');
    await settle();
    let asked = 0;
    const held: { leave: (() => void) | null } = { leave: null };
    nav().setBeforeLeaveGuard((proceed) => { asked += 1; held.leave = proceed; return false; });
    window.history.back();
    await settle();
    expect([nav().activePage, at(), asked]).toEqual(['settings', '#/settings', 1]);
    window.history.back();
    await settle();
    expect([nav().activePage, at(), asked]).toEqual(['settings', '#/settings', 2]);
    // The person chose to leave: the place and the address move together.
    held.leave?.();
    await settle();
    expect([nav().activePage, at()]).toEqual(['home', '#/']);
  });

  it('opens the place of the address on start: a pasted session view, an unknown view, an unknown page', () => {
    window.history.replaceState(null, '', '/#/session/ses_9/timeline');
    start();
    expect([nav().activePage, nav().activeSessionId, nav().activeSessionTab]).toEqual(['home', 'ses_9', 'timeline']);
    stop?.();

    nav().resetNavigation();
    window.history.replaceState(null, '', '/#/session/ses_9/retrospective');
    const count = entries();
    start();
    expect([nav().activeSessionTab, at(), entries()]).toEqual(['summary', '#/session/ses_9/summary', count]);
    stop?.();

    nav().resetNavigation();
    window.history.replaceState(null, '', '/#/nowhere');
    start();
    expect([nav().activePage, at(), entries()]).toEqual(['home', '#/', count]);
    stop?.();

    window.history.replaceState(null, '', '/#/agents/codex');
    start();
    expect([nav().activePage, nav().activeHarnessId]).toEqual(['agents', 'codex']);
  });

  it('leaves the start screen alone when the address names no place', () => {
    nav().setActivePage('dashboard');
    window.history.replaceState(null, '', '/');
    const count = entries();
    start();
    expect([nav().activePage, at(), entries()]).toEqual(['dashboard', '#/dashboard', count]);
  });

  it('follows an edited hash, ignores an in-page link, and stops when told', async () => {
    start();
    // An old Watch address lands on Sessions, and the address says so.
    window.location.hash = '#/watch';
    await settle();
    expect([nav().activePage, at()]).toEqual(['sessions', '#/sessions']);
    window.location.hash = '#main-content';
    await settle();
    expect(nav().activePage).toBe('sessions');
    stop?.();
    stop = null;
    nav().setActivePage('flows');
    await settle();
    expect(at()).toBe('#main-content');
  });
});
