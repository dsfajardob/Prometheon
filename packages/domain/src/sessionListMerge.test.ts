import { describe, expect, it } from 'vitest';
import { mergeWatchedSessionList } from './sessionStore';
import { makeSession } from './testing/sessionFixtures';

const T = 1_700_000_000_000;

describe('the app-wide watch reading the session list again (W7-LIVE)', () => {
  const open = makeSession({ id: 'ses_open', status: 'Running', updated_at_utc_ms: T, current_round: 2 });
  const other = makeSession({ id: 'ses_other', status: 'Running', updated_at_utc_ms: T });
  const followed = (id: string): boolean => id === 'ses_open';

  it('keeps the open session as the store holds it, even newer in the list or missing from it', () => {
    const listCopy = makeSession({ ...open, updated_at_utc_ms: T + 5, current_round: 3 });
    const merged = mergeWatchedSessionList([open, other], [listCopy, other], followed);
    // Nothing changed for the store: no new list, no render.
    expect(merged).toBeNull();
    // A folder the daemon cannot open for a moment leaves the session out of the list: it stays.
    expect(mergeWatchedSessionList([open, other], [other], followed)).toBeNull();
    expect(mergeWatchedSessionList([open, other], [], followed)).toEqual([open]);
  });

  it('takes a newer copy of another session, keeps an older or same one, adds new ones and drops gone ones', () => {
    const ended = makeSession({ ...other, status: 'Completed', updated_at_utc_ms: T + 9 });
    const started = makeSession({ id: 'ses_trigger', status: 'Running', updated_at_utc_ms: T + 9 });
    const merged = mergeWatchedSessionList([open, other], [open, ended, started], followed);
    expect(merged?.map((s) => [s.id, s.status])).toEqual([['ses_open', 'Running'], ['ses_other', 'Completed'], ['ses_trigger', 'Running']]);
    expect(merged?.[0]).toBe(open);
    const stale = makeSession({ ...other, status: 'Failed', updated_at_utc_ms: T - 1 });
    expect(mergeWatchedSessionList([open, other], [open, stale], followed)).toBeNull();
    expect(mergeWatchedSessionList([open, other], [open], followed)?.map((s) => s.id)).toEqual(['ses_open']);
  });
});
