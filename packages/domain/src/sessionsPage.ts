import type { RunStatus, Session, SessionStatus } from '@prometheon/contracts';

/** The three groups of the Sessions page, in the order the page shows them. */
export type SessionsGroupKey = 'running' | 'needs_you' | 'finished';

export const SESSIONS_GROUP_KEYS: readonly SessionsGroupKey[] = ['running', 'needs_you', 'finished'];

/**
 * Where a session stands on the Sessions page: its work goes on (`Pausing` still finishes its CLI
 * runs, `BetweenRounds` starts its next round by itself), it waits for the person (a question, a
 * blocked card, a pause to resume), or it ended.
 */
export function sessionsGroupOf(status: SessionStatus): SessionsGroupKey {
  switch (status) {
    case 'Running': case 'Pausing': case 'BetweenRounds': return 'running';
    case 'NeedsYou': case 'BlockedNeedsYou': case 'Paused': return 'needs_you';
    case 'Completed': case 'Failed': case 'Stopped': case 'StoppedAtLimit': case 'Cancelled': return 'finished';
    default: return status satisfies never;
  }
}

/** The session ended: its duration is fixed. */
export function sessionHasEnded(status: SessionStatus): boolean {
  return sessionsGroupOf(status) === 'finished';
}

/**
 * When an ended session's work ended: the end of its last step, else the person's Finish, else its
 * last change (a session cancelled before any step ended). `null` while it goes on.
 */
export function sessionEndMs(session: Session): number | null {
  if (!sessionHasEnded(session.status)) return null;
  return Math.max(session.created_at_utc_ms, lastStepEndMs(session) ?? session.finished_by_user_at_utc_ms ?? session.updated_at_utc_ms);
}

/** When the session's last step ended, `null` when none did. */
function lastStepEndMs(session: Session): number | null {
  let end: number | null = null;
  for (const turn of session.turns) {
    if (turn.ended_at_utc_ms != null) end = Math.max(end ?? 0, turn.ended_at_utc_ms);
  }
  return end;
}

/**
 * When a session's clock stopped: its end once it ended; for a `Paused` session, when its work
 * stopped (the daemon stamps it as the session becomes `Paused`; on a session paused before that
 * stamp existed, the later of the pause and its last step's end, as the pause is asked before the
 * steps running then finish; else its last change); `null` while its clock runs. A session resumed
 * after a pause counts on from its start.
 */
export function sessionClockStoppedAtMs(session: Session): number | null {
  if (session.status === 'Paused') {
    if (session.work_stopped_at_utc_ms != null) return Math.max(session.created_at_utc_ms, session.work_stopped_at_utc_ms);
    const stepEnd = lastStepEndMs(session);
    const paused = session.paused_at_utc_ms ?? null;
    const stopped = paused === null ? stepEnd : Math.max(paused, stepEnd ?? paused);
    return Math.max(session.created_at_utc_ms, stopped ?? session.updated_at_utc_ms);
  }
  return sessionEndMs(session);
}

/** A session's duration: from its start to when its clock stopped, or to `nowMs` while it runs. Never negative. */
export function sessionDurationMs(session: Session, nowMs: number): number {
  return Math.max(0, (sessionClockStoppedAtMs(session) ?? nowMs) - session.created_at_utc_ms);
}

/** A flow run followed outside a session still goes on: it waits for a place or runs. */
export function flowRunGoesOn(status: RunStatus | null): boolean {
  return status === 'Queued' || status === 'Running';
}

export type SessionsGroups = Readonly<Record<SessionsGroupKey, readonly Session[]>>;

/** A top session in the everyday lists: not inside another session, not deleted, not archived. */
function listed(session: Session): boolean {
  return session.child_of == null && session.deleted_at_utc_ms == null && session.archived_at_utc_ms == null;
}

/** Whether the search (already trimmed and lower-cased) finds the session by its name or its project's. */
function found(session: Session, query: string): boolean {
  return query.length === 0 || session.title.toLowerCase().includes(query) || session.project_name.toLowerCase().includes(query);
}

/**
 * Every top session of every project, grouped for the Sessions page, newest first in each group:
 * the ones going on and the ones waiting by when they started (a row keeps its place while its
 * session works), the ended ones by when they ended. `query` keeps the sessions whose name or
 * project name holds it, ignoring case.
 */
export function groupSessionsForPage(sessions: readonly Session[], query: string): SessionsGroups {
  const q = query.trim().toLowerCase();
  const groups: Record<SessionsGroupKey, Session[]> = { running: [], needs_you: [], finished: [] };
  for (const session of sessions) {
    if (listed(session) && found(session, q)) groups[sessionsGroupOf(session.status)].push(session);
  }
  const newestStart = (a: Session, b: Session): number => b.created_at_utc_ms - a.created_at_utc_ms || a.id.localeCompare(b.id);
  groups.running.sort(newestStart);
  groups.needs_you.sort(newestStart);
  groups.finished.sort((a, b) => (sessionEndMs(b) ?? 0) - (sessionEndMs(a) ?? 0) || newestStart(a, b));
  return groups;
}
