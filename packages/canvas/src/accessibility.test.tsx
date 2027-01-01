import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Project } from '@prometheon/contracts';
import { PROJECT_WORKSPACE_TABS, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { AppPage } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { MAIN_CONTENT_ID, THEME_STORAGE_KEY } from '@prometheon/ui';
import { auditAccessibility, seriousFindings, tabOrder } from './__tests__/accessibilityAudit';
import { FlowWorkbench } from './FlowWorkbench';
import { SessionGraphView } from './session/SessionGraphView';

const BASE = 'http://127.0.0.1:4310';

const PROJECT: Project = {
  id: 'prj_a11y', name: 'a11y-project', description: '', root_path: '/Users/dev/a11y', asset_output_subdir: 'outputs',
  linked_folders: [{ id: 'fld_a11y', path: '/Users/dev/a11y', label: 'Primary', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', description: '' }],
  core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const SESSION = makeSession({ id: 'ses_a11y', turns: [makeTurn({ id: 'trn_a11y', session_id: 'ses_a11y', title: 'Plan the work' })] });

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

const go = (page: AppPage, readyTestId?: string) => async (): Promise<void> => {
  act(() => { useNavigationStore.getState().setActivePage(page); });
  if (readyTestId !== undefined) await screen.findByTestId(readyTestId);
  await flush();
};

/** Each screen of the app and how to reach it from a fresh shell. */
const SCREENS: readonly (readonly [string, () => Promise<void>])[] = [
  ['Home', go('home', 'home-overview-page')],
  ['Projects directory', go('projects', 'projects-directory')],
  ['Flows directory', go('flows', 'flows-overview-page')],
  ['Dedicated flow editor', async () => { await go('flows', 'flows-overview-page')(); fireEvent.click(await screen.findByTestId('flows-create-new')); await screen.findByTestId('dedicated-flow-graph-view'); await flush(); }],
  ['Session workspace', async () => { act(() => { useSessionStore.getState().setSessions([SESSION]); useNavigationStore.getState().openSession(SESSION.id); }); await screen.findByTestId('session-workspace'); await flush(); }],
  // The project workspace's tabs are one screen: each is checked on its own under the dedicated Projects page.
  ...PROJECT_WORKSPACE_TABS.map((tab) => [`Project workspace (${tab})`, async (): Promise<void> => {
    act(() => { useProjectStore.setState({ projects: [PROJECT], activeProjectId: PROJECT.id, activeTab: tab }); useNavigationStore.getState().setActivePage('projects'); });
    const view = await screen.findByTestId('project-workspace-view');
    await flush();
    expect(view.getAttribute('data-active-tab')).toBe(tab);
  }] as const),
  ['Sessions', go('sessions', 'page-sessions')],
  ['Agents', go('agents', 'agents-tab')],
  ['Library', go('library', 'page-library')],
  ['Search', go('search', 'page-search')],
  ['Plans', go('plans', 'page-plans')],
  ['Glossary', go('glossary', 'page-glossary')],
  ['Settings', go('settings', 'page-settings')],
  ['Compare sessions', go('compare', 'page-compare')],
];

beforeEach(() => {
  // No daemon: every request fails at once, as when it is not running.
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('no daemon in tests')));
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setSessions([]);
  useProjectStore.setState({ projects: [], activeProjectId: null });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); document.documentElement.classList.remove('dark'); });

describe('accessibility at 1440x900 (ACCESS-03)', () => {
  for (const theme of ['light', 'dark'] as const) {
    it(`every screen has one main, one h1, named controls and a working Tab order (${theme})`, async () => {
      expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
      window.localStorage.setItem(THEME_STORAGE_KEY, theme);
      render(<FlowWorkbench apiBaseUrl={BASE} />);
      await flush();
      expect(document.documentElement.classList.contains('dark')).toBe(theme === 'dark');
      const failures: string[] = [];
      for (const [name, open] of SCREENS) {
        await open();
        for (const f of seriousFindings(auditAccessibility(document))) failures.push(`${name}: ${f.rule} ${f.message} ${f.element}`);
        // Keyboard traversal: every stop of the Tab order takes the focus, and the skip link comes first.
        const order = tabOrder(document);
        expect(order[0]?.textContent).toBe('Skip to content');
        for (const el of order) { act(() => { el.focus(); }); if (document.activeElement !== el) failures.push(`${name}: Tab stop does not take the focus ${el.outerHTML.slice(0, 80)}`); }
      }
      expect(failures).toEqual([]);
    }, 60_000);
  }

  it('a page that crashed keeps one main and one h1: its sentence', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const Boom = (): ReactElement => { throw new Error('page broke'); };
    render(<FlowWorkbench apiBaseUrl={BASE} renderSessionWorkspace={() => <Boom />} />);
    await flush();
    act(() => { useSessionStore.getState().setSessions([SESSION]); useNavigationStore.getState().openSession(SESSION.id); });
    await flush();
    expect(screen.getByTestId('page-error-boundary')).toBeTruthy();
    expect(seriousFindings(auditAccessibility(document))).toEqual([]);
    expect(document.querySelector('h1')?.textContent).toBe('Something went wrong on this screen.');
  });

  it('the skip link moves the focus into the one main landmark', async () => {
    render(<FlowWorkbench apiBaseUrl={BASE} />);
    await flush();
    const mains = document.querySelectorAll('main');
    expect(mains).toHaveLength(1);
    fireEvent.click(screen.getByText('Skip to content'));
    expect(document.activeElement?.id).toBe(MAIN_CONTENT_ID);
    expect(document.activeElement?.tagName).toBe('MAIN');
  });

  it('session list rows take the focus, open on Enter and Space, and show the list focus ring', () => {
    const onSelectTurn = vi.fn();
    render(<SessionGraphView session={SESSION} agents={[]} selectedTurnId={null} onSelectTurn={onSelectTurn} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'List' }));
    const row = screen.getByTestId('session-graph-list-row-trn_a11y');
    expect(row.tabIndex).toBe(0);
    expect(row.className).toContain('focus-visible:ring-2 focus-visible:ring-ring/50');
    expect(tabOrder(document)).toContain(row);
    for (const key of ['Enter', ' ', 'a']) fireEvent.keyDown(row, { key });
    expect(onSelectTurn.mock.calls).toEqual([['trn_a11y'], ['trn_a11y']]);
  });

  it('reports a second main, a missing h1, nameless buttons and a control taken out of the Tab order, but not hidden stand-ins', () => {
    document.body.innerHTML = `<main id="${MAIN_CONTENT_ID}"><main></main><button type="button"></button><a href="#x" tabindex="-1">Go</a><div role="tablist"><button type="button" role="tab" tabindex="-1">Tab</button></div><input type="file" class="hidden"><input type="file" class="sr-only" tabindex="-1" aria-hidden="true"><button type="button" class="hidden md:flex"></button></main>`;
    const rules = seriousFindings(auditAccessibility(document)).map((f) => `${f.rule} ${f.element}`);
    expect(rules).toEqual(['main-landmark (screen)', 'single-h1 (screen)', 'accessible-name button', 'keyboard-reachable a "Go"', 'accessible-name button']);
    document.body.innerHTML = '';
  });

  it('asks a disabled control for its reason even inside an open overlay', () => {
    document.body.innerHTML = `<main id="${MAIN_CONTENT_ID}"><h1>Screen</h1><div role="dialog" data-state="open"><button type="button" disabled>Run</button></div><span title="Nothing to run"><button type="button" disabled>Stop</button></span></main>`;
    const minor = auditAccessibility(document).filter((f) => f.message === 'disabled control gives no reason').map((f) => f.element);
    expect(minor).toEqual(['button "Run"']);
    document.body.innerHTML = '';
  });
});
