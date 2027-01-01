import { describe, expect, it } from 'vitest';
import type { TimeFigures } from '@prometheon/contracts';
import { averageStepMs, parseTimeFigures, timesAt, timesGrow } from './index';

const MIN = 60_000;

// A running session read at 10 min: dev and qa run, Build goes on, Spec is done.
const read: TimeFigures = {
  at_utc_ms: 10 * MIN,
  wall_ms: 10 * MIN,
  open: true,
  worked_ms: 9 * MIN,
  agent_ms: 13 * MIN,
  running: 2,
  agents: [
    { agent_id: 'agt_dev', label: 'Developer', ms: 5 * MIN, runs: 1, running: 1 },
    { agent_id: 'agt_pm', label: 'PM', ms: 4.5 * MIN, runs: 1, running: 0 },
    { agent_id: 'agt_qa', label: 'QA', ms: 4 * MIN, runs: 2, running: 1 },
  ],
  steps: [
    { key: 'trn_spec', label: 'Spec', ms: 5 * MIN, running: false },
    { key: 'trn_build', label: 'Build', ms: 5 * MIN, running: true },
  ],
};

describe('time figures as they stand now', () => {
  it('a running session ticks: the wall and worked time by the time since, the agent time by each running run', () => {
    const now = timesAt(read, 11 * MIN);
    expect([now.wall_ms, now.worked_ms, now.agent_ms, now.at_utc_ms]).toEqual([11 * MIN, 10 * MIN, 15 * MIN, 11 * MIN]);
    // Only the running agents grow; the ranking follows (QA passes PM).
    expect(now.agents.map((a) => [a.agent_id, a.ms])).toEqual([['agt_dev', 6 * MIN], ['agt_qa', 5 * MIN], ['agt_pm', 4.5 * MIN]]);
    expect(now.steps.map((s) => s.ms)).toEqual([5 * MIN, 6 * MIN]);
    expect(averageStepMs(now.steps)).toBe(5.5 * MIN);
    expect(timesGrow(now)).toBe(true);
  });

  it('an ended session stands still, and a clock behind the read never takes time away', () => {
    const ended: TimeFigures = { ...read, open: false, running: 0, agents: read.agents.map((a) => ({ ...a, running: 0 })), steps: read.steps.map((s) => ({ ...s, running: false })) };
    const later = timesAt(ended, 60 * MIN);
    expect([later.wall_ms, later.worked_ms, later.agent_ms]).toEqual([10 * MIN, 9 * MIN, 13 * MIN]);
    expect(timesGrow(ended)).toBe(false);
    expect(timesAt(read, 5 * MIN)).toBe(read);
    // Across sessions there is no wall time, and it stays none.
    expect(timesAt({ ...read, wall_ms: null }, 11 * MIN).wall_ms).toBeNull();
    expect(averageStepMs([])).toBeNull();
  });

  it('reads the daemon\'s figures, and none from an older daemon', () => {
    expect(parseTimeFigures(JSON.parse(JSON.stringify(read)), 'times')).toEqual(read);
    expect(parseTimeFigures(undefined, 'times')).toBeNull();
    expect(() => parseTimeFigures({ ...read, worked_ms: 'x' }, 'times')).toThrow(/times\.worked_ms/u);
  });
});
