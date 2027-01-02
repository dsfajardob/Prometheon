import type { SessionStatus } from '@prometheon/contracts';

/** The states a project's session list can be narrowed to, in the order their chips are drawn. */
export const SESSION_STATE_GROUPS = ['needsYou', 'running', 'paused', 'finished', 'failed', 'stopped'] as const;
export type SessionStateGroup = (typeof SESSION_STATE_GROUPS)[number];

/** Below this many sessions the list is short enough to read whole: no chips. */
export const STATE_CHIPS_MIN_SESSIONS = 6;

/** The status whose words a group's chip borrows, so a chip says what the rows' badges say. */
export const STATE_GROUP_WORDS: Readonly<Record<SessionStateGroup, SessionStatus>> = {
  needsYou: 'NeedsYou', running: 'Running', paused: 'Paused', finished: 'Completed', failed: 'Failed', stopped: 'Stopped',
};

/** Where a session falls: work that still goes on (a pause on its way, the wait for the next round) is Running; every stop is Stopped. */
export function sessionStateGroup(status: SessionStatus): SessionStateGroup {
  switch (status) {
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'needsYou';
    case 'Running':
    case 'Pausing':
    case 'BetweenRounds':
      return 'running';
    case 'Paused':
      return 'paused';
    case 'Completed':
      return 'finished';
    case 'Failed':
      return 'failed';
    case 'Stopped':
    case 'StoppedAtLimit':
    case 'Cancelled':
      return 'stopped';
    default:
      return status satisfies never;
  }
}

/**
 * The chips worth drawing: one per group that has a session, and none at all unless the list holds
 * at least `STATE_CHIPS_MIN_SESSIONS` sessions in at least two groups (one group would narrow nothing).
 */
export function stateChips(sessions: readonly { readonly status: SessionStatus }[]): readonly SessionStateGroup[] {
  if (sessions.length < STATE_CHIPS_MIN_SESSIONS) return [];
  const held = new Set(sessions.map((s) => sessionStateGroup(s.status)));
  return held.size < 2 ? [] : SESSION_STATE_GROUPS.filter((group) => held.has(group));
}

/** The sessions of one group, or all of them when no group is chosen. */
export function filterByStateGroup<S extends { readonly status: SessionStatus }>(sessions: readonly S[], group: SessionStateGroup | null): readonly S[] {
  return group === null ? sessions : sessions.filter((s) => sessionStateGroup(s.status) === group);
}
