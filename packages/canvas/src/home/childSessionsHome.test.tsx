import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChildSessionLink, Project, Session } from '@prometheon/contracts';
import { createSpec002ApiClient, createSpec003ApiClient, useAttentionStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { WorkspacePages } from '../pages/WorkspacePages';
import { createDefaultPluginRegistry } from '../registry';
import { ProjectSessionsTab } from '../workspace/ProjectSessionsTab';
import { HomeOverviewPage } from './HomeOverviewPage';
import { NeedsYouSection } from './NeedsYouSection';

const PROJECT: Project = {
  id: 'prj_1', name: 'calc', description: '', root_path: '/tmp/calc', asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available: true,
};
const link = (parent: string, depth: number, path: string[]): ChildSessionLink => ({
  parent_session_id: parent, top_session_id: 'ses_top', parent_node_id: 'n_art', parent_run_key: `s=${parent}/n=n_art`, attempt: 1, depth, session_path: path, start_commits: {},
});
const at = (ms: number): Partial<Session> => ({ created_at_utc_ms: ms, updated_at_utc_ms: ms });
const TOP = makeSession({ id: 'ses_top', title: 'Game', project_id: 'prj_1', project_name: 'calc', status: 'Running', ...at(10) });
const KID = makeSession({ id: 'ses_kid', title: 'Art', project_id: 'prj_1', project_name: 'calc', status: 'Running', ...at(20), child_of: link('ses_top', 1, ['ses_top']) });
const GRAND = makeSession({ id: 'ses_grand', title: 'Pixels', project_id: 'prj_1', project_name: 'calc', status: 'NeedsYou', ...at(30), child_of: link('ses_kid', 2, ['ses_top', 'ses_kid']) });
const ALONE = makeSession({ id: 'ses_alone', title: 'Solo', project_id: 'prj_1', project_name: 'calc', status: 'Paused', ...at(5) });
const ALL = [GRAND, TOP, KID, ALONE];
const item = (over: Partial<AttentionRow>): AttentionRow => ({
  id: 'att_1', kind: 'AgentQuestion', session_id: 'ses_kid', session_title: 'Art', project_id: 'prj_1', project_name: 'calc',
  sentence: 'Art asks a question', action_label: 'Answer', waiting_since_utc_ms: Date.now(), ...over,
});
const FORBIDDEN = /#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i;
const idsOf = (prefix: string): string[] =>
  [...document.querySelectorAll(`[data-testid^="${prefix}"]`)].map((el) => (el.getAttribute('data-testid') ?? '').slice(prefix.length));

function renderPage(activePage: 'dashboard' | 'watch'): void {
  render(
    <WorkspacePages
      activePage={activePage} activeProject={undefined} savedFlows={[]} spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
      registry={createDefaultPluginRegistry()} onOpenFlows={vi.fn()} onOpenWatch={vi.fn()} onSelectFlow={vi.fn()}
      onSelectWorkspaceProject={vi.fn()} onRunSingleAgentFlow={vi.fn()}
    />,
  );
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', () => Promise.resolve(new Response('[]')));
  useSessionStore.getState().reset();
  useAttentionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});
afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  useAttentionStore.getState().reset();
  vi.unstubAllGlobals();
});

describe('sessions inside on Home and in the session lists (1440x900)', () => {
  it('Home lists top sessions only, each with how many sessions are inside it and how many of them wait', () => {
    // The kid waits by an item of "Needs you"; the grandchild by its own status.
    useAttentionStore.setState({ items: [item({})], notices: [], activity: [], loaded: true });
    // A running top session is listed under Running now only; one that waits stays under Continue.
    const sessions = ALL.map((s) => (s.id === 'ses_top' ? { ...s, status: 'NeedsYou' as const } : s));
    render(<HomeOverviewPage sessions={sessions} agents={[]} projects={[PROJECT]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    expect(idsOf('home-continue-card-').sort()).toEqual(['ses_alone', 'ses_top']);
    const inside = screen.getByTestId('home-continue-inside-ses_top');
    expect(inside.textContent).toBe('2 inside · 2 waiting');
    expect(inside.className).toContain('tabular-nums');
    expect(screen.queryByTestId('home-continue-inside-ses_alone')).toBeNull();
    // The project's latest session is a top one, though a session inside moved last.
    expect(screen.getByTestId('project-card-prj_1').textContent).toContain('Game · ');
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN);
  });

  it('"Needs you" names the path to a session inside, an ancestor it was not given as "…", and opens that session, read first', async () => {
    const getSession = vi.fn(async (_id: string) => GRAND);
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), getSession } });
    useAttentionStore.setState({
      items: [
        item({ id: 'att_grand', session_id: 'ses_grand', session_title: 'Pixels', top_session_id: 'ses_top', session_path_titles: ['Game', '…'] }),
        item({ id: 'att_top', session_id: 'ses_top', session_title: 'Game' }),
      ],
      notices: [], activity: [], loaded: true,
    });
    const onOpenSession = vi.fn();
    render(<NeedsYouSection sessions={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} />);
    const child = screen.getByTestId('attention-item-att_grand');
    expect(child.textContent).toContain('calc · Game › … › Pixels · ');
    expect(screen.getByTestId('attention-item-att_top').textContent).toContain('calc · Game · ');
    expect(child.textContent).not.toContain('ses_');
    fireEvent.click(within(child).getByText('Answer'));
    await waitFor(() => { expect(onOpenSession).toHaveBeenCalledWith('ses_grand'); });
    expect(getSession).toHaveBeenCalledWith('ses_grand');
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_grand']);
    // A top session, or one the list holds, opens at once.
    fireEvent.click(within(screen.getByTestId('attention-item-att_top')).getByText('Answer'));
    expect(onOpenSession).toHaveBeenLastCalledWith('ses_top');
    expect(getSession).toHaveBeenCalledTimes(1);
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN);
  });

  it.each([
    ['the project sessions tab', (): void => { render(<ProjectSessionsTab project={PROJECT} sessions={ALL} agents={[]} />); }, 'project-session', ['ses_top', 'ses_alone']],
    ['the dashboard', (): void => { renderPage('dashboard'); }, 'dashboard-session', ['ses_top', 'ses_alone']],
    ['the watch page', (): void => { renderPage('watch'); }, 'watch-session', ['ses_top']],
  ])('%s lists top sessions; "N inside" shows the sessions inside under their top, and hides them again', async (_name, draw, prefix, tops) => {
    useSessionStore.getState().setSessions(ALL);
    draw();
    const toggle = await screen.findByTestId(`${prefix}-inside-ses_top`);
    expect(idsOf(`${prefix}-row-`)).toEqual(tops);
    expect(toggle.textContent).toBe('2 inside · 1 waiting');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByTestId(`${prefix}-inside-ses_alone`)).toBeNull();
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(idsOf(`${prefix}-row-`)).toEqual([tops[0], 'ses_kid', 'ses_grand', ...tops.slice(1)]);
    const inset = (id: string): string => screen.getByTestId(`${prefix}-row-${id}`).outerHTML;
    expect(inset('ses_kid')).toContain('pl-10');
    expect(inset('ses_grand')).toContain('pl-16');
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN);
    fireEvent.click(toggle);
    expect(idsOf(`${prefix}-row-`)).toEqual(tops);
  });
});
