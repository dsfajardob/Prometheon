import { describe, expect, it } from 'vitest';
import type { CardTimelineEntry } from '@prometheon/contracts';
import { newestFirst, timelineTone, tonePresentation } from './timelineTone';
import type { TimelineTone } from './timelineTone';

type CardEntry = Pick<CardTimelineEntry, 'kind' | 'succeeded' | 'column' | 'label' | 'reason'>;
const card = (entry: Partial<CardEntry> & Pick<CardEntry, 'kind'>): TimelineTone =>
  timelineTone({ kind: 'card', entry: { succeeded: null, column: null, label: '', ...entry } });

describe('timelineTone: one rule for every timeline', () => {
  it('reads a card line red when it failed, orange when work did not land, yellow for an alert', () => {
    expect([
      card({ kind: 'Error' }),
      card({ kind: 'Invocation', succeeded: false }),
      card({ kind: 'Moved', column: 'Blocked', reason: 'failed' }),
    ]).toEqual(['error', 'error', 'error']);
    expect([
      card({ kind: 'Merge', succeeded: false, label: 'src/app.ts' }),
      card({ kind: 'Integration', succeeded: false }),
      card({ kind: 'Moved', column: 'Blocked', reason: 'merge_blocked' }),
      card({ kind: 'Moved', column: 'Blocked' }),
      card({ kind: 'HumanAction', label: 'stop' }),
    ]).toEqual(['caution', 'caution', 'caution', 'caution', 'caution']);
    expect([
      card({ kind: 'Limit', label: 'token budget' }),
      card({ kind: 'OutputCheck', succeeded: false }),
      card({ kind: 'Moved', column: 'InProgress', reason: 'findings_returned' }),
      card({ kind: 'HumanAction', label: 'send_back' }),
    ]).toEqual(['warning', 'warning', 'warning', 'warning']);
    expect([
      card({ kind: 'Invocation', succeeded: true }),
      card({ kind: 'Merge', succeeded: true, label: 'abc1234' }),
      card({ kind: 'Merge' }),
      card({ kind: 'Moved', column: 'Done', reason: 'finished' }),
      card({ kind: 'Moved', column: 'InProgress' }),
      card({ kind: 'HumanAction', label: 'approve' }),
    ]).toEqual(['normal', 'normal', 'normal', 'normal', 'normal', 'normal']);
  });

  it('reads the session timeline, Talk and the activity lists by the same rule', () => {
    expect([
      timelineTone({ kind: 'span', span: 'Stuck' }),
      timelineTone({ kind: 'span', span: 'Retry' }),
      timelineTone({ kind: 'span', span: 'FallbackModel' }),
      timelineTone({ kind: 'span', span: 'Work' }),
      timelineTone({ kind: 'mark', mark: { kind: 'Delivery', succeeded: false } }),
      timelineTone({ kind: 'mark', mark: { kind: 'Delivery', succeeded: true } }),
      timelineTone({ kind: 'mark', mark: { kind: 'Limit', succeeded: null } }),
    ]).toEqual(['error', 'warning', 'warning', 'normal', 'caution', 'normal', 'warning']);
    expect([
      timelineTone({ kind: 'talk', outcome: 'failed' }),
      timelineTone({ kind: 'talk', outcome: 'stopped' }),
      timelineTone({ kind: 'talk', note: 'limit' }),
      timelineTone({ kind: 'talk', note: 'ended', outcome: 'succeeded' }),
      timelineTone({ kind: 'talk' }),
    ]).toEqual(['error', 'warning', 'warning', 'normal', 'normal']);
    expect([
      'Build failed: exit code 2',
      'C-3 could not be merged: a conflict in src/app.ts',
      'C-2 is blocked until C-1 lands',
      'Retrying with a new try after a rate limit',
      'Quota warning: 80% of the week used',
      'Started Build',
      'Developer finished C-1',
    ].map((text) => timelineTone({ kind: 'activity', text }))).toEqual(['error', 'caution', 'caution', 'warning', 'warning', 'normal', 'normal']);
  });

  it('takes the level its writer gave a line, and guesses from words only for lines kept before levels', () => {
    expect([
      timelineTone({ kind: 'activity', text: 'Build failed', level: 'info' }),
      timelineTone({ kind: 'activity', text: 'C-3 was not merged', level: 'held_up' }),
      timelineTone({ kind: 'activity', text: 'Anything', level: 'warning' }),
      timelineTone({ kind: 'activity', text: 'Anything', level: 'error' }),
    ]).toEqual(['normal', 'caution', 'warning', 'error']);
    // A step or a card named in a line says nothing of how it went.
    expect([
      'Completed Error handling',
      'Started Rate limit middleware',
      'Rate limit middleware',
      "The step's run did not succeed",
      "The run's work could not be put on prometheon/session-adb7a3bd",
    ].map((text) => timelineTone({ kind: 'activity', text }))).toEqual(['normal', 'normal', 'normal', 'error', 'caution']);
  });

  it('reads a run by how it ended: failed red, stopped yellow, in the lanes as on a card', () => {
    expect([
      timelineTone({ kind: 'span', span: 'Work', succeeded: false }),
      timelineTone({ kind: 'span', span: 'Work', succeeded: false, errorClass: 'cancelled' }),
      timelineTone({ kind: 'span', span: 'Retry', succeeded: true }),
      timelineTone({ kind: 'card', entry: { kind: 'Invocation', label: '', succeeded: false, error_class: 'cancelled' } }),
      timelineTone({ kind: 'card', entry: { kind: 'Invocation', label: '', succeeded: false, error_class: 'timeout' } }),
    ]).toEqual(['error', 'warning', 'warning', 'warning', 'error']);
  });

  it('draws each tone with status tokens and a glyph, so no tone reads by colour alone', () => {
    const tones: readonly TimelineTone[] = ['error', 'caution', 'warning'];
    for (const tone of tones) {
      const look = tonePresentation(tone);
      expect([look.icon !== null, look.label !== null]).toEqual([true, true]);
      for (const cls of [look.mark, look.glyph, look.text]) expect(cls).toMatch(/^(?:bg|text)-status-|^prometheon-tone-caution-/);
    }
    expect(tonePresentation('normal')).toEqual({ mark: null, glyph: null, text: null, icon: null, label: null });
  });
});

describe('newestFirst', () => {
  it('puts the latest on top and keeps equal times in reverse of their given order', () => {
    const items = [{ id: 'a', at: 1 }, { id: 'b', at: 3 }, { id: 'c', at: 2 }, { id: 'd', at: 3 }];
    expect(newestFirst(items, (i) => i.at).map((i) => i.id)).toEqual(['d', 'b', 'c', 'a']);
    expect(items.map((i) => i.id)).toEqual(['a', 'b', 'c', 'd']);
  });
});
