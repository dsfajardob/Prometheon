import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FolderDeliveryStatus, LinkedFolder, Project, Session, SessionStatus, SessionSummaryReport, SessionViewTab, SummaryDelivery } from '@prometheon/contracts';
import { computeContinueSessions, createSpec003ApiClient, createStarterAgents, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { ProjectSessionsTab } from '../workspace/ProjectSessionsTab';
import { SessionWorkspace } from './index';

// One state, one word and one colour on every screen; one delivery, the same answer in the header
// and on the Summary (1440x900 baseline).

const FOLDER: LinkedFolder = {
  id: 'fld_main', path: '/Users/dev/site', label: 'Site', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true,
  git_branch: 'main', description: '', is_git_repo: true, link_status: 'Ready',
};
const PROJECT: Project = {
  id: 'prj_site', name: 'Site', description: '', root_path: '/Users/dev/site', asset_output_subdir: 'assets', linked_folders: [FOLDER],
  core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const NOW = 1_800_000_000_000;

const STATUSES: readonly SessionStatus[] = [
  'Running', 'NeedsYou', 'BlockedNeedsYou', 'BetweenRounds', 'Pausing', 'Paused', 'Failed', 'Completed', 'Stopped', 'StoppedAtLimit', 'Cancelled',
];

function inProject(id: string, status: SessionStatus, minutesAgo: number, overrides: Partial<Session> = {}): Session {
  return makeSession({
    id, title: `${status} session`, status, project_id: PROJECT.id, project_name: PROJECT.name,
    created_at_utc_ms: NOW - 120 * 60_000, updated_at_utc_ms: NOW - minutesAgo * 60_000, ...overrides,
  });
}

function showHome(sessions: readonly Session[]): void {
  render(
    <HomeOverviewPage
      sessions={sessions} agents={[]} projects={[PROJECT]} onOpenSession={vi.fn()} onOpenProject={vi.fn()}
      onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn().mockResolvedValue(true)}
    />,
  );
}

/** The status colour a class list draws (`bg-status-running` reads `running`); null when it draws none. */
function statusColour(className: string): string | null {
  return /\bstatus-(idle|running|success|warning|error|accent)\b/u.exec(className)?.[1] ?? null;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
  useProjectStore.getState().reset();
});

describe('a session state is said and coloured one way', () => {
  it("Home's dot and the Sessions tab's badge give each state the same colour, and only a running session pulses", () => {
    const sessions = STATUSES.map((status, i) => inProject(`ses_${status}`, status, i + 1));
    showHome(sessions);
    fireEvent.click(screen.getByTestId('home-history-show'));
    const homeDots = new Map(STATUSES.map((status) => {
      const dot = screen.getByTestId(`home-history-row-ses_${status}`).querySelector('span.rounded-full');
      return [status, dot?.getAttribute('class') ?? ''] as const;
    }));
    cleanup();

    render(<ProjectSessionsTab project={PROJECT} sessions={sessions} agents={[]} />);
    for (const status of STATUSES) {
      const home = homeDots.get(status) ?? '';
      const badge = screen.getByTestId(`project-session-status-ses_${status}`).getAttribute('class') ?? '';
      // A quiet badge (no status colour) stands beside an idle dot.
      expect(statusColour(home), status).toBe(statusColour(badge) ?? 'idle');
      expect(home.includes('animate-pulse'), status).toBe(status === 'Running');
    }
    expect(statusColour(homeDots.get('Running') ?? '')).toBe('running');
  });

  it('the lists say Finished, Needs you and Stopped at a limit, never the engine value', () => {
    const sessions = [inProject('ses_done', 'Completed', 1), inProject('ses_block', 'BlockedNeedsYou', 2), inProject('ses_limit', 'StoppedAtLimit', 3)];
    render(<ProjectSessionsTab project={PROJECT} sessions={sessions} agents={[]} />);
    expect(screen.getByTestId('project-session-status-ses_done').textContent).toBe('Finished');
    expect(screen.getByTestId('project-session-status-ses_block').textContent).toBe('Needs you');
    expect(screen.getByTestId('project-session-status-ses_limit').textContent).toBe('Stopped at a limit');
  });

  it("a Continue row's step dots name the step's state in words", () => {
    const waiting = inProject('ses_wait', 'NeedsYou', 1, {
      active_turn_id: 'trn_review',
      turns: [makeTurn({ id: 'trn_build', title: 'Build', status: 'Done' }), makeTurn({ id: 'trn_review', title: 'Review', status: 'WaitingForYou' })],
    });
    showHome([waiting]);
    expect(screen.getByTestId('continue-turn-dot-ses_wait-trn_build').getAttribute('title')).toBe('Build (Done)');
    expect(screen.getByTestId('continue-turn-dot-ses_wait-trn_review').getAttribute('title')).toBe('Review (Waits for you)');
  });
});

describe('Continue lists only the sessions that can go on', () => {
  it('leaves a cancelled session out and keeps a failed, a paused and a waiting one', () => {
    const cancelled = inProject('ses_cancel', 'Cancelled', 1);
    const failed = inProject('ses_fail', 'Failed', 2);
    const paused = inProject('ses_pause', 'Paused', 3);
    const waiting = inProject('ses_wait', 'NeedsYou', 4);
    expect(computeContinueSessions([cancelled, failed, paused, waiting]).map((s) => s.id)).toEqual(['ses_wait', 'ses_fail', 'ses_pause']);
  });

  it('on Home, a cancelled session is in the history, not under Continue', () => {
    showHome([inProject('ses_cancel', 'Cancelled', 1), inProject('ses_fail', 'Failed', 2)]);
    const section = screen.getByTestId('home-section-continue');
    expect(within(section).getByTestId('home-continue-card-ses_fail')).toBeTruthy();
    expect(within(section).queryByTestId('home-continue-card-ses_cancel')).toBeNull();
    fireEvent.click(screen.getByTestId('home-history-show'));
    expect(screen.getByTestId('home-history-row-ses_cancel')).toBeTruthy();
  });
});

describe("the header's delivery chip and the Summary agree", () => {
  const DELIVERY = { target_branch: 'main', folder_id: FOLDER.id, delivered_head: 'b2c3d4', delivered_at_utc_ms: NOW - 60_000, taken_back: false };
  const finished = makeSession({
    id: 'ses_dlv', project_id: PROJECT.id, project_name: PROJECT.name, status: 'Completed', title: 'Launch page',
    folder_bindings: [{ folder_id: FOLDER.id, target_branch: 'main', session_branch: 'prometheon/session-1a2b3c4d' }],
    turns: [makeTurn({ id: 'trn_build', title: 'Build', status: 'Done', ended_at_utc_ms: NOW - 120_000 })],
    cards: [makeCard({ id: 'crd_a', session_id: 'ses_dlv', code: 'K-1', column: 'Done' })],
    created_at_utc_ms: NOW - 600_000, updated_at_utc_ms: NOW - 60_000,
  });
  const report = (deliveries: readonly SummaryDelivery[]): SessionSummaryReport => ({
    session_id: finished.id, title: finished.title, brief: '', status: 'Completed', completed_cards: [], outputs: [],
    changes: { files: [], insertions: 0, deletions: 0 }, disagreements: [], send_backs: [], fallbacks: [], unfinished: [], deliveries: [...deliveries], images: [],
    // Drawn only from the daemon's summary: the sign that it is in.
    agents: [{ agent_name: 'Coder', runs: 1, tokens: 1_200, duration_ms: 60_000 }],
  });
  const folder = (delivered: FolderDeliveryStatus['delivered'], changeSets: readonly string[] = []): FolderDeliveryStatus => ({
    folder_id: FOLDER.id, delivered, undelivered: [], ...(changeSets.length > 0 ? { delivered_change_sets: [...changeSets] } : {}), unverified_by_integration: false,
  });

  function Workspace(): ReactElement {
    const [tab, setTab] = useState<SessionViewTab>('summary');
    const session = useSessionStore((s) => s.sessions.find((x) => x.id === finished.id)) ?? finished;
    return <SessionWorkspace session={session} activeTab={tab} agents={createStarterAgents(NOW)} onChangeTab={setTab} onBackToHome={() => {}} />;
  }

  /** One daemon: what the delivery status says and what the summary lists come from the same fixture. */
  function serve(folders: readonly FolderDeliveryStatus[], deliveries: readonly SummaryDelivery[]): void {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(finished), { status: 200, headers: { 'Content-Type': 'application/json' } }))));
    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      connectSessionEvents: () => () => {},
      getDeliveryStatus: () => Promise.resolve([...folders]),
      getSessionSummary: () => Promise.resolve({ report: report(deliveries), markdown: '' }),
    });
  }

  beforeEach(() => {
    useProjectStore.setState({ projects: [PROJECT] });
    useSessionStore.getState().setSessions([finished]);
  });

  it.each([
    ['nothing delivered', [folder([])], [], 'Not delivered', false],
    ['one card delivered', [folder(['crd_a'])], [DELIVERY], 'Delivered · 1 card', true],
    ['one step change delivered without a card', [folder([], ['chs_1'])], [DELIVERY], 'Delivered · 1 step change', true],
  ] as const)('%s', async (_name, folders, deliveries, headerWords, delivered) => {
    serve(folders, deliveries);
    render(<Workspace />);
    await waitFor(() => { expect(useSessionStore.getState().deliveries[finished.id]?.folders).toHaveLength(1); });
    await screen.findByTestId('summary-agents');

    const header = screen.getByTestId('session-delivery-trigger').textContent ?? '';
    const summaryLine = screen.queryByTestId(`summary-outcome-delivered-${FOLDER.id}`)?.textContent ?? null;
    expect(header).toContain(headerWords);
    expect(summaryLine).toBe(delivered ? 'Delivered to main' : null);
    // The two never disagree: the header says delivered exactly when the Summary names a branch.
    expect(!header.includes('Not delivered')).toBe(summaryLine !== null);
  });
});
