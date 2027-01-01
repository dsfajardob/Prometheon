import { describe, expect, it } from 'vitest';
import type { Session } from '@prometheon/contracts';
import { groupSessionsForPage, sessionDurationMs, sessionEndMs } from './sessionsPage';
import { makeSession, makeTurn } from './testing/sessionFixtures';

const T = 1_700_000_000_000;
const MIN = 60_000;

const ses = (id: string, overrides: Partial<Session>): Session => makeSession({ id, title: id, ...overrides });

describe('Sessions page groups (W7-LIVE)', () => {
  const sessions: readonly Session[] = [
    ses('run_old', { status: 'Running', created_at_utc_ms: T, project_name: 'alfredito' }),
    ses('run_new', { status: 'BetweenRounds', created_at_utc_ms: T + 5 * MIN, project_name: 'calc' }),
    ses('pausing', { status: 'Pausing', created_at_utc_ms: T + 2 * MIN }),
    ses('asks', { status: 'NeedsYou', created_at_utc_ms: T + MIN }),
    ses('blocked', { status: 'BlockedNeedsYou', created_at_utc_ms: T + 3 * MIN }),
    ses('paused', { status: 'Paused', created_at_utc_ms: T + 4 * MIN }),
    ses('done_early', { status: 'Completed', created_at_utc_ms: T, turns: [makeTurn({ id: 'trn_1', ended_at_utc_ms: T + 10 * MIN })] }),
    ses('failed_late', { status: 'Failed', created_at_utc_ms: T, updated_at_utc_ms: T + 30 * MIN }),
    ses('cancelled', { status: 'Cancelled', created_at_utc_ms: T, finished_by_user_at_utc_ms: T + 20 * MIN, updated_at_utc_ms: T + 40 * MIN }),
    ses('stopped', { status: 'StoppedAtLimit', created_at_utc_ms: T, updated_at_utc_ms: T + 15 * MIN }),
    // Never listed: inside another session, archived, deleted.
    ses('child', { status: 'Running', created_at_utc_ms: T + 9 * MIN, child_of: { parent_session_id: 'run_old', top_session_id: 'run_old', parent_node_id: 'n', parent_run_key: 'k', attempt: 1, depth: 1, session_path: ['run_old'], start_commits: {} } }),
    ses('archived', { status: 'Completed', archived_at_utc_ms: T }),
    ses('deleted', { status: 'Running', deleted_at_utc_ms: T }),
  ];
  const ids = (list: readonly Session[]): string[] => list.map((s) => s.id);

  it('puts every top session in Running, Needs you or Finished, newest first', () => {
    const groups = groupSessionsForPage(sessions, '');
    // Work goes on while pausing or between rounds; newest start first.
    expect(ids(groups.running)).toEqual(['run_new', 'pausing', 'run_old']);
    // A question, a blocked card and a pause all wait for the person.
    expect(ids(groups.needs_you)).toEqual(['paused', 'blocked', 'asks']);
    // Ended ones by when they ended: the last step's end, else the Finish, else the last change.
    expect(ids(groups.finished)).toEqual(['failed_late', 'cancelled', 'stopped', 'done_early']);
  });

  it('finds sessions by their name or their project name, ignoring case', () => {
    expect(ids(groupSessionsForPage(sessions, '  ALFRED ').running)).toEqual(['run_old']);
    const byName = groupSessionsForPage(sessions, 'paus');
    expect([ids(byName.running), ids(byName.needs_you), ids(byName.finished)]).toEqual([['pausing'], ['paused'], []]);
  });

  it('counts a session going on up to now and an ended one up to its end', () => {
    const running = ses('r', { status: 'NeedsYou', created_at_utc_ms: T });
    expect(sessionEndMs(running)).toBeNull();
    expect(sessionDurationMs(running, T + 61_000)).toBe(61_000);
    expect(sessionDurationMs(running, T + 62_000)).toBe(62_000);
    const done = sessions.find((s) => s.id === 'done_early');
    expect(done === undefined ? null : [sessionEndMs(done), sessionDurationMs(done, T + 999 * MIN)]).toEqual([T + 10 * MIN, 10 * MIN]);
    // A clock behind the start never gives a negative time.
    expect(sessionDurationMs(running, T - 5_000)).toBe(0);
  });

  it('stops a paused session when its work stopped: the pause, or the end of the step that ran on after it', () => {
    const paused = (turnEnd: number | null, pausedAt: number | null): Session => ses('p', {
      status: 'Paused', created_at_utc_ms: T, updated_at_utc_ms: T + 90 * MIN, paused_at_utc_ms: pausedAt,
      turns: turnEnd === null ? [] : [makeTurn({ id: 't1', status: 'Done', ended_at_utc_ms: turnEnd })],
    });
    // Asked at 30 min while a step ran on to 37 min: the clock stays at 37 min, with no jump back.
    expect(sessionDurationMs(paused(T + 37 * MIN, T + 30 * MIN), T + 99 * MIN)).toBe(37 * MIN);
    expect(sessionDurationMs(paused(T + 20 * MIN, T + 30 * MIN), T + 99 * MIN)).toBe(30 * MIN);
    // Without a pause time, the last step's end, not the last change.
    expect(sessionDurationMs(paused(T + 20 * MIN, null), T + 99 * MIN)).toBe(20 * MIN);
    expect(sessionDurationMs(paused(null, null), T + 99 * MIN)).toBe(90 * MIN);
    // The daemon's stamp of when its work stopped wins.
    expect(sessionDurationMs({ ...paused(T + 37 * MIN, T + 30 * MIN), work_stopped_at_utc_ms: T + 38 * MIN }, T + 99 * MIN)).toBe(38 * MIN);
  });
});
