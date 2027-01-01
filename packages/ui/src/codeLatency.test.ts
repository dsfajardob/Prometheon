import { describe, expect, it } from 'vitest';
import { codeLatencyText, codeRoundsLeftMs, formatElapsedClock } from './codeLatency';
import type { CodeLatencyFacts } from './codeLatency';

const idle: CodeLatencyFacts = {
  status: null, startedAtMs: null, nowMs: 100_000, round: 1, maxRounds: null, lastMs: null, typicalMs: null, timeoutSecs: 300,
};

describe('the Code node time line', () => {
  it('says each state of the contract in plain words', () => {
    const say = (facts: Partial<CodeLatencyFacts>): string => codeLatencyText({ ...idle, ...facts }, { locale: 'en' });
    expect(say({})).toBe('Not run here yet · stops after 5 min');
    expect(say({ typicalMs: undefined })).toBe('Stops after 5 min');
    expect(say({ typicalMs: 4_000 })).toBe('Usually about 4 s');
    expect(say({ typicalMs: 4_000, maxRounds: 7 })).toBe('About 4 s a round · up to 7 rounds');
    expect(say({ status: 'Running', startedAtMs: 93_000, typicalMs: 4_000 })).toBe('0:07 · usually about 4 s');
    expect(say({ status: 'Running', startedAtMs: 98_000, typicalMs: 4_000, maxRounds: 7, round: 3 }))
      .toBe('Round 3 of up to 7 · 0:02 · about 18 s left at most');
    // Past the usual time of the last round: no time left to promise, the plain line.
    expect(say({ status: 'Running', startedAtMs: 91_000, typicalMs: 4_000, maxRounds: 7, round: 7 })).toBe('Round 7 of up to 7 · 0:09');
    expect(codeLatencyText({ ...idle, status: 'Running', startedAtMs: 91_000, typicalMs: 4_000, maxRounds: 7, round: 7 }, { locale: 'en', sayRound: false }))
      .toBe('0:09 · stops after 5 min');
    expect(say({ status: 'Succeeded', lastMs: 3_200 })).toBe('Took 3.2s');
    expect(say({ status: 'Succeeded', lastMs: 3_200, maxRounds: 7, round: 5 })).toBe('5 rounds · the last took 3.2s');
  });

  it('counts the running round as not done and never goes below zero', () => {
    // Round 3 of 7 is running: rounds 3 to 7 are left, less what round 3 already took.
    expect(codeRoundsLeftMs(4_000, 7, 3, 2_000)).toBe(18_000);
    expect(codeRoundsLeftMs(4_000, 7, 7, 9_000)).toBe(0);
    expect(formatElapsedClock(3_723_000)).toBe('1:02:03');
  });
});
