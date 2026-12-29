import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  PluginHostProposalsApi,
  PluginHostRefusal,
  PluginHostRunsApi,
  PluginProposalView,
  PluginRunBatchEvent,
  PluginRunBatchStatus,
  PluginRunBatchView,
  PluginSurfaceDef,
  PluginViewData,
} from '@prometheon/contracts';
import { PluginViewRenderer } from './PluginViewRenderer';
import { RunBatchCard } from './RunsView';

class HostError extends Error {
  readonly hostRefusal: PluginHostRefusal;
  constructor(refusal: PluginHostRefusal, message = 'refused') {
    super(message);
    this.hostRefusal = refusal;
  }
}

type BatchFields = Omit<PluginRunBatchView, 'state' | 'reason'>;

const makeBatch = (
  over: Partial<BatchFields> = {},
  status: PluginRunBatchStatus = { state: 'awaiting_confirmation' },
): PluginRunBatchView => ({
  batch_id: 'prb_1',
  plugin_id: 'prompt-lab',
  title: 'Compare friendlier prompt',
  group: 'exp_1',
  limits: { max_runs: 10, max_tokens: 100_000, max_cost_usd: 1.5, run_timeout_secs: 180 },
  preflight: {
    runs: 4,
    follow_up_runs: 2,
    runs_with_write_tools: 1,
    runs_reading_records: 2,
    runs_per_plan: [
      { harness_id: 'ClaudeCode', plan_label: 'Max', runs: 4 },
      { harness_id: 'Codex', plan_label: null, runs: 2 },
    ],
    estimated_tokens: { input_tokens: 2_000, output_tokens: 1_000 },
    estimated_cost_usd: 0.42,
    estimated_from_past_runs: 8,
    exceeded_limits: [],
    file_access: ['Run c1 can still read files in the scratch folder.'],
    preflight_hash: 'hash_v1',
  },
  runs: [
    { key: 'c1/a', label: 'Case 1 · Baseline', agent_id: 'agt_writer', harness_id: 'ClaudeCode', model: 'sonnet', state: 'queued', starts: 0 },
    { key: 'c1/b', label: 'Case 1 · Variant', agent_id: 'agt_writer', harness_id: 'ClaudeCode', model: 'sonnet', state: 'queued', starts: 0 },
  ],
  follow_ups_left: [{ agent_id: 'agt_judge', model: 'sonnet', tools: 'none', runs: 2, label: 'Judge' }],
  starts: 0,
  spent_tokens: { input_tokens: 0, output_tokens: 0 },
  requested_at_utc_ms: 1_700_000_000_000,
  ...over,
  ...status,
});

const makeProposal = (over: Partial<PluginProposalView['proposal']> = {}, impact?: PluginProposalView['impact']): PluginProposalView => ({
  proposal: {
    proposal_id: 'ppr_1',
    plugin_id: 'prompt-lab',
    target: { kind: 'agent_main_prompt', agent_id: 'agt_writer' },
    before: 'Be brief.',
    proposed: 'Be brief and friendly.',
    diff: '@@ -1 +1 @@\n-Be brief.\n+Be brief and friendly.',
    reason: 'Won 3 of 4 judge comparisons.',
    group: 'exp_1',
    evidence: { session_id: 'ses_1', run_ids: ['run_1', 'run_2'], note: 'Experiment 1' },
    author_agent_id: 'agt_coach',
    status: 'pending',
    app_wide: false,
    created_at_utc_ms: 1_700_000_000_000,
    ...over,
  },
  ...(impact !== undefined ? { impact } : {}),
});

const surface = (view: PluginSurfaceDef['view']): PluginSurfaceDef => ({
  id: `s_${view}`, title: 'Host card', slot: 'app_page', view, data_file: `${view}.json`,
});

describe('host cards: runs and proposals (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('draws the runs confirmation card with host figures and words only, sends preflight_hash, and reloads on preflight_changed', async () => {
    const initial = makeBatch();
    const refreshed = makeBatch({
      preflight: {
        ...initial.preflight,
        runs: 5,
        follow_up_runs: 0,
        preflight_hash: 'hash_v2',
      },
    });
    const running = makeBatch({ ...refreshed, confirmed_at_utc_ms: 2 }, { state: 'running' });

    const confirmBatch = vi.fn()
      .mockRejectedValueOnce(new HostError({ code: 'preflight_changed', preflight_hash: 'hash_v2' }))
      .mockResolvedValueOnce(running);
    const getBatch = vi.fn().mockResolvedValue(refreshed);
    const runsApi: PluginHostRunsApi = {
      listBatches: vi.fn().mockResolvedValue([initial]),
      getBatch,
      confirmBatch,
      declineBatch: vi.fn(),
      cancelBatch: vi.fn(),
    };

    const data: PluginViewData = { kind: 'runs', group: 'exp_1' };
    render(
      <PluginViewRenderer
        surface={surface('runs')}
        actions={[]}
        confirmActions={false}
        host={{ loadData: vi.fn().mockResolvedValue(data), runAction: vi.fn(), runs: runsApi }}
      />,
    );

    const card = await screen.findByTestId('plugin-run-batch-prb_1');
    const marked = card.closest('[data-protected]');
    expect(marked?.getAttribute('data-protected')).toBe('locked');
    expect(marked).not.toBe(card);
    expect(screen.getByTestId('plugin-run-count-prb_1').textContent).toContain('6');
    expect(screen.getByTestId('plugin-run-count-prb_1').textContent).toContain('4 listed + 2 reserved follow-up');
    expect(screen.getByTestId('plugin-run-plans-prb_1').textContent).toContain('ClaudeCode (Max): 4');
    expect(screen.getByTestId('plugin-run-plans-prb_1').textContent).toContain('Codex: 2');
    expect(screen.getByTestId('plugin-run-write-tools-prb_1').textContent).toContain('1 run keeps write tools');
    expect(screen.getByTestId('plugin-run-reading-records-prb_1').textContent).toContain('2 runs read project records');
    expect(screen.getByTestId('plugin-run-tokens-prb_1').textContent).toContain('3,000 tokens');
    expect(screen.getByTestId('plugin-run-cost-prb_1').textContent).toContain('$0.42');
    expect(screen.getByTestId('plugin-run-file-access-prb_1').textContent).toContain('Run c1 can still read files');

    // Confirm button holds host words only, never plugin title text.
    const confirmBtn = screen.getByTestId<HTMLButtonElement>('plugin-run-confirm-prb_1');
    expect(confirmBtn.textContent).toBe('Confirm and start 6 runs');
    expect(confirmBtn.textContent).not.toContain(initial.title);

    // First click hits preflight_changed: reloads the batch automatically and shows fresh figures.
    fireEvent.click(confirmBtn);
    await waitFor(() => { expect(confirmBatch).toHaveBeenCalledWith('prb_1', 'hash_v1'); });
    await waitFor(() => { expect(getBatch).toHaveBeenCalledWith('prb_1'); });
    expect(await screen.findByTestId('plugin-run-notice-prb_1')).toBeTruthy();
    expect(screen.getByTestId('plugin-run-confirm-prb_1').textContent).toBe('Confirm and start 5 runs');

    // Second click confirms with the fresh hash_v2.
    fireEvent.click(screen.getByTestId('plugin-run-confirm-prb_1'));
    await waitFor(() => { expect(confirmBatch).toHaveBeenLastCalledWith('prb_1', 'hash_v2'); });
    expect(await screen.findByTestId('plugin-run-batch-status-prb_1')).toBeTruthy();
    expect(screen.getByTestId('plugin-run-batch-status-prb_1').textContent).toBe('Running');
  });

  it('blocks confirmation when preflight exceeds limits and supports declining', async () => {
    const over = makeBatch({
      preflight: { ...makeBatch().preflight, exceeded_limits: ['runs', 'cost'], estimated_cost_usd: null },
    });
    const declined = makeBatch(over, { state: 'declined' });
    const declineBatch = vi.fn().mockResolvedValue(declined);
    const confirmBatch = vi.fn();

    render(
      <RunBatchCard
        batch={over}
        api={{ getBatch: vi.fn(), confirmBatch, declineBatch, cancelBatch: vi.fn() }}
      />,
    );

    expect(screen.getByTestId('plugin-run-exceeded-prb_1').textContent).toContain('run count, cost');
    expect(screen.getByTestId('plugin-run-cost-prb_1').textContent).toContain('Unknown');
    expect(screen.getByTestId<HTMLButtonElement>('plugin-run-confirm-prb_1').disabled).toBe(true);
    fireEvent.click(screen.getByTestId('plugin-run-decline-prb_1'));
    await waitFor(() => { expect(declineBatch).toHaveBeenCalledWith('prb_1'); });
    expect(screen.getByTestId('plugin-run-batch-status-prb_1').textContent).toBe('Declined');
    expect(confirmBatch).not.toHaveBeenCalled();
  });

  it('shows live progress, per-run states, data_changed reloads, and cancel while open (including when plugin is off)', async () => {
    let pushEvent: ((ev: PluginRunBatchEvent) => void) | null = null;
    const running = makeBatch({
      starts: 1,
      spent_tokens: { input_tokens: 100, output_tokens: 50 },
      runs: [
        { key: 'c1/a', label: 'Case 1 · A', agent_id: 'agt_1', state: 'succeeded', starts: 1, duration_ms: 1200, usage: { input_tokens: 100, output_tokens: 50 } },
        { key: 'c1/b', label: 'Case 1 · B', agent_id: 'agt_1', state: 'running', starts: 1 },
      ],
    }, { state: 'running' });
    const stopped = makeBatch({
      ...running,
      runs: [
        running.runs[0]!,
        { key: 'c1/b', label: 'Case 1 · B', agent_id: 'agt_1', state: 'skipped', reason: { kind: 'user_stopped' }, starts: 1 },
      ],
    }, { state: 'stopped', reason: { kind: 'user_stopped' } });
    const cancelBatch = vi.fn().mockResolvedValue(stopped);
    const loadData = vi.fn().mockResolvedValue({ kind: 'runs' } satisfies PluginViewData);
    const subscribeBatch = vi.fn((_id: string, cb: (ev: PluginRunBatchEvent) => void) => {
      pushEvent = cb;
      return vi.fn();
    });

    render(
      <PluginViewRenderer
        surface={surface('runs')}
        actions={[]}
        confirmActions={false}
        host={{
          loadData,
          runAction: vi.fn(),
          runs: {
            listBatches: vi.fn().mockResolvedValue([running]),
            getBatch: vi.fn(),
            confirmBatch: vi.fn(),
            declineBatch: vi.fn(),
            cancelBatch,
            subscribeBatch,
          },
        }}
      />,
    );

    expect(await screen.findByTestId('plugin-run-progress-prb_1')).toBeTruthy();
    expect(screen.getByTestId('plugin-run-state-prb_1-c1/a').textContent).toBe('Succeeded');
    expect(screen.getByTestId('plugin-run-state-prb_1-c1/b').textContent).toBe('Running');
    expect(subscribeBatch).toHaveBeenCalledWith('prb_1', expect.any(Function));

    // Pushed live paused state and data_changed reload.
    act(() => {
      pushEvent?.({ kind: 'changed', batch: makeBatch(running, { state: 'paused', reason: 'quota' }) });
      pushEvent?.({ kind: 'data_changed', plugin_id: 'prompt-lab' });
    });
    expect(screen.getByTestId('plugin-run-paused-prb_1').textContent).toContain('quota');
    await waitFor(() => { expect(loadData).toHaveBeenCalledTimes(2); });

    // Cancel works while paused/open (even if the plugin was turned off).
    fireEvent.click(screen.getByTestId('plugin-run-cancel-prb_1'));
    await waitFor(() => { expect(cancelBatch).toHaveBeenCalledWith('prb_1'); });
    expect(screen.getByTestId('plugin-run-stopped-prb_1').textContent).toBe('Stopped by you.');
    expect(screen.getByTestId('plugin-run-state-prb_1-c1/b').textContent).toBe('Skipped');
  });

  it('draws proposals with host diff, app_wide warning, accept, edit, refuse, undo, target_changed refusal, multi-status filter, and impact table', async () => {
    const appWidePending = makeProposal({ proposal_id: 'ppr_1', app_wide: true });
    const acceptedWithImpact = makeProposal(
      { proposal_id: 'ppr_2', status: 'accepted', applied: 'New value' },
      {
        before: { runs: 6, succeeded: 3, outputs_refused: 1, stuck: 0, fallback_moves: 0 },
        after: { runs: 6, succeeded: 6, outputs_refused: 0, stuck: 0, fallback_moves: 0 },
        min_runs_threshold: 5,
      },
    );
    const refusedHidden = makeProposal({ proposal_id: 'ppr_3', status: 'refused' });

    const listProposals = vi.fn().mockResolvedValue([appWidePending, acceptedWithImpact, refusedHidden]);
    const acceptProposal = vi.fn().mockResolvedValue(makeProposal({ proposal_id: 'ppr_1', status: 'accepted_after_edit', applied: 'Edited prompt.' }));
    const undoProposal = vi.fn().mockRejectedValue(new HostError({ code: 'target_changed' }));
    const refuseProposal = vi.fn();

    const proposalsApi: PluginHostProposalsApi = { listProposals, acceptProposal, refuseProposal, undoProposal };
    // Multiple statuses in view data -> HTTP query omits `status`, client filters out refused proposals.
    const view: PluginViewData = { kind: 'proposals', group: 'exp_1', statuses: ['pending', 'accepted', 'accepted_after_edit'] };
    render(
      <PluginViewRenderer
        surface={surface('proposals')}
        actions={[]}
        confirmActions={false}
        host={{ loadData: vi.fn().mockResolvedValue(view), runAction: vi.fn(), proposals: proposalsApi }}
      />,
    );

    const card1 = await screen.findByTestId('plugin-proposal-ppr_1');
    const marked1 = card1.closest('[data-protected]');
    expect(marked1?.getAttribute('data-protected')).toBe('locked');
    expect(marked1).not.toBe(card1);
    expect(listProposals).toHaveBeenCalledWith({ group: 'exp_1', status: null });
    expect(screen.queryByTestId('plugin-proposal-ppr_3')).toBeNull();

    // App-wide notice and host diff lines shown; Accept button holds host words only.
    expect(screen.getByTestId('plugin-proposal-app-wide-ppr_1').textContent).toContain('every project');
    expect(screen.getByTestId('plugin-proposal-diff-ppr_1').textContent).toContain('+Be brief and friendly.');
    expect(screen.getByTestId('plugin-proposal-accept-ppr_1').textContent).toBe('Accept');

    // Edit before accepting.
    fireEvent.click(screen.getByTestId('plugin-proposal-menu-ppr_1'));
    fireEvent.click(screen.getByTestId('plugin-proposal-edit-ppr_1'));
    fireEvent.change(screen.getByTestId('plugin-proposal-edit-input-ppr_1'), { target: { value: 'Edited prompt.' } });
    fireEvent.click(screen.getByTestId('plugin-proposal-accept-edited-ppr_1'));
    await waitFor(() => { expect(acceptProposal).toHaveBeenCalledWith('ppr_1', 'Edited prompt.'); });
    expect(screen.getByTestId('plugin-proposal-status-ppr_1').textContent).toBe('Accepted (edited)');

    // Impact table shown for accepted proposal with rates compared once above threshold.
    const impact = screen.getByTestId('plugin-proposal-impact-ppr_2');
    expect(impact.textContent).toContain('50%');
    expect(impact.textContent).toContain('100%');

    // Refused undo with target_changed explains that the setting changed since acceptance.
    fireEvent.click(screen.getByTestId('plugin-proposal-undo-ppr_2'));
    expect((await screen.findByTestId('plugin-proposal-error-ppr_2')).textContent).toContain('setting changed since');

    // Zero hardcoded colours or transition-all anywhere on either host card.
    expect(document.body.innerHTML).not.toMatch(/#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i);
  });

  it('confirms before refusing a pending proposal', async () => {
    const pending = makeProposal({ proposal_id: 'ppr_9' });
    const refuseProposal = vi.fn().mockResolvedValue(makeProposal({ proposal_id: 'ppr_9', status: 'refused' }));
    const proposalsApi: PluginHostProposalsApi = {
      listProposals: vi.fn().mockResolvedValue([pending]),
      acceptProposal: vi.fn(),
      refuseProposal,
      undoProposal: vi.fn(),
    };
    render(
      <PluginViewRenderer
        surface={surface('proposals')}
        actions={[]}
        confirmActions={false}
        host={{ loadData: vi.fn().mockResolvedValue({ kind: 'proposals' } satisfies PluginViewData), runAction: vi.fn(), proposals: proposalsApi }}
      />,
    );
    fireEvent.click(await screen.findByTestId('plugin-proposal-menu-ppr_9'));
    fireEvent.click(screen.getByTestId('plugin-proposal-refuse-ppr_9'));
    const dialog = await screen.findByTestId('plugin-proposal-refuse-dialog-ppr_9');
    expect(refuseProposal).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByTestId('plugin-proposal-refuse-confirm-ppr_9'));
    await waitFor(() => { expect(refuseProposal).toHaveBeenCalledWith('ppr_9'); });
    expect(screen.getByTestId('plugin-proposal-status-ppr_9').textContent).toBe('Refused');
  });
});
