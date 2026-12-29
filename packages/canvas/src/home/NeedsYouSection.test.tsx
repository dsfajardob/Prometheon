import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate, PauseReason, PluginRunBatchView, Project, Session } from '@prometheon/contracts';
import { Spec002ApiError, createPluginHostApiClient, createSpec003ApiClient, useAttentionStore, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { ActivityRow, AttentionRow, LimitsApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { HomeOverviewPage } from './HomeOverviewPage';
import { NeedsYouSection } from './NeedsYouSection';

const NOW = Date.now();
const row = (id: string, over: Partial<AttentionRow> = {}): AttentionRow => ({
  id, kind: 'BlockedCard', session_id: 'ses_a', session_title: 'Calculator', project_id: 'prj_1', project_name: 'calc',
  sentence: `Card ${id} is blocked`, action_label: 'Look', waiting_since_utc_ms: NOW, ...over,
});
const activity = (id: string, over: Partial<ActivityRow> = {}): ActivityRow => ({
  id, kind: 'session_ended', sentence: `'${id}' ended`, session_id: 'ses_a', session_title: 'Calculator', project_name: 'calc', at_utc_ms: NOW, ...over,
});

function renderHome(): { readonly onOpenSession: ReturnType<typeof vi.fn> } {
  const onOpenSession = vi.fn();
  render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
  return { onOpenSession };
}

beforeEach(() => {
  useSessionStore.getState().reset();
  useAttentionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
});

afterEach(() => {
  cleanup();
  useAttentionStore.getState().reset();
});

describe('Needs you on Home', () => {
  it('draws the daemon rows in its order with their own words, then the uncounted notices, first on the page', () => {
    // Out of time order on purpose: the order is the daemon's, never sorted again.
    useAttentionStore.setState({
      items: [
        row('old', { waiting_since_utc_ms: NOW - 3 * 3_600_000, reason: 'The merge found 2 conflicts' }),
        row('new', { kind: null, sentence: 'Something a newer daemon lists', action_label: 'Open' }),
        row('nowhere', { kind: null, session_id: '', session_title: '', sentence: 'Waits outside any session' }),
      ],
      notices: [row('quota', { kind: 'QuotaWarning', session_id: '', session_title: '', project_name: '', sentence: 'Agent A has used 96%' })],
      activity: [activity('done')],
      loaded: true,
    });
    const { onOpenSession } = renderHome();
    expect([...document.querySelectorAll('[data-testid^="attention-item-"]')].map((el) => el.getAttribute('data-testid'))).toEqual(
      ['attention-item-old', 'attention-item-new', 'attention-item-nowhere', 'attention-item-quota'],
    );
    expect(screen.getByTestId('home-needs-you-count').textContent).toBe('3');
    const old = screen.getByTestId('attention-item-old');
    expect(old.textContent).toContain('The merge found 2 conflicts');
    expect(old.textContent).toContain('calc · Calculator · 3 hours ago');
    expect(within(old).getByText('3 hours ago').className).toContain('tabular-nums');
    expect(within(old).getAllByRole('button').map((b) => b.textContent)).toEqual(['Look']);
    // A kind this build does not know keeps its sentence and opens its session, or has no button.
    fireEvent.click(within(screen.getByTestId('attention-item-new')).getByText('Open'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_a');
    expect(within(screen.getByTestId('attention-item-nowhere')).queryByRole('button')).toBeNull();
    // A notice without a project name draws no empty label, and notices use the idle status dot.
    const quotaRow = screen.getByTestId('attention-item-quota');
    expect(quotaRow.textContent).not.toContain('·');
    expect(quotaRow.querySelector('span[aria-hidden="true"]')?.className).toContain('bg-status-idle');
    expect(old.querySelector('span[aria-hidden="true"]')?.className).toContain('bg-status-error');
    expect(screen.getByTestId('attention-item-new').querySelector('span[aria-hidden="true"]')?.className).toContain('bg-status-warning');
    const page = screen.getByTestId('home-section-needs-you');
    const order = (a: Element, b: Element): boolean => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    expect(order(page, screen.getByTestId('home-section-what-happened'))).toBe(true);
    // What happened closes Home (HOME-03).
    expect(order(screen.getByTestId('home-section-projects'), screen.getByTestId('home-section-what-happened'))).toBe(true);
    expect(document.body.innerHTML).not.toMatch(/#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i);
    expect(page.textContent).not.toMatch(/\b(gate|kind|hold|snapshot|frame|attention|derive|notice)\b/i);
  });

  it('uses bg-status-idle for every notice row, including AppetiteExceeded and future notice kinds', () => {
    useAttentionStore.setState({
      items: [],
      notices: [
        row('app', { kind: 'AppetiteExceeded', sentence: 'Session passed its appetite' }),
        row('unk', { kind: null, sentence: 'Future notice from daemon' }),
      ],
      activity: [],
      loaded: true,
    });
    renderHome();
    expect(screen.getByTestId('attention-item-app').querySelector('span[aria-hidden="true"]')?.className).toContain('bg-status-idle');
    expect(screen.getByTestId('attention-item-unk').querySelector('span[aria-hidden="true"]')?.className).toContain('bg-status-idle');
  });

  it('shows 50 rows, then Show all', () => {
    useAttentionStore.setState({ items: Array.from({ length: 51 }, (_, i) => row(`r${String(i)}`)), loaded: true });
    renderHome();
    expect(document.querySelectorAll('[data-testid^="attention-item-"]')).toHaveLength(50);
    fireEvent.click(screen.getByText('Show all'));
    expect(document.querySelectorAll('[data-testid^="attention-item-"]')).toHaveLength(51);
    expect(screen.queryByText('Show all')).toBeNull();
  });

  it('the keyboard reaches a row and Enter presses its one button once', () => {
    useAttentionStore.setState({ items: [row('k')], loaded: true });
    const { onOpenSession } = renderHome();
    const button = within(screen.getByTestId('attention-item-k')).getByRole('button');
    button.focus();
    expect(document.activeElement).toBe(button);
    fireEvent.keyDown(button, { key: 'Enter' });
    expect(onOpenSession).toHaveBeenCalledTimes(1);
    expect(onOpenSession).toHaveBeenCalledWith('ses_a', 'board');
  });
});

describe('what a Needs you button does', () => {
  const paused = (reason: PauseReason): Session => makeSession({ id: 'ses_a', status: 'Paused', pause_reason: reason, paused_at_utc_ms: 1 });
  function mount(item: AttentionRow, sessions: readonly Session[] = []): { readonly onOpenSession: ReturnType<typeof vi.fn>; readonly onOpenProject: ReturnType<typeof vi.fn>; readonly onResolveAttention: ReturnType<typeof vi.fn>; readonly tryNow: ReturnType<typeof vi.fn> } {
    useAttentionStore.setState({ items: [item], loaded: true });
    const onOpenSession = vi.fn();
    const onOpenProject = vi.fn();
    const onResolveAttention = vi.fn().mockResolvedValue(undefined);
    const tryNow = vi.fn().mockResolvedValue([]);
    const limits: LimitsApiClient = { list: vi.fn().mockResolvedValue([]), tryNow, switchModel: vi.fn() };
    render(<NeedsYouSection sessions={sessions} onOpenSession={onOpenSession} onOpenProject={onOpenProject} onResolveAttention={onResolveAttention} limitsClient={limits} />);
    fireEvent.click(within(screen.getByTestId(`attention-item-${item.id}`)).getByRole('button'));
    return { onOpenSession, onOpenProject, onResolveAttention, tryNow };
  }
  const gate: OpenGate = { gate_id: 'gat_1', session_id: 'ses_a', kind: 'approve_output', version: 1, prompt: 'Approve the spec', turn_id: 'trn_1', opened_at_utc_ms: 1 };

  it.each([
    ['an approval at its gate decides it', row('g', { kind: 'HumanReviewGate', turn_id: 'trn_1', gate, action_label: 'Approve' }), 'approve'],
    ['a waiting turn goes on', row('w', { kind: 'TurnWaitingForYou', turn_id: 'trn_1', action_label: 'Continue' }), 'continue'],
    ['a failed turn is retried', row('f', { kind: 'FailedTurn', turn_id: 'trn_1', action_label: 'Retry' }), 'retry'],
  ] as const)('%s', (_name, item, decision) => {
    expect(mount(item).onResolveAttention).toHaveBeenCalledWith(item, decision);
  });

  it.each([
    ['a question opens its session', row('q', { kind: 'AgentQuestion', action_label: 'Answer' }), ['ses_a']],
    ['a delivery that waits opens its session', row('d', { kind: 'DeliveryWaiting', action_label: 'Look' }), ['ses_a']],
    ['a review without a gate opens its turn', row('r', { kind: 'HumanReviewGate', turn_id: 'trn_1', action_label: 'Review' }), ['ses_a', 'turn']],
  ] as const)('%s', (_name, item, args) => {
    expect(mount(item).onOpenSession).toHaveBeenCalledWith(...args);
  });

  it('an unread program of a project agent opens the agents of that project; a global one, a flow script and a removed model their pages', () => {
    const { onOpenProject } = mount(row('p', { kind: 'UnreadProgram', session_id: '', agent_id: 'agt_1', action_label: 'Read' }));
    expect(onOpenProject).toHaveBeenCalledWith('prj_1');
    expect(useProjectStore.getState().activeTab).toBe('agents');
    cleanup();
    mount(row('m', { kind: 'ModelRemoved', session_id: '', project_id: null, agent_id: 'agt_2', action_label: 'Choose another' }));
    expect(useNavigationStore.getState().activePage).toBe('agents');
    cleanup();
    const { onOpenSession } = mount(row('c', { kind: 'UnreadCodeNode', session_id: '', project_id: null, flow_id: 'flw_1', action_label: 'Read' }));
    expect(useNavigationStore.getState().activePage).toBe('flows');
    expect(onOpenSession).not.toHaveBeenCalled();
  });

  it.each([
    ['resumes a paused session', paused({ reason: 'restart' }), true],
    ['opens a session paused for the disclaimer, whose banner asks for it, instead of resuming it', paused({ reason: 'disclaimer_required' }), false],
  ])('Resume %s', async (_name, session, resumes) => {
    const controlSession = vi.fn().mockResolvedValue(session);
    useSessionStore.setState({ sessions: [session], client: { ...createSpec003ApiClient('http://127.0.0.1:1'), controlSession } });
    const { onOpenSession } = mount(row('s', { kind: 'SessionPaused', action_label: 'Resume' }), [session]);
    await waitFor(() => {
      if (resumes) expect(screen.queryByTestId('attention-item-s')).toBeNull();
      else expect(screen.getByTestId('attention-resume-s').textContent).toBe('Resume');
    });
    expect(controlSession.mock.calls).toEqual(resumes ? [['ses_a', 'resume']] : []);
    expect(onOpenSession.mock.calls).toEqual(resumes ? [] : [['ses_a']]);
  });

  it('Resume drops an already-resumed or 409 row with no error, and shows a real failure on the row', async () => {
    // 1. Unloaded session already Running when read: dropped without calling controlSession or showing an error.
    const runningSession = makeSession({ id: 'ses_a', status: 'Running' });
    const getSession = vi.fn().mockResolvedValue(runningSession);
    const controlSession = vi.fn();
    useSessionStore.setState({ sessions: [], client: { ...createSpec003ApiClient('http://127.0.0.1:1'), getSession, controlSession } });
    mount(row('s_run', { kind: 'SessionPaused', action_label: 'Resume' }), []);
    await waitFor(() => { expect(screen.queryByTestId('attention-item-s_run')).toBeNull(); });
    expect(controlSession).not.toHaveBeenCalled();
    cleanup();

    // 2. controlSession hits 409 (resumed elsewhere meanwhile): dropped with no alert.
    const pausedSession = paused({ reason: 'restart' });
    const conflictControl = vi.fn().mockRejectedValue(new Spec002ApiError(409, 'Session is not paused'));
    useSessionStore.setState({ sessions: [pausedSession], client: { ...createSpec003ApiClient('http://127.0.0.1:1'), controlSession: conflictControl } });
    mount(row('s_409', { kind: 'SessionPaused', action_label: 'Resume' }), [pausedSession]);
    await waitFor(() => { expect(screen.queryByTestId('attention-item-s_409')).toBeNull(); });
    expect(screen.queryByRole('alert')).toBeNull();
    cleanup();

    // 3. controlSession hits 500: row stays and shows the error beside it.
    const failControl = vi.fn().mockRejectedValue(new Spec002ApiError(500, 'Workspace store is locked'));
    useSessionStore.setState({ sessions: [pausedSession], client: { ...createSpec003ApiClient('http://127.0.0.1:1'), controlSession: failControl } });
    mount(row('s_500', { kind: 'SessionPaused', action_label: 'Resume' }), [pausedSession]);
    await waitFor(() => {
      expect(within(screen.getByTestId('attention-item-s_500')).getByRole('alert').textContent).toBe('Workspace store is locked');
    });
  });

  it('Try now works once at a time on the pressed row only, and says why it failed beside the row, which stays', async () => {
    let fail: (err: Error) => void = () => {};
    const tryNow = vi.fn(() => new Promise<never>((_resolve, reject) => { fail = reject; }));
    // The same CLI held in two projects: one press tries it everywhere.
    const held = (id: string): AttentionRow => row(id, { kind: 'QuotaExhausted', session_id: '', session_title: '', harness_id: 'hrn_a', sentence: `${id} is out of quota`, action_label: 'Try now' });
    useAttentionStore.setState({ items: [held('q1'), held('q2')], loaded: true });
    render(<NeedsYouSection sessions={[]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} limitsClient={{ list: vi.fn().mockResolvedValue([]), tryNow, switchModel: vi.fn() }} />);
    const button = screen.getByTestId('attention-try-now-q1');
    fireEvent.click(button);
    fireEvent.click(button);
    fireEvent.keyDown(button, { key: 'Enter' });
    expect(tryNow.mock.calls).toEqual([['hrn_a']]);
    expect(button.textContent).toBe('Working…');
    expect(button.hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('attention-try-now-q2').textContent).toBe('Try now');
    await act(async () => { fail(new Error('The CLI still answers that it is out of quota.')); await Promise.resolve(); });
    const q1 = screen.getByTestId('attention-item-q1');
    expect(within(q1).getByRole('alert').textContent).toBe('The CLI still answers that it is out of quota.');
    expect(within(q1).getByRole('button').textContent).toBe('Try now');
  });
});

describe('What happened on Home', () => {
  it('is a plain list whose rows open their session, and is not shown when empty', () => {
    useAttentionStore.setState({ activity: [activity('a'), activity('b', { session_id: null, project_name: 'other' })], loaded: true });
    const { onOpenSession } = renderHome();
    const section = screen.getByTestId('home-section-what-happened');
    expect(section.textContent).toContain('What happened');
    expect(screen.getByTestId('activity-item-a').textContent).toBe("'a' endedcalcnow");
    fireEvent.click(within(screen.getByTestId('activity-item-a')).getByRole('button'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_a');
    expect(within(screen.getByTestId('activity-item-b')).queryByRole('button')).toBeNull();
    expect(section.querySelector('.border')).toBeNull();
    act(() => { useAttentionStore.setState({ activity: [] }); });
    expect(screen.queryByTestId('home-section-what-happened')).toBeNull();
    expect(screen.getByTestId('home-needs-you-empty').textContent).toBe('Nothing is waiting on you.');
  });

  it('lists a plugin run batch waiting for confirmation under Needs you and lets the user confirm it', async () => {
    const project: Project = {
      id: 'prj_lab', name: 'Prompt Repo', description: '', root_path: '/tmp/lab',
      asset_output_subdir: 'outputs', linked_folders: [], core_instruction: '',
      created_at_utc_ms: 1, updated_at_utc_ms: 1,
    };
    const waitingBatch: PluginRunBatchView = {
      batch_id: 'prb_wait',
      plugin_id: 'prompt-lab',
      title: 'Greeting test',
      state: 'awaiting_confirmation',
      limits: { max_runs: 6 },
      preflight: {
        runs: 2,
        follow_up_runs: 1,
        runs_with_write_tools: 0,
        runs_reading_records: 0,
        runs_per_plan: [{ harness_id: 'ClaudeCode', plan_label: 'Pro', runs: 3 }],
        estimated_tokens: { input_tokens: 500, output_tokens: 200 },
        estimated_cost_usd: 0.05,
        exceeded_limits: [],
        preflight_hash: 'hash_wait',
      },
      runs: [{ key: 'c1', agent_id: 'agt_1', state: 'queued', starts: 0 }],
      starts: 0,
      spent_tokens: { input_tokens: 0, output_tokens: 0 },
      requested_at_utc_ms: NOW,
    };
    const confirmRunBatch = vi.fn().mockResolvedValue({ ...waitingBatch, state: 'running', confirmed_at_utc_ms: NOW });
    const hostClient = {
      ...createPluginHostApiClient('http://daemon.test'),
      listAllRunBatches: vi.fn().mockResolvedValue({ batches: [waitingBatch] }),
      confirmRunBatch,
      subscribeRunBatch: vi.fn(() => (): void => undefined),
    };
    render(
      <NeedsYouSection
        sessions={[]}
        projects={[project]}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        pluginHostClient={hostClient}
      />,
    );

    const rowEl = await screen.findByTestId('attention-plugin-batch-item-prb_wait');
    expect(rowEl.textContent).toContain('prompt-lab wants to start 3 runs: Greeting test');
    expect(rowEl.textContent).toContain('Prompt Repo');
    expect(screen.getByTestId('home-needs-you-count').textContent).toBe('1');

    fireEvent.click(screen.getByTestId('attention-plugin-batch-prb_wait'));
    const dialog = await screen.findByTestId('needs-you-plugin-batch-dialog');
    fireEvent.click(await within(dialog).findByTestId('plugin-run-confirm-prb_wait'));
    await waitFor(() => {
      expect(confirmRunBatch).toHaveBeenCalledWith('prompt-lab', 'prb_wait', { project_id: 'prj_lab', confirmed_preflight_hash: 'hash_wait' });
    });
    // Once confirmed, the batch leaves Needs you.
    await waitFor(() => {
      expect(screen.queryByTestId('attention-plugin-batch-item-prb_wait')).toBeNull();
    });
  });
});
