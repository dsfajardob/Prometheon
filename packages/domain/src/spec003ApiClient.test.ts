import { afterEach, describe, expect, it, vi } from 'vitest';
import { parseFlowValue } from './apiClient';
import { createEstimateApiClient } from './estimateApiClient';
import { parseSession } from './spec003ApiClient';
import { makeSession } from './testing';

/** A wire session whose round team has one member of `role`. */
function withRole(role: unknown): unknown {
  const member = { node_id: 'web_dev', agent_name: 'Web Dev', role, card_ids: ['crd_1'] };
  return { ...makeSession({ id: 'ses_team' }), round_team: { round: 1, members: [member], off_round_node_ids: [] } };
}

describe('spec003ApiClient session estimates', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('keeps the first and the current estimate of a session, and leaves them out when absent', () => {
    const estimate = { duration_secs: { min: 600, max: 1800 }, cards: {}, unestimated_card_ids: ['crd_9'], computed_at_utc_ms: 7 };
    const parsed = parseSession({ ...makeSession({ id: 'ses_est' }), first_estimate: estimate, current_estimate: null });
    expect(parsed.first_estimate?.duration_secs).toEqual({ min: 600, max: 1800 });
    expect(parsed.first_estimate?.unestimated_card_ids).toEqual(['crd_9']);
    expect(parsed.current_estimate).toBeNull();
    expect('first_estimate' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
  });

  it('keeps the appetite chosen, the one resolved and when it was passed; refuses an unknown size', () => {
    const parsed = parseSession({ ...makeSession({ id: 'ses_app' }), appetite: 'auto', resolved_appetite: 'medium', appetite_warned_at_utc_ms: 9 });
    expect([parsed.appetite, parsed.resolved_appetite, parsed.appetite_warned_at_utc_ms]).toEqual(['auto', 'medium', 9]);
    expect('resolved_appetite' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
    expect(() => parseSession({ ...makeSession({ id: 'ses_bad' }), appetite: 'huge' })).toThrow(/AppetiteChoice/);
  });

  it('reads the minutes of each appetite from both estimate answers, and leaves them out when absent', async () => {
    const policy = { small_minutes: 20, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.5 };
    const answers = [{ sizes: [], appetite_policy: policy }, { estimate: { duration_secs: { min: 0, max: 0 }, cards: {}, computed_at_utc_ms: 1 }, actuals: {}, appetite_policy: policy }, { sizes: [] }];
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(answers.shift())))));
    const client = createEstimateApiClient('http://127.0.0.1:1');
    expect((await client.preRun('flw', 'prj')).appetite_policy).toEqual(policy);
    expect((await client.session('ses')).appetite_policy).toEqual(policy);
    expect('appetite_policy' in await client.preRun('flw', 'prj')).toBe(false);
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

describe('asset kinds in both API clients', () => {
  it.each([['Audio', 'Audio'], ['Data', 'Data'], ['Hologram', 'Binary']])('reads %s as %s and never throws', (raw, kind) => {
    const asset = { id: 'a1', filename: 'f', kind: raw, mime: 'x/y', size_bytes: 1, producer_agent: 'p', created_at_utc_ms: 1 };
    expect(parseSession({ ...makeSession({ id: 'ses_kind' }), assets: [asset] }).assets[0]?.kind).toBe(kind);
    const handle = { hash: 'h', kind: raw, mime: 'x/y', size_bytes: 1, filename: 'f', producer_node: 'n' };
    expect(parseFlowValue({ Asset: handle }, 'value')).toEqual({ Asset: { ...handle, kind } });
  });
});
