import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeliveryWaitInfo, FailureInfo, FolderDeliveryStatus, LinkedFolder, OpenOutcome, OpenRequest, Project, Session, SessionSummaryReport, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { DeliveryActionResult } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { SummaryOutcome } from './SummaryOutcome';
import { SummaryView } from './SummaryView';

const ROOT = '/Users/dev/site';
const FOLDER: LinkedFolder = {
  id: 'fld_root', path: ROOT, label: 'Project Root', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true,
  description: '', is_git_repo: true, link_status: 'Ready',
};
const PROJECT: Project = {
  id: 'prj_site', name: 'Site', description: '', root_path: ROOT, asset_output_subdir: 'assets', linked_folders: [FOLDER],
  core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const START = 1_800_000_000_000;
const BRANCH = 'prometheon/session-1a2b3c4d';

function session(overrides: Partial<Session> = {}): Session {
  return makeSession({
    id: 'ses_out', project_id: 'prj_site', project_name: 'Site', brief: 'Build the launch page.', status: 'Completed',
    created_at_utc_ms: START,
    folder_bindings: [{ folder_id: 'fld_root', target_branch: 'main', session_branch: BRANCH }],
    turns: [makeTurn({ id: 'trn_build', title: 'Build', status: 'Done', ended_at_utc_ms: START + 12 * 60_000 })],
    ...overrides,
  });
}

function report(deliveries: SessionSummaryReport['deliveries'] = []): SessionSummaryReport {
  return {
    session_id: 'ses_out', title: 't', brief: 'b', status: 'Completed', completed_cards: [], outputs: [],
    changes: { files: [], insertions: 0, deletions: 0 }, disagreements: [], send_backs: [], fallbacks: [], agents: [],
    unfinished: [], deliveries, images: [],
  };
}

const waitingFor = (wait: DeliveryWaitInfo): FolderDeliveryStatus => ({
  folder_id: 'fld_root', delivered: [], undelivered: [], undelivered_change_sets: ['chs_1'], waiting: wait, unverified_by_integration: false,
});

function setDelivery(folders: readonly FolderDeliveryStatus[] | null): void {
  useSessionStore.setState({ deliveries: { ses_out: { folders, error: null, notice: null, busy: false } } });
}

type Open = (request: OpenRequest) => Promise<OpenOutcome>;
const opened: Open = () => Promise.resolve({ outcome: 'opened' });

function show(s: Session, options: { readonly report?: SessionSummaryReport | null; readonly open?: Open | null } = {}): void {
  const open = options.open === undefined ? opened : options.open;
  render(<SummaryOutcome session={s} report={options.report ?? null} platformClient={open === null ? null : { open }} />);
}

const stateText = (): string | null => screen.queryByTestId('summary-outcome-state')?.textContent ?? null;

const realDeliver = useSessionStore.getState().deliverSession;

beforeEach(() => {
  useProjectStore.setState({ projects: [PROJECT] });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useProjectStore.setState({ projects: [] });
  useSessionStore.setState({ deliveries: {}, sessions: [], client: null, deliverSession: realDeliver });
});

describe('SummaryOutcome: the state in words (1440x900)', () => {
  it('says how long a finished session took', () => {
    show(session());
    expect(stateText()).toBe('Finished in 12 min 0 s');
  });

  it('says the person stopped it, and where when they stopped it at a step', () => {
    show(session({ status: 'Stopped', stop: { cause: { cause: 'user', when: 'now' }, round: 1, reason: 'Stopped by you.', at_utc_ms: START } }));
    expect(stateText()).toBe('Stopped by you');
    cleanup();
    show(session({ status: 'Stopped', stop: { cause: { cause: 'gate' }, round: 1, turn_id: 'trn_build', reason: "Stopped at 'Build'.", at_utc_ms: START } }));
    expect(stateText()).toBe('Stopped by you at Build');
  });

  it('says it stopped at its round limit, the cards left and the one QA did not pass, never the engine word', () => {
    // As the night's threejs run ended: no stop record, two cards done, QA's last verdict on the Integration card rejected.
    const cards = [
      makeCard({ code: 'C1', column: 'Done', qa_passed: false }),
      makeCard({ code: 'C2', column: 'Done', qa_passed: false }),
      makeCard({ code: 'C3', column: 'Backlog' }),
      makeCard({ code: 'C-1', title: 'Integration, round 1', column: 'Backlog', qa_passed: false, qa_not_passed_flag: true }),
    ];
    show(session({ status: 'StoppedAtLimit', cards }));
    expect(stateText()).toBe('Stopped at its round limit');
    expect(screen.getByTestId('summary-outcome-detail').textContent).toBe('2 of 4 cards were done · QA did not pass C-1 (Integration, round 1)');
    expect(screen.getByTestId('summary-outcome').textContent).not.toContain('StoppedAtLimit');
  });

  it('says a cancelled session was cancelled, with the cards it left', () => {
    show(session({ status: 'Cancelled', cards: [makeCard({ code: 'K-1', column: 'Done' }), makeCard({ code: 'K-2', column: 'Backlog' })] }));
    expect(stateText()).toBe('Cancelled by you');
    expect(screen.getByTestId('summary-outcome-detail').textContent).toBe('1 of 2 cards were done');
  });

  it('names the limit that stopped a session that repeats', () => {
    show(session({ status: 'StoppedAtLimit', stop: { cause: { cause: 'limit', kind: 'token_budget' }, round: 3, reason: 'Limit of 50,000 tokens reached.', at_utc_ms: START } }));
    expect(stateText()).toBe('Stopped at its token limit');
  });

  it('says it waits for the person, at the step that waits', () => {
    show(session({ status: 'NeedsYou', turns: [makeTurn({ id: 'trn_w', title: 'Write', status: 'WaitingForYou' })] }));
    expect(stateText()).toBe('Needs you at Write');
    expect(screen.getByTestId('summary-outcome-state').getAttribute('data-tone')).toBe('warning');
  });

  it('draws no reason for a failure: nothing at all under the failure banner, the step alone without one', () => {
    const turns = [makeTurn({ id: 'trn_b', title: 'Build', status: 'Failed', activity: [{ id: 'a', text: 'harness node agent-build exited with status 1', timestamp_utc_ms: START }] })];
    // The step's failure record is what the session's failure banner shows, with its reason and Try again.
    const failure: FailureInfo = { kind: 'cli_exit', summary: 'The CLI exited with status 1.', retryable: true, at_utc_ms: START };
    show(session({ status: 'Failed', turns: turns.map((turn) => ({ ...turn, failure })) }));
    expect(stateText()).toBeNull();
    expect(screen.getByTestId('summary-outcome').textContent).not.toContain('status 1');
    expect(screen.queryByTestId('summary-deliver-now')).toBeNull();
    cleanup();
    show(session({ status: 'Failed', turns }));
    expect(stateText()).toBe('Failed at Build');
    expect(screen.getByTestId('summary-outcome').textContent).not.toContain('exited');
  });
});

describe('SummaryOutcome: where the work is', () => {
  it('shows the branch and copies its name', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    show(session());
    expect(screen.getByTestId('summary-outcome-branch-fld_root').textContent).toBe(BRANCH);
    fireEvent.click(screen.getByTestId('summary-copy-branch-fld_root'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledWith(BRANCH); });
    await waitFor(() => { expect(screen.getByTestId('summary-copy-branch-fld_root').getAttribute('title')).toBe('Copied'); });
  });

  it('draws no branch line for a folder without Git or when no branch is known', () => {
    useProjectStore.setState({ projects: [{ ...PROJECT, linked_folders: [{ ...FOLDER, is_git_repo: false, link_status: 'NonGit' }] }] });
    show(session());
    expect(screen.getByTestId('summary-outcome-folder-fld_root')).toBeTruthy();
    expect(screen.queryByTestId('summary-outcome-branch-fld_root')).toBeNull();
    cleanup();
    useProjectStore.setState({ projects: [PROJECT] });
    show(session({ folder_bindings: [{ folder_id: 'fld_root', target_branch: 'main', session_branch: null }] }));
    expect(screen.queryByTestId('summary-outcome-branch-fld_root')).toBeNull();
  });

  it('says where the work was delivered and the commit it left, from the delivery records, a taken-back one left out', () => {
    show(session(), { report: report([{ target_branch: 'main', folder_id: 'fld_root', delivered_head: '8c2281980896', delivered_at_utc_ms: START, taken_back: false }]) });
    expect(screen.getByTestId('summary-outcome-delivered-fld_root').textContent).toBe('Delivered to main · 8c22819');
    cleanup();
    show(session(), { report: report([{ target_branch: 'main', folder_id: 'fld_root', delivered_head: 'abc', delivered_at_utc_ms: START, taken_back: true }]) });
    expect(screen.queryByTestId('summary-outcome-delivered-fld_root')).toBeNull();
  });

  it('opens the folder through the daemon and hides the button once the daemon refuses it', async () => {
    const open = vi.fn<Open>(() => Promise.resolve({ outcome: 'opened' }));
    show(session(), { open });
    fireEvent.click(screen.getByTestId('summary-open-folder-fld_root'));
    await waitFor(() => { expect(open).toHaveBeenCalledWith({ target: 'path', path: ROOT }); });
    cleanup();
    const refuse = vi.fn<Open>(() => Promise.reject(new Spec002ApiError(403, 'Only the app\'s data folder, a project folder or a local address can be opened.', [])));
    show(session(), { open: refuse });
    fireEvent.click(screen.getByTestId('summary-open-folder-fld_root'));
    await waitFor(() => { expect(screen.queryByTestId('summary-open-folder-fld_root')).toBeNull(); });
    expect(screen.queryByTestId('summary-outcome-note')).toBeNull();
  });

  it('offers no Open folder for a folder outside every project folder, nor without a daemon', () => {
    const outside: LinkedFolder = { ...FOLDER, id: 'fld_lib', label: 'Library', path: '/Users/dev/shared-lib' };
    useProjectStore.setState({ projects: [{ ...PROJECT, linked_folders: [FOLDER, outside] }] });
    show(session({ folder_bindings: [] }));
    expect(screen.getByTestId('summary-open-folder-fld_root')).toBeTruthy();
    expect(screen.getByTestId('summary-outcome-folder-fld_lib')).toBeTruthy();
    expect(screen.queryByTestId('summary-open-folder-fld_lib')).toBeNull();
    cleanup();
    show(session(), { open: null });
    expect(screen.queryByTestId('summary-open-folder-fld_root')).toBeNull();
  });

  it('says what the daemon could not open in its own words', async () => {
    show(session(), { open: () => Promise.resolve({ outcome: 'unsupported', manual_guidance: 'Open it from your file manager.' }) });
    fireEvent.click(screen.getByTestId('summary-open-folder-fld_root'));
    expect((await screen.findByTestId('summary-outcome-note')).textContent).toBe('Open it from your file manager.');
  });
});

describe('SummaryOutcome: the person\'s own editor and gh', () => {
  const delivered = report([{ delivery_id: 'dlv_1', target_branch: 'feature/launch', folder_id: 'fld_root', delivered_head: 'abc', delivered_at_utc_ms: START, taken_back: false }]);
  type Tools = NonNullable<Parameters<typeof SummaryOutcome>[0]['toolsClient']>;
  const tools = (over: Partial<Tools> = {}): Tools => ({
    openPullRequest: vi.fn<Tools['openPullRequest']>(() => Promise.resolve({ outcome: 'opened', url: 'https://github.com/o/r/pull/7' })),
    openInEditor: vi.fn<Tools['openInEditor']>(() => Promise.resolve({ outcome: { outcome: 'opened' }, editor: 'code', command: ['code', ROOT] })),
    ...over,
  });
  const showWith = (client: Tools, r: SessionSummaryReport | null = delivered): void => {
    render(<SummaryOutcome session={session()} report={r} platformClient={{ open: opened }} toolsClient={client} />);
  };

  it('opens a pull request of the latest delivery and shows its address', async () => {
    const client = tools();
    showWith(client);
    fireEvent.click(screen.getByTestId('summary-open-pr-fld_root'));
    await waitFor(() => { expect(client.openPullRequest).toHaveBeenCalledWith('ses_out', 'dlv_1'); });
    const note = await screen.findByTestId('summary-pr-note-fld_root');
    expect(note.querySelector('a')?.getAttribute('href')).toBe('https://github.com/o/r/pull/7');
    expect(screen.queryByTestId('summary-open-pr-fld_root')).toBeNull();
  });

  it('turns the action off with the reason when gh is missing, and says gh\'s own words when it refuses', async () => {
    const reason = 'The GitHub CLI (gh) is not installed. Install it from https://cli.github.com, sign in with gh auth login, then try again.';
    showWith(tools({ openPullRequest: () => Promise.resolve({ outcome: 'unavailable', reason }) }));
    fireEvent.click(screen.getByTestId('summary-open-pr-fld_root'));
    expect((await screen.findByTestId('summary-pr-note-fld_root')).textContent).toBe(reason);
    const button = screen.getByTestId('summary-open-pr-fld_root');
    expect(button.hasAttribute('disabled')).toBe(true);
    expect(button.getAttribute('title')).toBe(reason);
    cleanup();
    showWith(tools({ openPullRequest: () => Promise.resolve({ outcome: 'failed', reason: 'No commits between main and feature/launch' }) }));
    fireEvent.click(screen.getByTestId('summary-open-pr-fld_root'));
    const note = await screen.findByTestId('summary-pr-note-fld_root');
    expect(note.getAttribute('role')).toBe('alert');
    expect(note.textContent).toBe('gh could not open the pull request: No commits between main and feature/launch');
    expect(screen.getByTestId('summary-open-pr-fld_root').hasAttribute('disabled')).toBe(false);
  });

  it('offers no pull request before a delivery, and opens the folder in the editor', async () => {
    const client = tools();
    showWith(client, null);
    expect(screen.queryByTestId('summary-open-pr-fld_root')).toBeNull();
    fireEvent.click(screen.getByTestId('summary-open-editor-fld_root'));
    await waitFor(() => { expect(client.openInEditor).toHaveBeenCalledWith('ses_out', { folder_id: 'fld_root' }); });
    expect(screen.queryByTestId('summary-outcome-note')).toBeNull();
    cleanup();
    const off = 'Opening apps is turned off on this computer. Open it by hand: /Users/dev/site';
    showWith(tools({ openInEditor: () => Promise.resolve({ outcome: { outcome: 'unsupported', manual_guidance: off }, command: ['open', ROOT] }) }), null);
    fireEvent.click(screen.getByTestId('summary-open-editor-fld_root'));
    expect((await screen.findByTestId('summary-outcome-note')).textContent).toBe(off);
  });
});

describe('SummaryOutcome: Deliver now', () => {
  it('is the one filled action while finished work waits for the person, and delivers', async () => {
    const deliverSession = vi.fn((): Promise<DeliveryActionResult> => Promise.resolve({ notice: null, error: null }));
    useSessionStore.setState({ deliverSession });
    setDelivery([waitingFor({ wait: 'you' })]);
    show(session());
    const button = screen.getByTestId('summary-deliver-now');
    expect(button.getAttribute('data-variant')).toBe('primary');
    fireEvent.click(button);
    await waitFor(() => { expect(deliverSession).toHaveBeenCalledWith('ses_out'); });
  });

  it('is not offered once everything is delivered, while work is blocked, or for a failed session', () => {
    setDelivery([{ folder_id: 'fld_root', delivered: ['crd_1'], undelivered: [], unverified_by_integration: false }]);
    show(session());
    expect(screen.queryByTestId('summary-deliver-now')).toBeNull();
    cleanup();
    setDelivery([waitingFor({ wait: 'conflict', files: ['src/a.ts'] })]);
    show(session());
    expect(screen.queryByTestId('summary-deliver-now')).toBeNull();
    cleanup();
    setDelivery([waitingFor({ wait: 'you' })]);
    show(session({ status: 'Failed' }));
    expect(screen.queryByTestId('summary-deliver-now')).toBeNull();
  });
});

describe('SummaryView with the outcome block', () => {
  const props = (s: Session): SessionViewProps => ({ session: s, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['summary'], onAddTurn: () => {} });

  it('opens with the block, keeps one filled button and puts the estimates last', () => {
    setDelivery([waitingFor({ wait: 'due' })]);
    const estimate = { duration_secs: { min: 360, max: 1080 }, cards: {}, computed_at_utc_ms: START };
    render(<SummaryView {...props(session({ first_estimate: estimate }))} platformClient={{ open: opened }} />);
    const view = screen.getByTestId('session-view-summary');
    const block = screen.getByTestId('summary-outcome');
    const asked = screen.getByText('What was asked');
    const estimates = screen.getByTestId('summary-estimate');
    expect(view.firstElementChild).toBe(block);
    expect(block.compareDocumentPosition(asked) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(view.lastElementChild?.contains(estimates)).toBe(true);
    expect(view.querySelectorAll('[data-part="button"][data-variant="primary"]')).toHaveLength(1);
  });
});
