import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentTime, SessionUsageReport, TimeFigures } from '@prometheon/contracts';
import { makeSession } from '@prometheon/domain/testing';
import { DashboardTimes, SessionTimes, formatWorkTime } from './UsageTimes';
import { UsageView } from './UsageView';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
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
  open: false,
  worked_ms: 61 * MIN,
  agent_ms: 4_513_698,
  running: 0,
  agents: [
    { agent_id: 'agt_qa', label: 'QA', ms: 2_181_211, runs: 4, running: 0 },
    { agent_id: 'agt_fe', label: 'Frontend Dev', ms: 1_629_227, runs: 2, running: 0 },
    { agent_id: 'agt_be', label: 'Backend Dev', ms: 481_274, runs: 2, running: 0 },
    { agent_id: 'agt_pm', label: 'PM', ms: 195_952, runs: 2, running: 0 },
    { agent_id: 'agt_arch', label: null, ms: 26_034, runs: 1, running: 0 },
  ],
  steps: [
    { key: 'trn_spec', label: 'Spec', ms: 506_082, running: false },
    { key: 'trn_plan', label: 'Planning', ms: 172_053, running: false },
    { key: 'trn_impl', label: 'Implementation', ms: 3_177_031, running: false },
    { key: 'trn_review', label: 'Review', ms: 3_013_615, running: false },
    { key: 'trn_int', label: 'Integration', ms: 768_997, running: false },
  ],
};

describe('usage times', () => {
  it('reads a time the way a person says it', () => {
    expect([12_400, 59_400, 506_082, 172_053, 3_597_000, 4_787_934, 31 * 60 * MIN + 2 * MIN].map((ms) => formatWorkTime(ms, 'en')))
      .toEqual(['12 s', '59 s', '8.4 min', '2.9 min', '1 h 0 min', '1 h 20 min', '31 h 2 min']);
  });

  it('a finished multi-agent session: five figures, the agents ranked and each turn in order', () => {
    render(<SessionTimes figures={alfredito} fallbackWallMs={0} agentName={name} />);
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time'), text('usage-single-agent-time'), text('usage-turn-time')])
      .toEqual(['1 h 20 min', '1 h 1 min', '1 h 15 min', '36.4 min', '25.5 min']);
    expect(text('usage-time-single')).toContain('QA');
    expect(text('usage-time-worked')).toContain('76% of the wall time');
    expect(text('usage-time-agents')).toContain('11 runs');
    expect(text('usage-time-turn')).toContain('average of 5 turns');
    const agents = within(screen.getByTestId('usage-time-by-agent')).getAllByRole('listitem').map((li) => li.textContent);
    expect(agents).toEqual(['QA36.4 min', 'Frontend Dev27.2 min', 'Backend Dev8 min', 'PM3.3 min', 'agt_arch26 s']);
    const turns = within(screen.getByTestId('usage-time-by-turn')).getAllByRole('listitem').map((li) => li.textContent);
    expect(turns).toEqual(['Spec8.4 min', 'Planning2.9 min', 'Implementation53 min', 'Review50.2 min', 'Integration12.8 min']);
    // Each figure says in one line what it counts.
    fireEvent.mouseEnter(screen.getByTestId('usage-time-worked'));
    expect(screen.getByRole('tooltip').textContent).toBe('Time when at least one agent was working: waiting for you and idle gaps are left out.');
  });

  it('a running session ticks: wall and worked time each second, the agent time by each running run', () => {
    vi.useFakeTimers({ now: 10 * MIN });
    const running: TimeFigures = {
      at_utc_ms: 10 * MIN, wall_ms: 10 * MIN, open: true, worked_ms: 9 * MIN, agent_ms: 13 * MIN, running: 2,
      agents: [
        { agent_id: 'agt_dev', label: 'Developer', ms: 5 * MIN, runs: 1, running: 1 },
        { agent_id: 'agt_pm', label: 'PM', ms: 4.5 * MIN, runs: 1, running: 0 },
        { agent_id: 'agt_qa', label: 'QA', ms: 4 * MIN, runs: 1, running: 1 },
      ],
      steps: [{ key: 'trn_spec', label: 'Spec', ms: 5 * MIN, running: false }, { key: 'trn_build', label: 'Build', ms: 5 * MIN, running: true }],
    };
    render(<SessionTimes figures={running} fallbackWallMs={0} agentName={name} />);
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time')]).toEqual(['10 min', '9 min', '13 min']);
    act(() => { vi.advanceTimersByTime(MIN); });
    expect([text('usage-total-time'), text('usage-worked-time'), text('usage-agent-time'), text('usage-turn-time')])
      .toEqual(['11 min', '10 min', '15 min', '5.5 min']);
    // QA passes PM; the running ones are marked.
    const agents = within(screen.getByTestId('usage-time-by-agent')).getAllByRole('listitem').map((li) => li.textContent);
    expect(agents).toEqual(['Developerrunning6 min', 'QArunning5 min', 'PM4.5 min']);
  });

  it('the Usage tab draws the daemon\'s times in their own section, wall time out of the totals', async () => {
    const report: SessionUsageReport = {
      session_id: 'ses_alf',
      totals: {
        key: null, invocations: 11, tokens: { input_tokens: 9000, output_tokens: 3000, cached_tokens: null }, input_not_reported: 0, output_not_reported: 0,
        cached_not_reported: 11, duration_ms: 4_513_698, tool_calls: null, checked_outputs: 0, valid_outputs: 0, limit_hits: 0,
      },
      incomplete_agents: [], by_agent: [], by_harness: [], by_turn: [], by_round: [], top_cards: [], consults: [], column_durations: [], gate_waits: [],
      times: { ...alfredito, agents: alfredito.agents.map((a) => (a.agent_id === 'agt_arch' ? a : { ...a, label: null })) },
    };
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
