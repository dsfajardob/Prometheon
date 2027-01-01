import { describe, expect, it } from 'vitest';
import type { BoardColumn, CardMoveReason, CardTimelineEntry, CardTimelineResponse } from '@prometheon/contracts';
import { cardCheckpoints, cardTimelineNewestFirst, lastLines, silenceWords, toolCallWords, waitsOnPurpose } from './cardTimelineModel';

const T0 = 1_700_000_000_000;
const moved = (seq: number, column: BoardColumn, at: number, reason?: CardMoveReason): CardTimelineEntry => ({
  seq, at_utc_ms: T0 + at, kind: 'Moved', label: '', column, ...(reason === undefined ? {} : { reason }),
});
const story = (...iterations: (readonly CardTimelineEntry[])[]): CardTimelineResponse => ({
  card_id: 'crd_1',
  iterations: iterations.map((entries, index) => ({ iteration: index + 1, entries: [...entries] })),
});
const marks = (column: BoardColumn, timeline: CardTimelineResponse | null, entered: number | null = null): readonly string[] =>
  cardCheckpoints({ column, column_entered_at_utc_ms: entered === null ? null : T0 + entered }, timeline).map((m) => `${m.id}:${m.state}:${m.atMs === null ? '-' : String(m.atMs - T0)}`);

describe('cardCheckpoints', () => {
  it('marks each checkpoint passed with the last time the card got there, and the one it stands on now', () => {
    const timeline = story([moved(1, 'InProgress', 1_000, 'started'), moved(2, 'ToTest', 5_000, 'checking')]);
    expect(marks('ToTest', timeline, 5_000)).toEqual(['Backlog:done:-', 'InProgress:done:1000', 'ToTest:current:5000', 'Done:todo:-']);
  });

  it('shows Human review only on a card that went there, and Done as reached', () => {
    const timeline = story([moved(1, 'InProgress', 1_000), moved(2, 'ToTest', 2_000), moved(3, 'HumanReview', 3_000), moved(4, 'Done', 4_000, 'finished')]);
    expect(marks('Done', timeline, 4_000)).toEqual(['Backlog:done:-', 'InProgress:done:1000', 'ToTest:done:2000', 'HumanReview:done:3000', 'Done:done:4000']);
    expect(marks('Backlog', null).map((m) => m.split(':')[0])).toEqual(['Backlog', 'InProgress', 'ToTest', 'Done']);
  });

  it('places a blocked card after the mark it reached, red: Failed when its run failed, else Blocked', () => {
    const failed = story([moved(1, 'InProgress', 1_000), moved(2, 'Blocked', 9_000, 'failed')]);
    expect(marks('Blocked', failed, 9_000)).toEqual(['Backlog:done:-', 'InProgress:done:1000', 'Failed:stopped:9000', 'ToTest:todo:-', 'Done:todo:-']);
    const conflict = story([moved(1, 'InProgress', 1_000), moved(2, 'ToTest', 2_000)], [moved(3, 'Blocked', 7_000, 'merge_blocked')]);
    expect(marks('Blocked', conflict, 7_000)).toEqual(['Backlog:done:-', 'InProgress:done:1000', 'ToTest:done:2000', 'Blocked:stopped:7000', 'Done:todo:-']);
    // Blocked with no story read yet: it stopped while in progress.
    expect(marks('Blocked', null)).toEqual(['Backlog:done:-', 'InProgress:done:-', 'Blocked:stopped:-', 'ToTest:todo:-', 'Done:todo:-']);
    // Blocked again, the second block not in the story read yet: the last move, not the first block's.
    expect(marks('Blocked', story([moved(1, 'InProgress', 1_000), moved(2, 'Blocked', 2_000, 'failed'), moved(3, 'ToTest', 2_500)]), 3_000))
      .toEqual(['Backlog:done:-', 'InProgress:done:1000', 'ToTest:done:2500', 'Blocked:stopped:3000', 'Done:todo:-']);
    // Blocked just now, its move not in the story read yet: it stands on its last move.
    expect(marks('Blocked', story([moved(1, 'InProgress', 1_000)]), 3_000))
      .toEqual(['Backlog:done:-', 'InProgress:done:1000', 'Blocked:stopped:3000', 'ToTest:todo:-', 'Done:todo:-']);
    // Blocked straight from the backlog: it never was in progress.
    expect(marks('Blocked', story([moved(1, 'Blocked', 2_000, 'prerequisite_blocked')]), 2_000))
      .toEqual(['Backlog:done:-', 'Blocked:stopped:2000', 'InProgress:todo:-', 'ToTest:todo:-', 'Done:todo:-']);
  });

  it('never marks as passed a step the card went past without stopping there', () => {
    const straight = story([moved(1, 'InProgress', 1_000), moved(2, 'Done', 4_000, 'finished')]);
    expect(marks('Done', straight, 4_000)).toEqual(['Backlog:done:-', 'InProgress:done:1000', 'ToTest:skipped:-', 'Done:done:4000']);
  });

  it('sends the later marks back to be done again when QA returns the card', () => {
    const timeline = story([moved(1, 'InProgress', 1_000), moved(2, 'ToTest', 2_000), moved(3, 'InProgress', 3_000, 'findings_returned')]);
    expect(marks('InProgress', timeline, 3_000)).toEqual(['Backlog:done:-', 'InProgress:current:3000', 'ToTest:todo:-', 'Done:todo:-']);
  });
});

describe('what the agent does now, in words', () => {
  it('says how fresh the last sign of life is, and only a long silence as quiet', () => {
    expect(silenceWords(1_200)).toEqual({ key: 'cardLive.updatedNow', params: {}, quiet: false });
    expect(silenceWords(12_400)).toEqual({ key: 'cardLive.updatedSeconds', params: { n: 12 }, quiet: false });
    expect(silenceWords(90_000)).toEqual({ key: 'cardLive.updatedMinutes', params: { n: 1 }, quiet: false });
    expect(silenceWords(185_000)).toEqual({ key: 'cardLive.quiet', params: { n: 3 }, quiet: true });
    expect(silenceWords(2 * 3_600_000 + 60_000)).toEqual({ key: 'cardLive.quietHours', params: { n: 2 }, quiet: true });
    expect(silenceWords(-50)).toEqual({ key: 'cardLive.updatedNow', params: {}, quiet: false });
  });

  it('does not call a silence quiet while the agent waits on purpose', () => {
    expect([waitsOnPurpose({ kind: 'waiting_answer' }), waitsOnPurpose({ kind: 'thinking' }), waitsOnPurpose(null)]).toEqual([true, false, false]);
  });

  it('words a tool call as the inspector does, and a test command as tests', () => {
    expect(toolCallWords('Read', 'src/app.ts')).toBe('Reading src/app.ts');
    expect(toolCallWords('Bash', '{"command":"pnpm vitest run"}')).toBe('Running tests: pnpm vitest run');
    expect(toolCallWords('Bash', 'git status')).toBe('Running a command: git status');
    expect(toolCallWords('Bash', 'cd web && CI=1 npm run test:unit')).toBe('Running tests: cd web && CI=1 npm run test:unit');
    expect(toolCallWords('Bash', 'cargo test -p flow-engine')).toBe('Running tests: cargo test -p flow-engine');
    // A command that only names tests runs none.
    expect(toolCallWords('Bash', 'ls tests/')).toBe('Running a command: ls tests/');
    expect(toolCallWords('Bash', 'git add src/spec/a.ts')).toBe('Running a command: git add src/spec/a.ts');
    expect(toolCallWords('Write', null)).toBe('Writing a file');
    expect(toolCallWords('mcp__lint__check', 'src')).toBe('Using mcp__lint__check: src');
  });

  it('keeps the last lines of the thinking, cut at a word', () => {
    expect(lastLines('one\n\ntwo\nthree\nfour\n', 2, 100)).toBe('three\nfour');
    expect(lastLines('alpha beta gamma delta', 1, 12)).toBe('…gamma delta');
  });
});

describe('cardTimelineNewestFirst', () => {
  it('puts the latest round on top and the latest line of each round first', () => {
    const timeline = story([moved(1, 'InProgress', 1_000), moved(2, 'ToTest', 2_000)], [moved(3, 'InProgress', 3_000), moved(4, 'Done', 4_000)]);
    expect(cardTimelineNewestFirst(timeline).map((g) => [g.iteration, g.entries.map((e) => e.seq)])).toEqual([[2, [4, 3]], [1, [2, 1]]]);
    expect(timeline.iterations[0]?.entries.map((e) => e.seq)).toEqual([1, 2]);
  });
});
