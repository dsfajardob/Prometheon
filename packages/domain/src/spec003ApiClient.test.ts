import { describe, expect, it } from 'vitest';
import { parseSession } from './spec003ApiClient';
import { makeSession } from './testing';

/** A wire session whose round team has one member of `role`. */
function withRole(role: unknown): unknown {
  const member = { node_id: 'web_dev', agent_name: 'Web Dev', role, card_ids: ['crd_1'] };
  return { ...makeSession({ id: 'ses_team' }), round_team: { round: 1, members: [member], off_round_node_ids: [] } };
}

describe('spec003ApiClient session estimates', () => {
  it('keeps the first and the current estimate of a session, and leaves them out when absent', () => {
    const estimate = { duration_secs: { min: 600, max: 1800 }, cards: {}, unestimated_card_ids: ['crd_9'], computed_at_utc_ms: 7 };
    const parsed = parseSession({ ...makeSession({ id: 'ses_est' }), first_estimate: estimate, current_estimate: null });
    expect(parsed.first_estimate?.duration_secs).toEqual({ min: 600, max: 1800 });
    expect(parsed.first_estimate?.unestimated_card_ids).toEqual(['crd_9']);
    expect(parsed.current_estimate).toBeNull();
    expect('first_estimate' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
  });
});

describe('spec003ApiClient round team', () => {
  it('reads owner and verifier roles and refuses any other role', () => {
    expect(parseSession(withRole('owner')).round_team?.members[0]?.role).toBe('owner');
    expect(parseSession(withRole('verifier')).round_team?.members[0]?.role).toBe('verifier');
    for (const role of ['checker', 'Owner', null, undefined]) {
      expect(() => parseSession(withRole(role))).toThrow('Invalid RoundTeamRole for Session.round_team.members[0].role');
    }
  });
});
