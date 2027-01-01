import { describe, expect, it } from 'vitest';
import type { TimeFigures } from '@prometheon/contracts';
import { averageStepMs, parseTimeFigures, timesAt, timesGrow } from './index';

const MIN = 60_000;

// A running session read at 10 min: dev and qa run, Build goes on, Spec is done.
const read: TimeFigures = {
  at_utc_ms: 10 * MIN,
  wall_ms: 10 * MIN,
  ticking: true,
  worked_ms: 9 * MIN,
  agent_ms: 13 * MIN,
  runs: 4,
  running: 2,
  agents: [
    { agent_id: 'agt_dev', label: 'Developer', ms: 5 * MIN, runs: 1, running: 1 },
    { agent_id: 'agt_pm', label: 'PM', ms: 4.5 * MIN, runs: 1, running: 0 },
    { agent_id: 'agt_qa', label: 'QA', ms: 4 * MIN, runs: 2, running: 1 },
  ],
  steps: [
    { key: 'trn_spec', label: 'Spec', ms: 5 * MIN, state: 'Done' },
    { key: 'trn_build', label: 'Build', ms: 5 * MIN, state: 'Running' },
    { key: 'trn_ask', label: 'Ask', ms: 1 * MIN, state: 'WaitingForYou' },
    { key: 'trn_held', label: 'Held', ms: 3 * MIN, state: 'Paused' },
  ],
  steps_round: 2,
};

describe('time figures as they stand now', () => {
  it('a running session ticks: the wall and worked time by the time since, the agent time by each running run', () => {
    const now = timesAt(read, MIN);
    expect([now.wall_ms, now.worked_ms, now.agent_ms, now.at_utc_ms]).toEqual([11 * MIN, 10 * MIN, 15 * MIN, 11 * MIN]);
    // Only the running agents grow; the ranking follows (QA passes PM).
    expect(now.agents.map((a) => [a.agent_id, a.ms])).toEqual([['agt_dev', 6 * MIN], ['agt_qa', 5 * MIN], ['agt_pm', 4.5 * MIN]]);
    // A step grows while it runs or waits for you; a paused one stands.
    expect(now.steps.map((s) => s.ms)).toEqual([5 * MIN, 6 * MIN, 2 * MIN, 3 * MIN]);
    expect(averageStepMs(now.steps)).toBe(4 * MIN);
    expect(timesGrow(now)).toBe(true);
  });

  it('a paused session stands, but a run still at work counts on', () => {
    const paused: TimeFigures = { ...read, ticking: false, running: 1, steps: read.steps.map((s) => ({ ...s, state: s.state === 'Done' ? 'Done' : 'Paused' })) };
    const now = timesAt(paused, MIN);
    expect([now.wall_ms, now.worked_ms, now.agent_ms]).toEqual([10 * MIN, 10 * MIN, 14 * MIN]);
    expect(now.steps.map((s) => s.ms)).toEqual(paused.steps.map((s) => s.ms));
  });

  it('an ended session stands still, and a clock behind the read never takes time away', () => {
    const ended: TimeFigures = { ...read, ticking: false, running: 0, agents: read.agents.map((a) => ({ ...a, running: 0 })), steps: read.steps.map((s) => ({ ...s, state: 'Done' })) };
    const later = timesAt(ended, 50 * MIN);
    expect([later.wall_ms, later.worked_ms, later.agent_ms]).toEqual([10 * MIN, 9 * MIN, 13 * MIN]);
    expect(timesGrow(ended)).toBe(false);
    expect(timesAt(read, -5 * MIN)).toBe(read);
    // Across sessions there is no wall time, and it stays none.
    expect(timesAt({ ...read, wall_ms: null }, MIN).wall_ms).toBeNull();
    expect(averageStepMs([])).toBeNull();
  });

  it('reads the daemon\'s figures, and none from an older daemon', () => {
    expect(parseTimeFigures(JSON.parse(JSON.stringify(read)), 'times')).toEqual(read);
    expect(parseTimeFigures(undefined, 'times')).toBeNull();
    expect(() => parseTimeFigures({ ...read, worked_ms: 'x' }, 'times')).toThrow(/times\.worked_ms/u);
    expect(() => parseTimeFigures({ ...read, steps: [{ ...read.steps[0], state: 'Later' }] }, 'times')).toThrow(/times\.steps\[0\]\.state/u);
  });
});
