import { afterEach, describe, expect, it, vi } from 'vitest';
import { createLabApiClient } from './labApiClient';

const PREFLIGHT = {
  source: { kind: 'session', session_id: 'ses_1' }, agent_id: 'agt_coach', harness_id: 'codex', model: null, plan_label: null,
  runs: 1, estimated_tokens: { input_tokens: 10, output_tokens: 2 }, estimated_cost_usd: null, preflight_hash: 'h1',
};

describe('lab client review preflight', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it.each([
    ['keeps the file-access sentence the daemon sends', "Codex can still read this project's files during the review: its reading cannot be turned off.", "Codex can still read this project's files during the review: its reading cannot be turned off."],
    ['reads a missing sentence as none', undefined, null],
  ])('%s', async (_name, sent, expected) => {
    const body = sent === undefined ? PREFLIGHT : { ...PREFLIGHT, file_access: sent };
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })));
    const client = createLabApiClient('http://127.0.0.1:1', () => 'prj_1');
    const answer = await client.requestReview({ source: { kind: 'session', session_id: 'ses_1' } });
    expect('review_id' in answer).toBe(false);
    expect('file_access' in answer ? answer.file_access : 'missing').toBe(expected);
  });
});
