import { afterEach, describe, expect, it, vi } from 'vitest';
import { parseFlowValue } from './apiClient';
import { createEstimateApiClient } from './estimateApiClient';
import { computeContinueSessions } from './sessionRules';
import { createSpec002ApiClient } from './spec002ApiClient';
import {
  createSpec003ApiClient,
  parseInvocationDetailResponse,
  parseReviewComment,
  parseSession,
  parseSessionPreflightResponse,
  parseSessionSummaryResponse,
} from './spec003ApiClient';
import { CHILD_SESSION_EVENT_TYPES } from './sessionStore';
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

  it('keeps when a session was archived or deleted, which Show archived and the session menu read', () => {
    const parsed = parseSession({ ...makeSession({ id: 'ses_arch' }), archived_at_utc_ms: 7, deleted_at_utc_ms: null });
    expect(parsed.archived_at_utc_ms).toBe(7);
    expect(parsed.deleted_at_utc_ms).toBeNull();
    expect('archived_at_utc_ms' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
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

describe('prompt part origins in the invocation reader', () => {
  it('reads the art direction part of the prompt and of the kept parts', () => {
    const base = { id: 'inv_1', run_id: 'run_1', node_id: 'n1', agent_id: 'a1', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 1, duration_ms: 2, input_tokens: 0, output_tokens: 0, incomplete_metrics: false };
    const part = { origin: 'ArtDirection', source: null, content: 'Flat shading.' };
    const read = parseInvocationDetailResponse({ ...base, prompt: { system_parts: [], main_parts: [part] }, prompt_parts: [{ section: 'main', ...part }] });
    expect([read.prompt?.main_parts[0]?.origin, read.prompt_parts?.[0]?.origin]).toEqual(['ArtDirection', 'ArtDirection']);
  });
});

describe('spec003ApiClient running invocations', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('reads the kind of each running invocation and leaves it out when absent or unknown', async () => {
    const entry = (id: string, kind?: unknown): unknown => ({ invocation_id: id, node_id: 'n1', agent_id: 'agt_1', turn_id: 'trn_1', card_id: null, started_at_utc_ms: 1, ...(kind === undefined ? {} : { kind }) });
    const answer = [entry('inv_w', 'work'), entry('inv_c', 'consult'), entry('inv_old'), entry('inv_x', 'other')];
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(answer)))));
    const read = await createSpec003ApiClient('http://127.0.0.1:4321').listRunningInvocations?.('ses_run');
    expect(read?.map((r) => [r.invocation_id, r.kind])).toEqual([['inv_w', 'work'], ['inv_c', 'consult'], ['inv_old', undefined], ['inv_x', undefined]]);
  });
});

describe('spec003ApiClient delivery status', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('keeps where the last delivery went, the commit each card landed in, and leaves them out before the first', async () => {
    const base = { folder_id: 'fld_1', delivered: ['crd_1'], undelivered: [], unverified_by_integration: false };
    const last = { target_branch: 'main', delivered_head: '8c228198089651d8f401fbdce66164981a231a07', delivered_at_utc_ms: 9 };
    const heads = [{ card_id: 'crd_1', delivered_head: last.delivered_head }];
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify([{ ...base, last_delivery: last, card_heads: heads }, { ...base, folder_id: 'fld_2' }])))));
    const read = await createSpec003ApiClient('http://127.0.0.1:4321').getDeliveryStatus?.('ses_1');
    expect(read?.[0]?.last_delivery).toEqual(last);
    expect(read?.[0]?.card_heads).toEqual(heads);
    expect(read !== undefined && 'last_delivery' in (read[1] ?? {})).toBe(false);
  });
});

describe('spec003ApiClient session socket', () => {
  afterEach(() => { vi.useRealTimers(); });

  it('keeps trying at its longest delay once its attempts are spent, and takes events again when the socket opens', () => {
    vi.useFakeTimers();
    type Listener = (event: unknown) => void;
    const sockets: { readyState: number; listeners: Map<string, Listener[]>; emit: (type: string, event?: unknown) => void }[] = [];
    const client = createSpec003ApiClient('http://127.0.0.1:4321', {
      webSocketFactory: () => {
        const listeners = new Map<string, Listener[]>();
        const socket = {
          readyState: 0, listeners,
          close: (): void => {},
          addEventListener: (type: string, listener: Listener): void => { listeners.set(type, [...(listeners.get(type) ?? []), listener]); },
          emit: (type: string, event?: unknown): void => { for (const l of listeners.get(type) ?? []) l(event); },
        };
        sockets.push(socket);
        return socket;
      },
    });
    const events: number[] = [], states: string[] = [];
    client.connectSessionEvents?.('ses_away', { onEvent: (frame) => { events.push(frame.seq); }, onStateChange: (state) => { states.push(state); } });
    // The daemon is gone for well past the old limit of 8 attempts (23 s): it still tries every 5 s.
    for (let attempt = 0; attempt < 12; attempt += 1) {
      sockets.at(-1)?.emit('close');
      vi.advanceTimersByTime(5_000);
    }
    expect(sockets).toHaveLength(13);
    expect(states).toContain('error');
    sockets.at(-1)?.emit('open');
    sockets.at(-1)?.emit('message', { data: JSON.stringify({ seq: 4, ts_utc_ms: 1, payload: { stream: 'session', event: { type: 'session_resumed' } } }) });
    expect([events, states.at(-1)]).toEqual([[4], 'connected']);
  });
});

describe('spec003ApiClient repeating rounds', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('keeps repeat on a start request and a launch snapshot, and repeat_state and stop on a session', () => {
    const repeat = { mode: { kind: 'rounds', count: 3 }, delay_secs: 60, rules: [{ when: 'round >= 2', ends: 'session', reason: 'Enough.' }] };
    const endpoint = (node_id: string) => ({ node_id, label: node_id, position: { x: 0, y: 0 } });
    const flow = {
      schema_version: 1, flow_id: 'flw_rep', name: 'Rep', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
      start_node: endpoint('node-start'), end_node: endpoint('node-end'), turns: [], inputs: [], agents: [], loops: [], connections: [], repeat,
    };
    const stop = { cause: { cause: 'limit', kind: 'rounds' }, round: 3, reason: 'Limit of 3 rounds reached.', at_utc_ms: 9 };
    const launch_snapshot = { flow, skipped_step_ids: [], repeat: { mode: { kind: 'once' } }, launched_at_utc_ms: 1 };
    const state = { next_round_at_utc_ms: 5, stop_after_round: 2 };
    const parsed = parseSession({ ...makeSession({ id: 'ses_rep' }), repeat_state: state, stop, launch_snapshot });
    expect([parsed.repeat_state, parsed.stop]).toEqual([state, stop]);
    expect([parsed.launch_snapshot?.repeat, parsed.launch_snapshot?.flow.repeat]).toEqual([{ mode: { kind: 'once' } }, repeat]);
    const plain = parseSession(makeSession({ id: 'ses_plain' }));
    expect(['repeat_state' in plain, 'stop' in plain]).toEqual([false, false]);
    const unknownLimit = { ...stop, cause: { cause: 'limit', kind: 'money' } };
    expect(() => parseSession({ ...makeSession({ id: 'ses_bad' }), stop: unknownLimit })).toThrow(/LimitKind/);

    const defaults = { title: 'T', brief: '', yolo_enabled: false, turns: [], repeat };
    const report = { can_launch: true, skipped_step_ids: [], checks: [] };
    expect(parseSessionPreflightResponse({ report, defaults, inputs: [] }).defaults.repeat).toEqual(repeat);
  });

  it('reads a session between rounds from the wire and lists it with the running ones', async () => {
    const between = parseSession(makeSession({ id: 'ses_wait', status: 'BetweenRounds', updated_at_utc_ms: 1 }));
    expect(between.status).toBe('BetweenRounds');
    const sessions = [makeSession({ id: 'ses_paused', status: 'Paused', updated_at_utc_ms: 9 }), between, makeSession({ id: 'ses_run', status: 'Running', updated_at_utc_ms: 2 })];
    expect(computeContinueSessions(sessions).map((s) => s.id)).toEqual(['ses_run', 'ses_wait', 'ses_paused']);
    const counts = { backlog: 0, in_progress: 0, to_test: 0, human_review: 0, done: 0, blocked: 0 };
    const linked = { session_id: 'ses_wait', title: 'T', status: 'BetweenRounds', card_counts: counts, total_cards: 0, done_cards: 0, non_done_cards: 0, updated_at_utc_ms: 1 };
    const report = { spec_id: 'spc_1', current_version: 1, card_counts: counts, total_cards: 0, done_cards: 0, non_done_cards: 0, all_sessions_completed: false, suggest_done: false, linked_sessions: [linked] };
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(report), { status: 200 })));
    const progress = await createSpec002ApiClient('http://127.0.0.1:1').getSpecProgress?.('spc_1');
    expect(progress?.linked_sessions[0]?.status).toBe('BetweenRounds');
  });
});

describe('spec003ApiClient child sessions', () => {
  it('keeps the parent link and the frozen flows of a tree, and leaves them out on an old session', () => {
    const endpoint = (node_id: string) => ({ node_id, label: node_id, position: { x: 0, y: 0 } });
    const flow = {
      schema_version: 1, flow_id: 'flw_art', name: 'Art', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
      start_node: endpoint('node-start'), end_node: endpoint('node-end'), turns: [], inputs: [], agents: [], loops: [], connections: [],
    };
    const link = {
      parent_session_id: 'ses_p', top_session_id: 'ses_top', parent_node_id: 'art', parent_run_key: 's=ses_p/r=1/t=trn_1/v=1/n=art/i=0',
      attempt: 2, depth: 2, session_path: ['ses_top', 'ses_p'], start_commits: { fld_1: 'a'.repeat(40) }, paused_with_parent: true,
    };
    const launch_snapshot = { flow, skipped_step_ids: [], tree_flows: [{ flow_id: 'flw_art', pinned_version: 3, flow }, { flow_id: 'flw_art', flow }], launched_at_utc_ms: 1 };
    const parsed = parseSession({ ...makeSession({ id: 'ses_kid' }), child_of: link, launch_snapshot });
    expect(parsed.child_of).toEqual(link);
    expect(parsed.launch_snapshot?.tree_flows?.map((f) => [f.flow_id, f.pinned_version, f.flow.name])).toEqual([['flw_art', 3, 'Art'], ['flw_art', undefined, 'Art']]);
    const old = parseSession({ ...makeSession({ id: 'ses_old' }), launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: 1 } });
    expect(['child_of' in old, 'tree_flows' in (old.launch_snapshot ?? {})]).toEqual([false, false]);
    expect(() => parseSession({ ...makeSession({ id: 'ses_bad' }), child_of: { ...link, session_path: 'ses_top' } })).toThrow(/child_of\.session_path/);
    expect([...CHILD_SESSION_EVENT_TYPES]).toEqual(['child_session_started', 'child_session_ended']);
  });
});

describe('spec003ApiClient review comments', () => {
  it('reads a comment on a card or on a step in a round, and refuses one with neither', () => {
    const base = { id: 'cmt_1', session_id: 'ses_1', folder_id: 'fld_1', commit_sha: 'abc', path: 'src/a.rs', side: 'New', start_line: 1, end_line: 1, line_text: 'x', body: 'Fix', state: 'Draft', anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1 };
    const onCard = parseReviewComment({ ...base, card_id: 'crd_1' }, 'ReviewComment');
    expect([onCard.card_id, 'turn_id' in onCard, 'round' in onCard]).toEqual(['crd_1', false, false]);
    const onStep = parseReviewComment({ ...base, turn_id: 'trn_1', round: 2 }, 'ReviewComment');
    expect([onStep.turn_id, onStep.round, 'card_id' in onStep]).toEqual(['trn_1', 2, false]);
    for (const bad of [base, { ...base, card_id: null }, { ...base, turn_id: 'trn_1' }, { ...base, card_id: 'crd_1', turn_id: 'trn_1', round: 2 }]) {
      expect(() => parseReviewComment(bad, 'ReviewComment')).toThrow('ReviewComment must name a card, or a turn and a round');
    }
  });
});

describe('spec003ApiClient card diffs', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('reads a stored diff by GET, makes one not kept yet by POST once, and reads lines and one file by POST', async () => {
    const diff = { base_sha: 'b', head_sha: 'h', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 0, deletions: 0 }, files: [] };
    const notKept = { status: 409, title: 'Conflict', detail: "This card's diff is not kept yet: it is made with the card's next change.", fields: [{ field: 'diff', code: 'diff_not_kept', message: 'x' }] };
    const asked: string[] = [];
    const answers = [new Response(JSON.stringify(notKept), { status: 409 }), new Response(JSON.stringify(diff)), new Response(JSON.stringify(diff)), new Response(JSON.stringify({ path: 'a.txt', start_line: 1, lines: [] }))];
    vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => {
      asked.push(`${init.method ?? ''} ${url.replace('http://127.0.0.1:1/api/sessions/ses_1/cards/crd_1', '')}`);
      return Promise.resolve(answers.shift());
    }));
    const client = createSpec003ApiClient('http://127.0.0.1:1');
    expect((await client.getCardDiff?.('ses_1', 'crd_1', { folder: null, sinceLastReview: false }))?.head_sha).toBe('h');
    expect((await client.getCardDiff?.('ses_1', 'crd_1', { folder: null, sinceLastReview: true }))?.head_sha).toBe('h');
    await client.getCardDiffLines?.('ses_1', 'crd_1', { folder: null, path: 'a.txt', commit: 'h' }, 1, 2);
    expect(asked).toEqual(['GET /diff', 'POST /diff', 'GET /diff?since=last_review', 'POST /diff/lines?path=a.txt&commit=h&start=1&count=2']);
  });
});

describe('the summary keeps which delivery reached a branch', () => {
  it('reads delivery_id, and a summary from before it still reads', () => {
    const delivery = { target_branch: 'main', delivered_head: 'abc', delivered_at_utc_ms: 1, taken_back: false };
    const summary = (d: object): unknown => ({
      markdown: '#', report: {
        session_id: 'ses_1', title: 't', brief: 'b', status: 'Completed', completed_cards: [], outputs: [], changes: { files: [], insertions: 0, deletions: 0 },
        disagreements: [], send_backs: [], fallbacks: [], agents: [], unfinished: [], deliveries: [d], images: [],
      },
    });
    expect(parseSessionSummaryResponse(summary({ ...delivery, delivery_id: 'dlv_1' })).report.deliveries[0]?.delivery_id).toBe('dlv_1');
    expect(parseSessionSummaryResponse(summary(delivery)).report.deliveries[0]).not.toHaveProperty('delivery_id');
  });
});
