import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  ApiErrorEnvelope,
  BrowseDirectoryResponse,
  Session,
  SessionCard,
} from '@prometheon/contracts';
import { createSpec002ApiClient } from './spec002ApiClient';
import { createSpec003ApiClient } from './spec003ApiClient';
import { Spec002ApiError } from './wireHelpers';
import {
  computeAttentionItems,
  computeContinueSessions,
  computeLast30DaysOverview,
  computePlanWaves,
  computeReplaySnapshot,
  computeSessionUsage,
  createStarterAgents,
  createStarterSessions,
  describeSessionStand,
  recomputeSessionStatus,
} from './sessionRules';
import { useSessionStore } from './sessionStore';

function makeCard(
  code: string,
  column: SessionCard['column'],
  overrides: Partial<SessionCard> = {},
): SessionCard {
  return {
    id: `crd_${code}`,
    session_id: 'ses_test',
    code,
    title: `Card ${code}`,
    brief: `Implement ${code}`,
    column,
    group_name: 'Core',
    tags: [],
    depends_on_codes: [],
    assigned_agent_name: 'Backend Dev',
    author_name: 'PM',
    round: 1,
    iteration: 1,
    max_iterations: 3,
    size: 'M',
    branch_name: null,
    commits_count: 1,
    passed_qa_first_try: true,
    sent_back_count: 0,
    total_tokens: 1000,
    updated_at_utc_ms: 1_700_000_000_000,
    ...overrides,
  };
}

describe('sessionRules pure analytics & turn helpers', () => {
  it('computes attention items across waiting gates, blocked/review cards, failed turns, unanswered questions, and quota warnings', () => {
    const now = 1_700_000_500_000;
    const starter = createStarterSessions(now);
    const calcSession = starter[0];
    expect(calcSession).toBeDefined();
    if (calcSession === undefined) {
      return;
    }

    const failedSession: Session = {
      ...calcSession,
      id: 'ses_failed',
      title: 'failed build session',
      cards: [
        makeCard('C-99', 'Blocked', {
          session_id: 'ses_failed',
          updated_at_utc_ms: now - 1000,
        }),
      ],
      turns: [
        {
          ...calcSession.turns[0]!,
          id: 'trn_fail',
          session_id: 'ses_failed',
          title: 'Build Check',
          status: 'Failed',
          ended_at_utc_ms: now - 500,
          conversation: [
            {
              id: 'q1',
              speaker: 'Backend Dev',
              role: 'Dev',
              text: 'Should I fall back to SQLite?',
              timestamp_utc_ms: now - 400,
            },
          ],
        },
        {
          ...calcSession.turns[0]!,
          id: 'trn_answered',
          session_id: 'ses_failed',
          title: 'Answered Check',
          status: 'Running',
          conversation: [
            {
              id: 'q2',
              speaker: 'Frontend Dev',
              role: 'Dev',
              text: 'Already resolved?',
              timestamp_utc_ms: now - 300,
            },
            {
              id: 'a2',
              speaker: 'You',
              role: 'Operator',
              text: 'Yes.',
              timestamp_utc_ms: now - 200,
            },
          ],
        },
      ],
    };

    const agents = createStarterAgents(now);
    const hotAgent: AgentProfile = {
      ...agents[0]!,
      id: 'agt_hot',
      name: 'Hot Agent',
      ui_meta: {
        ...agents[0]!.ui_meta!,
        quota_windows: [
          {
            label: '5h rolling',
            used_percent: 96,
            reset_note: 'Resets in 20m',
          },
        ],
      },
      updated_at_utc_ms: now,
    };

    const items = computeAttentionItems(
      [calcSession, failedSession],
      [...agents, hotAgent],
    );

    const kinds = new Set(items.map((item) => item.kind));
    expect(kinds.has('HumanReviewGate')).toBe(true);
    expect(kinds.has('BlockedCard')).toBe(true);
    expect(kinds.has('FailedTurn')).toBe(true);
    expect(kinds.has('AgentQuestion')).toBe(true);
    expect(kinds.has('QuotaWarning')).toBe(true);

    // q2 was answered by You, so only QA's question in calcSession + q1 in failedSession appear
    const questions = items.filter((item) => item.kind === 'AgentQuestion');
    expect(questions.some((q) => q.sentence.includes('SQLite'))).toBe(true);
    expect(questions.some((q) => q.sentence.includes('Already resolved'))).toBe(
      false,
    );
  });

  it('computes topological plan waves, longest chain, linked groups, and handles cycles safely', () => {
    const cards: SessionCard[] = [
      makeCard('C-1', 'Done', { group_name: 'Foundation' }),
      makeCard('C-2', 'InProgress', {
        group_name: 'Engine',
        depends_on_codes: ['C-1'],
      }),
      makeCard('C-3', 'Backlog', {
        group_name: 'Engine',
        depends_on_codes: ['C-2'],
      }),
      makeCard('C-4', 'Backlog', {
        group_name: 'UI',
        depends_on_codes: ['C-3'],
      }),
      makeCard('C-5', 'ToTest', {
        group_name: 'UI',
        depends_on_codes: [],
      }),
    ];

    const summary = computePlanWaves(cards);
    expect(summary.hasCycle).toBe(false);
    expect(summary.doneCards.map((c) => c.code)).toEqual(['C-1']);
    expect(summary.longestChainWaves).toBe(3);
    expect(summary.waves.map((w) => w.label)).toEqual([
      'Wave 1',
      'Wave 2',
      'Wave 3',
    ]);
    expect(summary.waves[0]?.cards.map((c) => c.code)).toEqual(['C-2', 'C-5']);
    expect(summary.waves[1]?.cards.map((c) => c.code)).toEqual(['C-3']);
    expect(summary.waves[2]?.cards.map((c) => c.code)).toEqual(['C-4']);
    expect(summary.linkedGroups).toEqual([
      { name: 'Foundation', cardCount: 1, doneCount: 1 },
      { name: 'Engine', cardCount: 2, doneCount: 0 },
      { name: 'UI', cardCount: 2, doneCount: 0 },
    ]);

    // Cycle resilience: C-A <-> C-B must terminate and mark hasCycle = true
    const cyclic = computePlanWaves([
      makeCard('C-A', 'Backlog', { depends_on_codes: ['C-B'] }),
      makeCard('C-B', 'Backlog', { depends_on_codes: ['C-A'] }),
    ]);
    expect(cyclic.hasCycle).toBe(true);
    expect(cyclic.waves).toHaveLength(1);
    expect(cyclic.waves[0]?.cards.map((c) => c.code)).toEqual(['C-A', 'C-B']);
  });

  it('computes last 30 days overview, session usage, stand description, and replay snapshot', () => {
    const now = Date.UTC(2026, 11, 13, 12, 0, 0);
    const sessions = createStarterSessions(now);
    const calc = sessions[0]!;
    const personalized = sessions[1]!;

    expect(describeSessionStand(calc)).toContain('Round 3');
    expect(describeSessionStand(calc)).toContain('C-20');
    expect(describeSessionStand(calc)).toContain('20 of 21 cards done');

    const continueList = computeContinueSessions(sessions);
    expect(continueList.map((s) => s.id)).toEqual([calc.id, personalized.id]);

    const overview = computeLast30DaysOverview(sessions, now);
    expect(overview.totalSessions).toBe(2);
    expect(overview.activeSessions).toBe(2);
    expect(overview.needsYouCount).toBe(1);
    expect(overview.cardsDone).toBe(20);
    expect(overview.cardsTotal).toBe(21);
    expect(overview.billedUsd).toBe(0);
    expect(overview.apiEquivalentUsd).toBeGreaterThan(0);
    expect(overview.dailyBuckets).toHaveLength(30);
    expect(overview.dailyBuckets[29]?.dayIso).toBe('2026-12-13');
    expect(overview.recentActivity.length).toBeGreaterThan(0);
    expect(overview.recentActivity[0]!.timestampUtcMs).toBeGreaterThanOrEqual(
      overview.recentActivity[overview.recentActivity.length - 1]!
        .timestampUtcMs,
    );

    const usage = computeSessionUsage(calc);
    expect(usage.cardsDone).toBe(20);
    expect(usage.cardsTotal).toBe(21);
    expect(usage.passedQaAtOnce).toBe(18);
    expect(usage.passedOnRetry).toBe(2);
    expect(usage.notPassed).toBe(1);
    expect(usage.cardsSentBack).toBe(3);
    expect(usage.billedUsd).toBe(0);
    expect(usage.apiEquivalentUsd).toBeGreaterThan(0);
    expect(usage.incompleteAgentNames).toEqual(['QA']);
    expect(usage.agents.length).toBeGreaterThanOrEqual(5);

    const startSnap = computeReplaySnapshot(calc, -0.5);
    expect(startSnap.clampedProgress).toBe(0);
    expect(startSnap.cardsDoneCount).toBe(0);

    const midSnap = computeReplaySnapshot(calc, 0.5);
    expect(midSnap.clampedProgress).toBe(0.5);
    expect(midSnap.activeSpans.length + midSnap.completedSpans.length).toBeGreaterThan(0);
    expect(midSnap.cardsDoneCount).toBeGreaterThan(0);
    expect(midSnap.cardsDoneCount).toBeLessThan(20);

    const endSnap = computeReplaySnapshot(calc, 2);
    expect(endSnap.clampedProgress).toBe(1);
    expect(endSnap.cardsDoneCount).toBe(20);
    expect(endSnap.completedSpans.length).toBe(calc.timeline.length);

    expect(recomputeSessionStatus(calc.turns, calc.cards)).toBe('NeedsYou');
  });
});

describe('useSessionStore personalized turns, cards, and attention resolution', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
  });

  it('hydrates starter sessions offline and handles None / Optional / Required personalized turns', async () => {
    const loaded = await useSessionStore.getState().loadSessions();
    expect(loaded).toHaveLength(2);
    expect(useSessionStore.getState().seededFallbackLoaded).toBe(true);

    const custom = await useSessionStore.getState().createSession({
      project_id: null,
      project_name: 'Demo',
      title: 'Personalized pipeline',
      brief: 'Test custom output modes',
      yolo_enabled: false,
      turns: [
        {
          title: 'Scan Repo',
          round: 1,
          requires: 'Workspace',
          output_spec: {
            requirement: 'None',
            expected_kind: null,
            description: 'No output',
          },
          human_gate: false,
          loop_label: null,
          agent_names: ['Architect'],
        },
        {
          title: 'Optional Mockup',
          round: 1,
          requires: 'Scan Repo',
          output_spec: {
            requirement: 'Optional',
            expected_kind: 'Asset',
            description: 'Optional mockup',
          },
          human_gate: false,
          loop_label: null,
          agent_names: ['Concept Artist'],
        },
        {
          title: 'Optional With Output',
          round: 1,
          requires: 'Optional Mockup',
          output_spec: {
            requirement: 'Optional',
            expected_kind: 'Text',
            description: 'Optional notes',
          },
          human_gate: false,
          loop_label: null,
          agent_names: ['Architect'],
        },
        {
          title: 'Required Verdict',
          round: 1,
          requires: 'Optional With Output',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Verdict',
            description: 'Must produce verdict',
          },
          human_gate: false,
          loop_label: null,
          agent_names: ['QA'],
        },
      ],
    });

    const tNone = custom.turns[0]!;
    const tOptEmpty = custom.turns[1]!;
    const tOptWith = custom.turns[2]!;
    const tReq = custom.turns[3]!;

    const afterNone = await useSessionStore
      .getState()
      .executeOrAdvanceTurn(custom.id, tNone.id);
    expect(afterNone?.turns[0]?.status).toBe('Done');
    expect(afterNone?.turns[0]?.outputs).toHaveLength(0);

    const afterOptEmpty = await useSessionStore
      .getState()
      .executeOrAdvanceTurn(custom.id, tOptEmpty.id);
    expect(afterOptEmpty?.turns[1]?.status).toBe('Done');
    expect(afterOptEmpty?.turns[1]?.outputs).toHaveLength(0);

    const afterOptWith = await useSessionStore.getState().executeOrAdvanceTurn(
      custom.id,
      tOptWith.id,
      {
        id: 'out_opt_1',
        label: 'Notes',
        kind: 'Text',
        summary: 'Captured optional notes',
        card_code: null,
        branch_or_path: null,
        status_badge: 'Optional',
        asset_hash: null,
        created_at_utc_ms: Date.now(),
      },
    );
    expect(afterOptWith?.turns[2]?.status).toBe('Done');
    expect(afterOptWith?.turns[2]?.outputs).toHaveLength(1);

    const afterReq = await useSessionStore
      .getState()
      .executeOrAdvanceTurn(custom.id, tReq.id);
    expect(afterReq?.turns[3]?.status).toBe('Done');
    expect(afterReq?.turns[3]?.outputs).toHaveLength(1);
    expect(afterReq?.turns[3]?.outputs[0]?.kind).toBe('Verdict');
    expect(afterReq?.status).toBe('Completed');
  });

  it('resolves attention items for human review card and waiting gate turn', async () => {
    await useSessionStore.getState().loadSessions();
    const calc = useSessionStore.getState().sessions[0]!;
    const initialAttention = computeAttentionItems([calc]);
    const cardReviewItem = initialAttention.find(
      (item) => item.card_code === 'C-20',
    );
    expect(cardReviewItem).toBeDefined();

    if (cardReviewItem !== undefined) {
      await useSessionStore
        .getState()
        .resolveAttentionItem(cardReviewItem.id, 'approve');
    }

    const updatedCalc = useSessionStore
      .getState()
      .sessions.find((s) => s.id === calc.id);
    expect(
      updatedCalc?.cards.find((c) => c.code === 'C-20')?.column,
    ).toBe('Done');
    expect(
      updatedCalc?.turns.find((t) => t.id === 'trn_calc_4')?.status,
    ).toBe('Done');
    expect(updatedCalc?.status).toBe('Running');
  });
});

describe('Spec003ApiClient & Spec002ApiClient ui_meta wire parsing', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('parses directory browsing, sessions, turns, cards, attention, and error envelopes cleanly', async () => {
    const session = createStarterSessions(1_700_000_000_000)[0]!;
    const browseResp: BrowseDirectoryResponse = {
      current_path: '/Users/dev/calculadora',
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: 'main',
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [
        {
          name: 'src',
          path: '/Users/dev/calculadora/src',
          is_writable_on_disk: true,
          git_branch: 'main',
          is_hidden: false,
        },
      ],
    };
    const attention = computeAttentionItems([session]);
    const envelope: ApiErrorEnvelope = {
      status: 422,
      detail: 'Path is not writable',
      fields: [
        {
          field: 'parent_path',
          code: 'not_writable',
          message: 'Cannot create directory here',
        },
      ],
    };

    const jsonOk = (body: unknown): Promise<Response> =>
      Promise.resolve(
        new Response(JSON.stringify(body), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';

        if (
          url.includes('/api/fs/browse?path=%2FUsers%2Fdev&include_hidden=true') &&
          method === 'GET'
        ) {
          return jsonOk(browseResp);
        }
        if (url.endsWith('/api/fs/mkdir') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(envelope), {
              status: 422,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith('/api/sessions') && method === 'GET') {
          return jsonOk([session]);
        }
        if (url.endsWith('/api/sessions') && method === 'POST') {
          return jsonOk(session);
        }
        if (url.endsWith(`/api/sessions/${session.id}`) && method === 'GET') {
          return jsonOk(session);
        }
        if (
          url.endsWith(`/api/sessions/${session.id}`) &&
          method === 'PATCH'
        ) {
          return jsonOk(session);
        }
        if (
          url.endsWith(`/api/sessions/${session.id}`) &&
          method === 'DELETE'
        ) {
          return Promise.resolve(new Response(null, { status: 204 }));
        }
        if (
          url.endsWith(`/api/sessions/${session.id}/turns`) &&
          method === 'POST'
        ) {
          return jsonOk(session);
        }
        if (
          url.endsWith(`/api/sessions/${session.id}/turns/trn_calc_1`) &&
          (method === 'PATCH' || method === 'DELETE')
        ) {
          return jsonOk(session);
        }
        if (
          url.endsWith(`/api/sessions/${session.id}/cards`) &&
          method === 'POST'
        ) {
          return jsonOk(session);
        }
        if (
          url.endsWith(`/api/sessions/${session.id}/cards/crd_calc_1`) &&
          (method === 'PATCH' || method === 'DELETE')
        ) {
          return jsonOk(session);
        }
        if (url.endsWith('/api/attention') && method === 'GET') {
          return jsonOk(attention);
        }
        return Promise.resolve(new Response('not found', { status: 404 }));
      },
    );

    const client = createSpec003ApiClient('http://127.0.0.1:4321/');
    expect(
      (await client.browseDirectory('/Users/dev', true)).current_path,
    ).toBe('/Users/dev/calculadora');

    let caught: unknown = null;
    try {
      await client.createDirectory({ parent_path: '/readonly', name: 'x' });
    } catch (err: unknown) {
      caught = err;
    }
    expect(caught).toBeInstanceOf(Spec002ApiError);

    expect(await client.listSessions()).toHaveLength(1);
    expect(
      (
        await client.createSession({
          project_id: null,
          project_name: 'calculadora',
          title: session.title,
          brief: session.brief,
          yolo_enabled: false,
          turns: [],
        })
      ).id,
    ).toBe(session.id);
    expect((await client.getSession(session.id)).id).toBe(session.id);
    expect(
      (await client.updateSession(session.id, { yolo_enabled: true })).id,
    ).toBe(session.id);
    expect(
      (
        await client.addSessionTurn(session.id, {
          title: 'Extra',
          round: 3,
          requires: '4 Review',
          output_spec: {
            requirement: 'None',
            expected_kind: null,
            description: 'None',
          },
          human_gate: false,
          loop_label: null,
          agent_names: [],
        })
      ).id,
    ).toBe(session.id);
    expect(
      (
        await client.updateSessionTurn(session.id, 'trn_calc_1', {
          status: 'Done',
        })
      ).id,
    ).toBe(session.id);
    expect((await client.deleteSessionTurn(session.id, 'trn_calc_1')).id).toBe(
      session.id,
    );
    expect(
      (
        await client.createSessionCard(session.id, {
          title: 'New card',
          brief: 'Brief',
          column: 'Backlog',
          tags: [],
          depends_on_codes: [],
        })
      ).id,
    ).toBe(session.id);
    expect(
      (
        await client.updateSessionCard(session.id, 'crd_calc_1', {
          column: 'Done',
        })
      ).id,
    ).toBe(session.id);
    expect((await client.deleteSessionCard(session.id, 'crd_calc_1')).id).toBe(
      session.id,
    );
    expect(await client.listAttention()).toHaveLength(attention.length);
    await client.deleteSession(session.id);
  });

  it('parses and preserves ui_meta on AgentProfile in Spec002ApiClient', async () => {
    const starterAgent = createStarterAgents(1_700_000_000_000)[0]!;
    vi.stubGlobal(
      'fetch',
      (): Promise<Response> =>
        Promise.resolve(
          new Response(JSON.stringify(starterAgent), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          }),
        ),
    );

    const client = createSpec002ApiClient('http://127.0.0.1:4321');
    const fetched = await client.getAgent(starterAgent.id);
    expect(fetched.ui_meta).toEqual(starterAgent.ui_meta);
  });
});
