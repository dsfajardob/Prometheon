import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useDisclaimerStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { GLOSSARY_TERMS, TermHint } from '@prometheon/ui';
import { FlowWorkbench } from '../FlowWorkbench';
import { openKeyboardShortcuts } from '../search/KeyboardShortcutsModal';
import { filterGlossaryTerms } from './GlossaryPage';

const BASE = 'http://127.0.0.1:4310';
const SESSION = makeSession({ id: 'ses_glossary' });

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

/** The shell with a session screen that holds one term hint, as HELP-03's screens will. */
async function renderShell(): Promise<void> {
  render(<FlowWorkbench apiBaseUrl={BASE} renderSessionWorkspace={() => <p>One <TermHint term="round" /> at a time.</p>} />);
  await flush();
}

/** The Glossary page is open with `termId` focused and marked. */
function expectTermShown(termId: string): void {
  expect(screen.getByTestId('page-glossary')).toBeTruthy();
  expect(screen.getAllByRole('heading', { level: 1 }).map((h) => h.textContent)).toEqual(['Glossary']);
  const row = screen.getByTestId(`glossary-term-${termId}`);
  expect(document.activeElement).toBe(row);
  expect(row.getAttribute('data-current')).toBe('true');
}

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('no daemon in tests')));
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setSessions([]);
  useDisclaimerStore.setState({ promptOpen: false, view: null });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('Glossary page and Help menu at 1440x900 (HELP-02)', () => {
  it('lists every term, searches label and explanation, and sits in the shell main with one h1', async () => {
    expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
    await renderShell();
    act(() => { useNavigationStore.getState().setActivePage('glossary'); });
    const page = screen.getByTestId('page-glossary');
    expect(page.closest('main')?.id).toBe('main-content');
    expect(page.querySelector('main')).toBeNull();
    expect(screen.getByTestId('glossary-list').children).toHaveLength(Object.keys(GLOSSARY_TERMS).length);
    for (const [query, includes, excludes] of [['loop', 'round', 'card'], ['pass through', 'round', 'loop'], ['zzz', null, 'flow']] as const) {
      fireEvent.change(screen.getByTestId('glossary-search'), { target: { value: query } });
      const ids = filterGlossaryTerms(query).map((t) => t.id);
      if (includes !== null) expect(screen.getByTestId(`glossary-term-${includes}`)).toBeTruthy();
      else expect(screen.getByTestId('glossary-empty')).toBeTruthy();
      expect(ids).not.toContain(excludes);
      expect(screen.queryByTestId(`glossary-term-${excludes}`)).toBeNull();
    }
  });

  it('a term hint Learn more opens the Glossary at that term, clearing the search', async () => {
    await renderShell();
    act(() => { useNavigationStore.getState().setActivePage('glossary'); });
    fireEvent.change(screen.getByTestId('glossary-search'), { target: { value: 'zzz' } });
    act(() => { useSessionStore.getState().setSessions([SESSION]); useNavigationStore.getState().openSession(SESSION.id); });
    fireEvent.focus(screen.getByTestId('term-hint-round'));
    fireEvent.click(screen.getByTestId('term-hint-round-learn-more'));
    await flush();
    expectTermShown('round');
    expect(window.location.search).toBe('');
  });

  it('the palette lists each term and opens it on the Glossary', async () => {
    await renderShell();
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.change(await screen.findByTestId('global-command-input'), { target: { value: 'worktree' } });
    expect(screen.getByTestId('palette-entry-glossary-worktree').textContent).toContain('Glossary: Worktree');
    fireEvent.click(screen.getByTestId('palette-entry-glossary-worktree'));
    await flush();
    expectTermShown('worktree');
  });

  it('the Help menu opens the Glossary, the execution disclaimer and the keyboard shortcuts', async () => {
    await renderShell();
    const pick = (item: string): void => {
      fireEvent.click(screen.getByTestId('nav-help-menu'));
      fireEvent.click(screen.getByTestId(item));
    };
    pick('help-menu-glossary');
    expect(useNavigationStore.getState().activePage).toBe('glossary');
    expect(screen.getByTestId('page-glossary')).toBeTruthy();
    pick('help-menu-disclaimer');
    expect(useDisclaimerStore.getState().promptOpen).toBe(true);
    expect(await screen.findByTestId('execution-disclaimer-dialog')).toBeTruthy();
    act(() => { useDisclaimerStore.getState().closePrompt(); });
    pick('help-menu-shortcuts');
    // The shell's one list: the footer asks for it, it draws no second one.
    expect(screen.getAllByTestId('keyboard-shortcuts-modal')).toHaveLength(1);
    fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
    await flush();
    expect(screen.queryByTestId('keyboard-shortcuts-modal')).toBeNull();
    act(() => { openKeyboardShortcuts(); });
    expect(screen.getAllByTestId('keyboard-shortcuts-modal')).toHaveLength(1);
  });
});
