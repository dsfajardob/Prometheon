import { describe, expect, it } from 'vitest';
import type { SessionStatus } from '@prometheon/contracts';
import { filterByStateGroup, sessionStateGroup, stateChips } from './sessionStateFilter';

const of = (...statuses: SessionStatus[]): { status: SessionStatus }[] => statuses.map((status) => ({ status }));

describe('the state a session is filtered by', () => {
  it.each<[SessionStatus, string]>([
    ['NeedsYou', 'needsYou'], ['BlockedNeedsYou', 'needsYou'],
    ['Running', 'running'], ['Pausing', 'running'], ['BetweenRounds', 'running'],
    ['Paused', 'paused'], ['Completed', 'finished'], ['Failed', 'failed'],
    ['Stopped', 'stopped'], ['StoppedAtLimit', 'stopped'], ['Cancelled', 'stopped'],
  ])('%s falls under %s', (status, group) => {
    expect(sessionStateGroup(status)).toBe(group);
  });

  it('draws a chip only for a state that has sessions, in a fixed order', () => {
    expect(stateChips(of('Completed', 'Failed', 'Completed', 'Cancelled', 'NeedsYou', 'StoppedAtLimit'))).toEqual(['needsYou', 'finished', 'failed', 'stopped']);
  });

  it('draws none below six sessions or when every session is in one state', () => {
    expect(stateChips(of('Completed', 'Failed', 'Running', 'Paused', 'NeedsYou'))).toEqual([]);
    expect(stateChips(of('Completed', 'Completed', 'Completed', 'Completed', 'Completed', 'Completed', 'Completed'))).toEqual([]);
    expect(stateChips(of('Stopped', 'Cancelled', 'StoppedAtLimit', 'Stopped', 'Cancelled', 'Stopped'))).toEqual([]);
    expect(stateChips(of('Completed', 'Completed', 'Completed', 'Completed', 'Completed', 'Failed'))).toEqual(['finished', 'failed']);
  });

  it('keeps the sessions of the chosen state, in their order, and every session with none chosen', () => {
    const list = [{ id: 1, status: 'Stopped' as const }, { id: 2, status: 'Running' as const }, { id: 3, status: 'Cancelled' as const }];
    expect(filterByStateGroup(list, 'stopped').map((s) => s.id)).toEqual([1, 3]);
    expect(filterByStateGroup(list, null)).toBe(list);
  });
});
