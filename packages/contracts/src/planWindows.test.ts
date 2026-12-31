import { describe, expect, it } from 'vitest';
import type { PlanWindowState } from './bindings';
import { keepShareReadings, paceNote, timeToFull } from './planWindows';
import type { ShareReading } from './planWindows';

const MIN = 60_000;
const HOUR = 60 * MIN;
const NOW = Date.UTC(2026, 11, 30, 22, 0);

function windowAt(used: number | null, readAt: number, resetsAt: number | null = NOW + 4 * HOUR, key = '5h'): PlanWindowState {
  return {
    harness_id: 'ClaudeCode',
    sample: { window_key: key, label: key, used_percent: used, resets_at_utc_ms: resetsAt },
    read_at_utc_ms: readAt,
    level: 'ok',
  };
}

function reading(used: number, readAt: number, resetsAt: number | null = NOW + 4 * HOUR, key = '5h'): ShareReading {
  return { harnessId: 'ClaudeCode', windowKey: key, readAtUtcMs: readAt, usedPercent: used, resetsAtUtcMs: resetsAt };
}

describe('timeToFull', () => {
  const cases: ReadonlyArray<{ name: string; kept: ShareReading[]; w: PlanWindowState; full: number | null }> = [
    // 40% -> 50% in 30 min: 50% left at 20%/h is 2.5 h after the last reading.
    { name: 'rising use gives a time', kept: [reading(40, NOW - 30 * MIN)], w: windowAt(50, NOW), full: 2.5 * HOUR },
    { name: 'flat use gives nothing', kept: [reading(50, NOW - 30 * MIN)], w: windowAt(50, NOW), full: null },
    { name: 'falling use gives nothing', kept: [reading(60, NOW - 30 * MIN)], w: windowAt(50, NOW), full: null },
    { name: 'readings under ten minutes apart give nothing', kept: [reading(40, NOW - 9 * MIN)], w: windowAt(50, NOW), full: null },
    { name: 'one reading gives nothing', kept: [], w: windowAt(50, NOW), full: null },
    { name: 'a reset before full gives nothing', kept: [reading(40, NOW - 30 * MIN, NOW + 2 * HOUR)], w: windowAt(50, NOW, NOW + 2 * HOUR), full: null },
    { name: 'a reading over an hour old is not the last hour\'s pace', kept: [reading(40, NOW - 61 * MIN)], w: windowAt(50, NOW), full: null },
    { name: 'a window with no reset time still gets a time', kept: [reading(40, NOW - 30 * MIN, null)], w: windowAt(50, NOW, null), full: 2.5 * HOUR },
    // The window reset between the first two readings: 4 -> 14 in 15 min, not 2 -> 14 in 40 min.
    { name: 'a reading from the previous period is left out', kept: [reading(2, NOW - 40 * MIN, NOW - 20 * MIN), reading(4, NOW - 15 * MIN)], w: windowAt(14, NOW), full: (86 / 10) * 15 * MIN },
    // 80 -> 3 is a reset seen as a fall: the pace is measured from 3.
    { name: 'the pace runs from the last fall', kept: [reading(80, NOW - 50 * MIN), reading(3, NOW - 20 * MIN)], w: windowAt(13, NOW), full: (87 / 10) * 20 * MIN },
    { name: 'a full window gives nothing', kept: [reading(90, NOW - 30 * MIN)], w: windowAt(100, NOW), full: null },
    { name: 'a window with no share gives nothing', kept: [reading(40, NOW - 30 * MIN)], w: windowAt(null, NOW), full: null },
  ];
  for (const c of cases) {
    it(c.name, () => {
      const got = timeToFull(c.kept, c.w, NOW);
      if (c.full === null) expect(got).toBeNull();
      else expect(got).toBeCloseTo(c.full, 0);
    });
  }

  it('gives nothing while a limit holds the window', () => {
    expect(timeToFull([reading(40, NOW - 30 * MIN)], { ...windowAt(50, NOW), level: 'exhausted' }, NOW)).toBeNull();
  });

  it('counts from now, not from the last reading', () => {
    expect(timeToFull([reading(40, NOW - 40 * MIN)], windowAt(50, NOW - 10 * MIN), NOW)).toBeCloseTo(2.5 * HOUR - 10 * MIN, 0);
  });

  it('leaves out another window and another CLI', () => {
    const others = [reading(10, NOW - 30 * MIN, NOW + 4 * HOUR, 'weekly'), { ...reading(10, NOW - 30 * MIN), harnessId: 'Codex' }];
    expect(timeToFull(others, windowAt(50, NOW), NOW)).toBeNull();
  });
});

describe('paceNote', () => {
  it('says the time roughly', () => {
    expect(paceNote([reading(40, NOW - 30 * MIN)], windowAt(52, NOW), NOW)).toBe('At the last hour\'s pace: full in about 2 h');
    expect(paceNote([reading(40, NOW - 30 * MIN)], windowAt(90, NOW), NOW)).toBe('At the last hour\'s pace: full in about 6 min');
    expect(paceNote([reading(40, NOW - 30 * MIN)], windowAt(75, NOW), NOW)).toBe('At the last hour\'s pace: full in about 20 min');
    expect(paceNote([reading(10, NOW - 60 * MIN, NOW + 7 * 24 * HOUR, 'weekly')], windowAt(11, NOW, NOW + 7 * 24 * HOUR, 'weekly'), NOW))
      .toBe('At the last hour\'s pace: full in about 4 days');
  });

  it('is null when there is no time to say', () => {
    expect(paceNote([], windowAt(50, NOW), NOW)).toBeNull();
  });
});

describe('keepShareReadings', () => {
  it('adds a new reading once and keeps the same list when nothing is new', () => {
    const first = keepShareReadings([], [windowAt(40, NOW - 20 * MIN)], NOW);
    expect(first).toHaveLength(1);
    expect(keepShareReadings(first, [windowAt(40, NOW - 20 * MIN)], NOW)).toBe(first);
    expect(keepShareReadings(first, [windowAt(45, NOW)], NOW)).toHaveLength(2);
  });

  it('drops readings over an hour old and windows with no share', () => {
    const kept = [reading(10, NOW - 2 * HOUR), reading(20, NOW - 30 * MIN)];
    expect(keepShareReadings(kept, [windowAt(null, NOW)], NOW)).toEqual([reading(20, NOW - 30 * MIN)]);
  });
});
