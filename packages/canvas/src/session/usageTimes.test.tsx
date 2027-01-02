import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentTime, SessionUsageReport, TimeFigures, UsageTotals } from '@prometheon/contracts';
import { useRunTelemetryStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { DashboardTimes, SessionTimes, formatWorkTime } from './UsageTimes';
import { UsageView } from './UsageView';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  useRunTelemetryStore.setState({ liveRunningBySession: {} });
});

const MIN = 60_000;
const name = (a: AgentTime): string => a.label ?? a.agent_id;
const text = (id: string): string => screen.getByTestId(id).textContent ?? '';

// The person's "alfredito" session: five turns over 80 minutes, Review beside Implementation,
// two cards at a time. Its wall and turn times are its own, each agent's time its turns' agents'
// times added up; the worked time (the union of its runs) is not in the saved session, so it is
// made up here.
const alfredito: TimeFigures = {
  at_utc_ms: 1_798_767_229_960,
  wall_ms: 4_787_809,
  ticking: false,
  worked_ms: 61 * MIN,
  agent_ms: 4_513_698,
  runs: 11,
  running: 0,
  agents: [
    { agent_id: 'agt_qa', label: 'QA', ms: 2_181_211, runs: 4, running: 0 },
    { agent_id: 'agt_fe', label: 'Frontend Dev', ms: 1_629_227, runs: 2, running: 0 },
    { agent_id: 'agt_be', label: 'Backend Dev', ms: 481_274, runs: 2, running: 0 },
    { agent_id: 'agt_pm', label: 'PM', ms: 195_952, runs: 2, running: 0 },
    { agent_id: 'agt_arch', label: null, ms: 26_034, runs: 1, running: 0 },
  ],
  steps: [
    { key: 'trn_spec', label: 'Spec', ms: 506_082, state: 'Done' },
    { key: 'trn_plan', label: 'Planning', ms: 172_053, state: 'Done' },
    { key: 'trn_impl', label: 'Implementation', ms: 3_177_031, state: 'Done' },
    { key: 'trn_review', label: 'Review', ms: 3_013_615, state: 'Done' },
    { key: 'trn_int', label: 'Integration', ms: 768_997, state: 'Done' },
  ],
};

describe('usage times', () => {
  it('reads a time the way a person says it', () => {
    expect([12_400, 59_400, 506_082, 172_053, 3_597_000, 4_787_934, 31 * 60 * MIN + 2 * MIN].map((ms) => formatWorkTime(ms, 'en')))
      .toEqual(['12 s', '59 s', '8.4 min', '2.9 min', '1 h 0 min', '1 h 20 min', '31 h 2 min']);
  });

  it('a finished multi-agent session: five figures in one row, each explained in one line', () => {
    render(<SessionTimes times={alfredito} fallbackWallMs={0} agentName={name} />);
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time'), text('usage-single-agent-time'), text('usage-turn-time')])
      .toEqual(['1 h 20 min', '1 h 1 min', '1 h 15 min', '36.4 min', '25.5 min']);
    expect(text('usage-time-single')).toContain('QA');
    expect(text('usage-time-worked')).toContain('76% of the wall time');
    expect(text('usage-time-agents')).toContain('11 runs');
    expect(text('usage-time-turn')).toContain('average of 5 turns');
    // Each agent's and turn's time is in the tables below, not in lists of its own.
    expect(screen.queryByTestId('usage-time-by-agent')).toBeNull();
    fireEvent.mouseEnter(screen.getByTestId('usage-time-worked'));
    expect(screen.getByRole('tooltip').textContent).toBe('Time when at least one agent was working, here or in a session inside: waiting for you, CLI limits and idle gaps are left out.');
  });

  it('a repeating session says its turns are this round\'s', () => {
    render(<SessionTimes times={{ ...alfredito, steps_round: 3 }} fallbackWallMs={0} agentName={name} />);
    expect(text('usage-time-turn')).toContain('average of 5 turns this round');
  });

  const row = (key: string, durationMs: number): UsageTotals => ({
    key, invocations: 1, tokens: { input_tokens: 100, output_tokens: 50, cached_tokens: null }, input_not_reported: 0, output_not_reported: 0,
    cached_not_reported: 1, duration_ms: durationMs, tool_calls: null, checked_outputs: 0, valid_outputs: 0, limit_hits: 0,
  });
  const reportOf = (times: TimeFigures, more: Partial<SessionUsageReport> = {}): SessionUsageReport => ({
    session_id: 'ses_alf',
    totals: { ...row('', 0), key: null, invocations: 11, tokens: { input_tokens: 9000, output_tokens: 3000, cached_tokens: null }, cached_not_reported: 11, duration_ms: 4_513_698 },
    incomplete_agents: [], by_agent: [], by_harness: [], by_turn: [], by_round: [], top_cards: [], consults: [], column_durations: [], gate_waits: [],
    times, ...more,
  });
  const cells = (table: string): string[][] => within(screen.getByTestId(table)).getAllByRole('row').slice(1)
    .map((tr) => within(tr).getAllByRole('cell').map((td) => td.textContent ?? ''));

  it('a running session ticks each second: the tiles, the agents\' time and the turn going on, counted from when the report came', async () => {
    vi.useFakeTimers({ now: 50 * MIN, shouldAdvanceTime: true });
    // The daemon's clock is 40 minutes behind this screen's: it never shows in the figures.
    const going: TimeFigures = {
      at_utc_ms: 10 * MIN, wall_ms: 10 * MIN, ticking: true, worked_ms: 9 * MIN, agent_ms: 13 * MIN, runs: 3, running: 2,
      agents: [
        { agent_id: 'agt_dev', label: 'Developer', ms: 5 * MIN, runs: 1, running: 1 },
        { agent_id: 'agt_pm', label: 'PM', ms: 4.5 * MIN, runs: 1, running: 0 },
        { agent_id: 'agt_qa', label: 'QA', ms: 4 * MIN, runs: 1, running: 1 },
      ],
      steps: [
        { key: 'trn_spec', label: 'Spec', ms: 5 * MIN, state: 'Done' },
        { key: 'trn_build', label: 'Build', ms: 5 * MIN, state: 'Running' },
        { key: 'trn_ask', label: 'Ask', ms: 2 * MIN, state: 'WaitingForYou' },
      ],
    };
    // QA's run has no record yet: its row comes from the times alone.
    const report = reportOf(going, { by_agent: [row('agt_dev', 0), row('agt_pm', 4.5 * MIN)], by_turn: [row('trn_spec', 4.5 * MIN), row('trn_build', 0)] });
    render(<UsageView session={makeSession({ id: 'ses_alf' })} usageClient={{ sessionUsage: () => Promise.resolve(report) }} />);
    await screen.findByTestId('usage-times');
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time')]).toEqual(['10 min', '9 min', '13 min']);
    act(() => { vi.advanceTimersByTime(MIN); });
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time'), text('usage-turn-time')])
      .toEqual(['11 min', '10 min', '15 min', '4.7 min']);
    const agents = cells('usage-by-agent').map((r) => [r[0], r.find((c) => c.includes('min'))]);
    // The Agents table's Time is each agent's time as it stands now, the running ones marked.
    expect(agents).toEqual([['agt_dev', 'running6 min 0 s'], ['agt_pm', '4 min 30 s'], ['agt_qa', 'running5 min 0 s']]);
    const turns = cells('usage-by-turn').map((r) => [r[0], r[r.length - 1]]);
    expect(turns.map(([n]) => n)).toEqual(['trn_spec', 'trn_build', 'trn_ask']);
    expect(turns[1]?.[1]).toContain('running');
    expect(turns[2]?.[1]).toContain('waiting for you');
    expect(within(screen.getByTestId('usage-by-turn')).getByText('Start to end')).toBeTruthy();
  });

  it('reads the report again when a run of the session starts, and every little while as it goes on', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    // At the start of a while: the clock's turn to the next one is no read the start made.
    vi.setSystemTime(1_800_000_000_000);
    const sessionUsage = vi.fn(() => Promise.resolve(reportOf(alfredito)));
    render(<UsageView session={makeSession({ id: 'ses_alf' })} usageClient={{ sessionUsage }} />);
    await screen.findByTestId('usage-times');
    expect(sessionUsage).toHaveBeenCalledTimes(1);
    // A start saves no session: the running list alone says it.
    act(() => {
      useRunTelemetryStore.setState({
        liveRunningBySession: { ses_alf: [{ invocationId: 'inv_new', turnId: null, cardId: null, agentId: 'agt_qa', nodeId: null, kind: null }] },
      });
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
    expect(sessionUsage).toHaveBeenCalledTimes(2);
    // Held on a CLI limit, nothing here changes: it is read again within the while.
    await act(async () => { await vi.advanceTimersByTimeAsync(16_000); });
    expect(sessionUsage.mock.calls.length).toBeGreaterThanOrEqual(3);
  });

  it('the Usage tab draws the daemon\'s times in their own section, wall time out of the totals', async () => {
    const report = reportOf({ ...alfredito, agents: alfredito.agents.map((a) => (a.agent_id === 'agt_arch' ? a : { ...a, label: null })) });
    render(<UsageView session={makeSession({ id: 'ses_alf' })} usageClient={{ sessionUsage: () => Promise.resolve(report) }} />);
    const section = await screen.findByTestId('usage-times');
    expect(within(section).getByTestId('usage-total-time').textContent).toBe('1 h 20 min');
    // A name the daemon does not know comes from the agents the session lists, else its id.
    expect(within(section).getByTestId('usage-time-single').textContent).toContain('agt_qa');
    expect(screen.getByTestId('usage-total-tokens')).toBeTruthy();
  });

  it('the Dashboard shows the time across sessions in one quiet row, and nothing when no run finished', () => {
    const across: TimeFigures = { ...alfredito, wall_ms: null, steps: [] };
    const { unmount } = render(<DashboardTimes figures={across} />);
    expect([text('dashboard-time-worked'), text('dashboard-time-agents'), text('dashboard-time-single')])
      .toEqual([
        expect.stringContaining('1 h 1 min'), expect.stringContaining('1 h 15 min'), expect.stringContaining('QA · 36.4 min'),
      ]);
    expect(within(screen.getByTestId('dashboard-time-by-agent')).getAllByRole('listitem')).toHaveLength(5);
    unmount();
    render(<DashboardTimes figures={{ ...across, agent_ms: 0, worked_ms: 0, agents: [] }} />);
    expect(screen.queryByTestId('dashboard-times')).toBeNull();
  });
});
