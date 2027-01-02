import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PluginRunBatchEvent } from '@prometheon/contracts';
import { PluginHostApiError, createPluginHostApiClient, parsePluginHostRefusal } from './pluginHostApiClient';

const SAMPLE_BATCH = {
  batch_id: 'prb_1',
  plugin_id: 'prompt-lab',
  title: 'Tone comparison',
  group: 'exp_1',
  state: 'awaiting_confirmation',
  limits: { max_runs: 12, max_tokens: 400_000, max_cost_usd: 2.5, run_timeout_secs: 300 },
  preflight: {
    runs: 2,
    follow_up_runs: 1,
    runs_with_write_tools: 1,
    runs_reading_records: 1,
    runs_per_plan: [{ harness_id: 'ClaudeCode', plan_label: 'Max', runs: 3 }],
    estimated_tokens: { input_tokens: 1_200, output_tokens: 600 },
    estimated_cost_usd: 0.15,
    estimated_from_past_runs: 5,
    exceeded_limits: [],
    file_access: ['Run c1 can still read files.'],
    preflight_hash: 'hash_v1',
  },
  runs: [
    { key: 'c1/a', label: 'Case 1 · A', agent_id: 'agt_1', harness_id: 'ClaudeCode', model: 'sonnet', state: 'queued', starts: 0 },
  ],
  follow_ups_left: [{ agent_id: 'agt_judge', model: 'sonnet', tools: 'none', runs: 1, label: 'Judge' }],
  starts: 0,
  spent_tokens: { input_tokens: 0, output_tokens: 0 },
  requested_at_utc_ms: 1_700_000_000_000,
  notes: ['One note.'],
};

const SAMPLE_PROPOSAL_VIEW = {
  proposal: {
    proposal_id: 'ppr_1',
    plugin_id: 'prompt-lab',
    target: { kind: 'agent_main_prompt', agent_id: 'agt_1' },
    before: 'Old prompt.',
    proposed: 'New prompt.',
    diff: '@@ -1 +1 @@\n-Old prompt.\n+New prompt.',
    reason: 'Higher accuracy across 4 cases.',
    group: 'exp_1',
    evidence: { session_id: 'ses_1', run_ids: ['run_1'], note: 'Experiment 1' },
    author_agent_id: 'agt_coach',
    status: 'pending',
    app_wide: true,
    created_at_utc_ms: 1_700_000_000_000,
  },
  impact: {
    before: { runs: 6, succeeded: 4, outputs_refused: 1, stuck: 0, fallback_moves: 1 },
    after: { runs: 6, succeeded: 6, outputs_refused: 0, stuck: 0, fallback_moves: 0 },
    min_runs_threshold: 5,
  },
};

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('pluginHostApiClient', () => {
  it('calls every run-batch and proposal route with encoded queries and bodies, and parses answers', async () => {
    const calls: { url: string; method: string; body: string | null }[] = [];
    const routes = new Map<string, unknown>([
      ['GET /api/plugins/prompt-lab/run-batches?project_id=prj_1&group=exp_1&open_only=true', { batches: [SAMPLE_BATCH] }],
      ['GET /api/plugin-run-batches?project_id=prj_1&open_only=true', { batches: [SAMPLE_BATCH] }],
      ['GET /api/plugins/prompt-lab/run-batches/prb_1?project_id=prj_1', SAMPLE_BATCH],
      ['POST /api/plugins/prompt-lab/run-batches/prb_1/confirm', { ...SAMPLE_BATCH, state: 'running', confirmed_at_utc_ms: 2 }],
      ['POST /api/plugins/prompt-lab/run-batches/prb_1/decline', { ...SAMPLE_BATCH, state: 'declined', ended_at_utc_ms: 3 }],
      ['POST /api/plugins/prompt-lab/run-batches/prb_1/cancel', { ...SAMPLE_BATCH, state: 'stopped', reason: { kind: 'user_stopped' }, ended_at_utc_ms: 4 }],
      ['GET /api/plugins/prompt-lab/run-batches/prb_1/output?project_id=prj_1&key=c1%2Fa', { batch_id: 'prb_1', key: 'c1/a', run_id: 'run_1', text: 'Hello', truncated: true }],
      ['GET /api/plugins/prompt-lab/proposals?project_id=prj_1&group=exp_1&status=pending', { proposals: [SAMPLE_PROPOSAL_VIEW] }],
      ['GET /api/plugin-proposals?project_id=prj_1', { proposals: [SAMPLE_PROPOSAL_VIEW] }],
      ['POST /api/plugins/prompt-lab/proposals/ppr_1/accept', { ...SAMPLE_PROPOSAL_VIEW, proposal: { ...SAMPLE_PROPOSAL_VIEW.proposal, status: 'accepted_after_edit', applied: 'Edited.' } }],
      ['POST /api/plugins/prompt-lab/proposals/ppr_1/refuse', { ...SAMPLE_PROPOSAL_VIEW, proposal: { ...SAMPLE_PROPOSAL_VIEW.proposal, status: 'refused' } }],
      ['POST /api/plugins/prompt-lab/proposals/ppr_1/undo', { ...SAMPLE_PROPOSAL_VIEW, proposal: { ...SAMPLE_PROPOSAL_VIEW.proposal, status: 'undone' } }],
    ]);
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      const path = url.replace('http://daemon.test', '');
      calls.push({ url: path, method, body: typeof init?.body === 'string' ? init.body : null });
      const answer = routes.get(`${method} ${path}`);
      if (answer === undefined) return Promise.resolve(new Response(JSON.stringify({ detail: `unexpected ${method} ${path}` }), { status: 404 }));
      return Promise.resolve(new Response(JSON.stringify(answer), { status: 200 }));
    }));

    const client = createPluginHostApiClient('http://daemon.test/');
    const listed = await client.listRunBatches('prompt-lab', { project_id: 'prj_1', group: 'exp_1', open_only: true });
    expect(listed.batches).toHaveLength(1);
    expect(listed.batches[0]?.preflight.preflight_hash).toBe('hash_v1');
    expect((await client.listAllRunBatches({ project_id: 'prj_1', open_only: true })).batches).toHaveLength(1);
    expect((await client.getRunBatch('prompt-lab', 'prb_1', 'prj_1')).batch_id).toBe('prb_1');
    expect((await client.confirmRunBatch('prompt-lab', 'prb_1', { project_id: 'prj_1', confirmed_preflight_hash: 'hash_v1' })).state).toBe('running');
    expect((await client.declineRunBatch('prompt-lab', 'prb_1', { project_id: 'prj_1' })).state).toBe('declined');
    const stopped = await client.cancelRunBatch('prompt-lab', 'prb_1', { project_id: 'prj_1' });
    expect(stopped.state === 'stopped' && stopped.reason.kind === 'user_stopped').toBe(true);
    const out = await client.getRunOutput('prompt-lab', 'prb_1', 'prj_1', 'c1/a');
    expect(out).toEqual({ batch_id: 'prb_1', key: 'c1/a', run_id: 'run_1', text: 'Hello', truncated: true });

    const proposals = await client.listProposals('prompt-lab', { project_id: 'prj_1', group: 'exp_1', status: 'pending' });
    expect(proposals.proposals[0]?.proposal.app_wide).toBe(true);
    expect(proposals.proposals[0]?.impact?.min_runs_threshold).toBe(5);
    expect((await client.listAllProposals({ project_id: 'prj_1' })).proposals).toHaveLength(1);
    const accepted = await client.acceptProposal('prompt-lab', 'ppr_1', { project_id: 'prj_1', edited_value: 'Edited.' });
    expect(accepted.proposal.status).toBe('accepted_after_edit');
    expect((await client.refuseProposal('prompt-lab', 'ppr_1', { project_id: 'prj_1' })).proposal.status).toBe('refused');
    expect((await client.undoProposal('prompt-lab', 'ppr_1', { project_id: 'prj_1' })).proposal.status).toBe('undone');
    expect(calls).toHaveLength(12);
  });

  it('parses typed host refusals from ApiErrorEnvelope (preflight_changed, target_changed, secret_found)', async () => {
    const envelopes = [
      { status: 409, body: { detail: 'stale', plugin_refusal: { code: 'host', refusal: { code: 'preflight_changed', preflight_hash: 'hash_v2' } } } },
      { status: 409, body: { detail: 'changed', plugin_refusal: { code: 'host', refusal: { code: 'target_changed' } } } },
      { status: 422, body: { detail: 'secret', plugin_refusal: { code: 'host', refusal: { code: 'secret_found', field: 'edited_value', pattern_id: 'openai_key' } } } },
    ];
    let idx = 0;
    vi.stubGlobal('fetch', vi.fn(() => {
      const next = envelopes[idx++] ?? envelopes[0];
      return Promise.resolve(new Response(JSON.stringify(next?.body), { status: next?.status ?? 500 }));
    }));

    const client = createPluginHostApiClient('http://daemon.test');
    await expect(client.confirmRunBatch('p', 'b', { project_id: 'prj_1', confirmed_preflight_hash: 'h1' })).rejects.toSatisfy(
      (err: unknown) => err instanceof PluginHostApiError && err.status === 409
        && err.hostRefusal?.code === 'preflight_changed' && err.hostRefusal.preflight_hash === 'hash_v2',
    );
    await expect(client.undoProposal('p', 'ppr_1', { project_id: 'prj_1' })).rejects.toSatisfy(
      (err: unknown) => err instanceof PluginHostApiError && err.hostRefusal?.code === 'target_changed',
    );
    await expect(client.acceptProposal('p', 'ppr_1', { project_id: 'prj_1', edited_value: 'sk-123' })).rejects.toSatisfy(
      (err: unknown) => err instanceof PluginHostApiError
        && err.hostRefusal?.code === 'secret_found' && err.hostRefusal.pattern_id === 'openai_key',
    );
    expect(parsePluginHostRefusal({ code: 'over_limits', limits: ['runs', 'cost'] })).toEqual({ code: 'over_limits', limits: ['runs', 'cost'] });
    expect(parsePluginHostRefusal({ code: 'unknown_future_code' })).toBeNull();
  });

  it('streams PluginRunBatchEvent frames over WebSocket and closes cleanly on unsubscribe', () => {
    const instances: FakeSocket[] = [];
    class FakeSocket extends EventTarget {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSED = 3;
      readyState = FakeSocket.OPEN;
      readonly url: string;
      readonly close = vi.fn(() => { this.readyState = FakeSocket.CLOSED; });
      constructor(url: string) {
        super();
        this.url = url;
        instances.push(this);
      }
    }
    vi.stubGlobal('WebSocket', FakeSocket);
    const client = createPluginHostApiClient('http://daemon.test');
    const seen: PluginRunBatchEvent[] = [];
    const stop = client.subscribeRunBatch('prompt-lab', 'prb_1', 'prj_1', (ev) => { seen.push(ev); });
    expect(instances[0]?.url).toBe('ws://daemon.test/api/plugins/prompt-lab/run-batches/prb_1/ws?project_id=prj_1');
    instances[0]?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ kind: 'changed', batch: { ...SAMPLE_BATCH, state: 'running' } }) }));
    instances[0]?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ kind: 'data_changed', plugin_id: 'prompt-lab' }) }));
    instances[0]?.dispatchEvent(new MessageEvent('message', { data: 'not-json' }));
    expect(seen).toHaveLength(2);
    expect(seen[0]?.kind).toBe('changed');
    expect(seen[1]).toEqual({ kind: 'data_changed', plugin_id: 'prompt-lab' });
    stop();
    expect(instances[0]?.close).toHaveBeenCalledTimes(1);
    // Frames after unsubscribe are ignored.
    instances[0]?.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ kind: 'data_changed', plugin_id: 'prompt-lab' }) }));
    expect(seen).toHaveLength(2);
  });
});
