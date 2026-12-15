import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  ApiErrorEnvelope,
  BrowseDirectoryResponse,
  Session,
  SessionCard,
  SessionTurn,
  TurnAgentExecution,
} from '@prometheon/contracts';
import {
  agentConfigFileToProfile,
  defaultDefinitionRegistry,
} from './definitionRegistry';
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

function makeExecFixture(
  agentName: string,
  overrides: Partial<TurnAgentExecution> = {},
): TurnAgentExecution {
  return {
    agent_id: null,
    agent_name: agentName,
    agent_role: 'Dev',
    model_label: 'test-model',
    status: 'Done',
    duration_ms: 60_000,
    tokens: { input_tokens: 1_000, output_tokens: 500 },
    cached_tokens: 200,
    note: null,
    consult_targets: [],
    incomplete_metrics: false,
    ...overrides,
  };
}

function makeTurnFixture(
  id: string,
  overrides: Partial<SessionTurn> = {},
): SessionTurn {
  return {
    id,
    session_id: 'ses_fixture_1',
    order_index: 0,
    round: 1,
    title: '1 Build',
    requires: 'Brief',
    output_spec: {
      requirement: 'Required',
      expected_kind: 'Code',
      description: 'Build deliverable',
    },
    human_gate: false,
    loop_label: null,
    status: 'Done',
    started_at_utc_ms: 1_700_000_000_000,
    ended_at_utc_ms: 1_700_000_060_000,
    duration_ms: 60_000,
    tokens: { input_tokens: 1_000, output_tokens: 500 },
    agents: [makeExecFixture('Backend Dev')],
    outputs: [],
    conversation: [],
    activity: [],
    ...overrides,
  };
}

function makeSampleSessionFixture(now: number): Session {
  const t0 = now - 30 * 60_000;
  const min = 60_000;
  return {
    id: 'ses_fixture_1',
    project_id: 'prj_fixture_1',
    flow_id: null,
    project_name: 'Fixture App',
    title: 'build sample feature',
    brief: 'Implement and review sample feature.',
    status: 'NeedsYou',
    yolo_enabled: false,
    delivered_round: 1,
    current_round: 2,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: 'trn_review',
    linked_run_id: null,
    turns: [
      makeTurnFixture('trn_build', {
        order_index: 0,
        round: 1,
        title: '1 Build',
        started_at_utc_ms: t0,
        ended_at_utc_ms: t0 + 10 * min,
        duration_ms: 10 * min,
        tokens: { input_tokens: 10_000, output_tokens: 3_000 },
        agents: [
          makeExecFixture('Backend Dev', {
            duration_ms: 10 * min,
            tokens: { input_tokens: 10_000, output_tokens: 3_000 },
          }),
        ],
        activity: [
          {
            id: 'act_1',
            text: 'Completed build step',
            timestamp_utc_ms: t0 + 10 * min,
          },
        ],
      }),
      makeTurnFixture('trn_review', {
        order_index: 1,
        round: 2,
        title: '2 Review',
        requires: '1 Build',
        output_spec: {
          requirement: 'Required',
          expected_kind: 'Verdict',
          description: 'Review verdict',
        },
        human_gate: true,
        status: 'WaitingForYou',
        started_at_utc_ms: t0 + 10 * min,
        ended_at_utc_ms: null,
        duration_ms: 5 * min,
        tokens: { input_tokens: 2_000, output_tokens: 500 },
        agents: [
          makeExecFixture('QA', {
            agent_role: 'Qa',
            status: 'WaitingForYou',
            duration_ms: 5 * min,
            tokens: { input_tokens: 2_000, output_tokens: 500 },
            incomplete_metrics: true,
          }),
        ],
        conversation: [
          {
            id: 'conv_q',
            speaker: 'QA',
            role: 'Qa',
            text: 'Should we keep strict validation?',
            timestamp_utc_ms: t0 + 12 * min,
          },
        ],
        activity: [
          {
            id: 'act_2',
            text: 'Paused at human gate for C-3',
            timestamp_utc_ms: t0 + 12 * min,
          },
        ],
      }),
    ],
    cards: [
      makeCard('C-1', 'Done', {
        session_id: 'ses_fixture_1',
        passed_qa_first_try: true,
        sent_back_count: 0,
        updated_at_utc_ms: t0 + 6 * min,
      }),
      makeCard('C-2', 'Done', {
        session_id: 'ses_fixture_1',
        passed_qa_first_try: false,
        sent_back_count: 1,
        updated_at_utc_ms: t0 + 20 * min,
      }),
      makeCard('C-3', 'HumanReview', {
        session_id: 'ses_fixture_1',
        passed_qa_first_try: false,
        sent_back_count: 1,
        updated_at_utc_ms: t0 + 25 * min,
      }),
    ],
    timeline: [
      {
        id: 'spn_1',
        agent_name: 'Backend Dev',
        turn_id: 'trn_build',
        card_code: 'C-1',
        kind: 'Work',
        label: 'Implement C-1',
        start_utc_ms: t0,
        end_utc_ms: t0 + 10 * min,
      },
      {
        id: 'spn_2',
        agent_name: 'QA',
        turn_id: 'trn_review',
        card_code: 'C-3',
        kind: 'GateWait',
        label: 'Waiting human review on C-3',
        start_utc_ms: t0 + 10 * min,
        end_utc_ms: t0 + 25 * min,
      },
    ],
    assets: [],
    created_at_utc_ms: t0,
    updated_at_utc_ms: now,
  };
}

describe('sessionRules pure analytics & turn helpers', () => {
  it('produces empty analytics and zero synthetic quota windows when no runtime data exists', () => {
    const now = Date.UTC(2026, 11, 13, 12, 0, 0);
    const builtInAgents = defaultDefinitionRegistry.listAgents(now);
    expect(builtInAgents.length).toBeGreaterThan(0);
    for (const agent of builtInAgents) {
      expect(agent.ui_meta?.quota_windows ?? []).toEqual([]);
    }

    const customNoColor = agentConfigFileToProfile(
      {
        schema_version: 1,
        agent_id: 'agt_no_color',
        name: 'Plain Agent',
        role: 'Helper',
        category: 'None',
        backing_kind: 'ConfigFile',
        harness_class: 'ClaudeCodeHarness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: null,
        system_prompt: '',
        main_prompt: '',
        output_contract: { kind: 'text', expected_files: [] },
        tools: {
          read: true,
          edit: false,
          shell: false,
          web: false,
          library_item_ids: [],
        },
        fallback_models: [],
        fallback_when_judging: false,
        capabilities: [],
        budgets: { timeout_secs: 120, max_turns: null, max_consults: null },
      },
      now,
    );
    expect(customNoColor.ui_meta?.quota_windows).toEqual([]);
    expect(customNoColor.ui_meta?.icon_color).toBeNull();

    expect(computeAttentionItems([], builtInAgents)).toEqual([]);
    expect(computeContinueSessions([])).toEqual([]);

    const emptyOverview = computeLast30DaysOverview([], now);
    expect(emptyOverview.totalSessions).toBe(0);
    expect(emptyOverview.completedSessions).toBe(0);
    expect(emptyOverview.activeSessions).toBe(0);
    expect(emptyOverview.turnsCompleted).toBe(0);
    expect(emptyOverview.cardsDone).toBe(0);
    expect(emptyOverview.cardsTotal).toBe(0);
    expect(emptyOverview.totalInputTokens).toBe(0);
    expect(emptyOverview.totalOutputTokens).toBe(0);
    expect(emptyOverview.billedUsd).toBe(0);
    expect(emptyOverview.apiEquivalentUsd).toBe(0);
    expect(emptyOverview.recentActivity).toEqual([]);

    const emptySession: Session = {
      id: 'ses_empty',
      project_id: null,
      flow_id: null,
      project_name: 'Empty',
      title: 'Empty session',
      brief: '',
      status: 'Paused',
      yolo_enabled: false,
      delivered_round: 0,
      current_round: 1,
      delivery_policy: 'Manual',
      commit_author_mode: 'UseGitConfig',
      active_turn_id: null,
      linked_run_id: null,
      turns: [],
      cards: [],
      timeline: [],
      assets: [],
      created_at_utc_ms: now,
      updated_at_utc_ms: now,
    };
    const emptyUsage = computeSessionUsage(emptySession);
    expect(emptyUsage.inputTokens).toBe(0);
    expect(emptyUsage.outputTokens).toBe(0);
    expect(emptyUsage.wallTimeMs).toBe(0);
    expect(emptyUsage.agents).toEqual([]);

    const timelineOnlyUsage = computeSessionUsage({
      ...emptySession,
      timeline: [
        {
          id: 'spn_only',
          agent_name: 'Observer',
          turn_id: null,
          card_code: null,
          kind: 'Work',
          label: 'Observed span',
          start_utc_ms: now - 1000,
          end_utc_ms: now,
        },
      ],
    });
    expect(timelineOnlyUsage.agents[0]?.validOutputPercent).toBe(0);
  });

  it('computes attention items across waiting gates, blocked/review cards, failed turns, unanswered questions, and quota warnings', () => {
    const now = 1_700_000_500_000;
    const sampleSession = makeSampleSessionFixture(now);

    const failedSession: Session = {
      ...sampleSession,
      id: 'ses_failed',
      title: 'failed build session',
      cards: [
        makeCard('C-99', 'Blocked', {
          session_id: 'ses_failed',
          updated_at_utc_ms: now - 1000,
        }),
      ],
      turns: [
        makeTurnFixture('trn_fail', {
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
        }),
        makeTurnFixture('trn_answered', {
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
        }),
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
      [sampleSession, failedSession],
      [...agents, hotAgent],
    );

    const kinds = new Set(items.map((item) => item.kind));
    expect(kinds.has('HumanReviewGate')).toBe(true);
    expect(kinds.has('BlockedCard')).toBe(true);
    expect(kinds.has('FailedTurn')).toBe(true);
    expect(kinds.has('AgentQuestion')).toBe(true);
    expect(kinds.has('QuotaWarning')).toBe(true);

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
    const active = makeSampleSessionFixture(now);
    const paused: Session = {
      ...makeSampleSessionFixture(now),
      id: 'ses_fixture_2',
      title: 'paused design session',
      status: 'Paused',
      turns: [],
      cards: [],
      timeline: [],
      updated_at_utc_ms: now - 10 * 60_000,
    };
    const sessions = [active, paused];

    expect(describeSessionStand(active)).toContain('Round 2');
    expect(describeSessionStand(active)).toContain('C-3');
    expect(describeSessionStand(active)).toContain('2 of 3 cards done');

    const continueList = computeContinueSessions(sessions);
    expect(continueList.map((s) => s.id)).toEqual([active.id, paused.id]);

    const overview = computeLast30DaysOverview(sessions, now);
    expect(overview.totalSessions).toBe(2);
    expect(overview.activeSessions).toBe(2);
    expect(overview.needsYouCount).toBe(1);
    expect(overview.cardsDone).toBe(2);
    expect(overview.cardsTotal).toBe(3);
    expect(overview.billedUsd).toBe(0);
    expect(overview.apiEquivalentUsd).toBeGreaterThan(0);
    expect(overview.dailyBuckets).toHaveLength(30);
    expect(overview.dailyBuckets[29]?.dayIso).toBe('2026-12-13');
    expect(overview.recentActivity.length).toBeGreaterThan(0);
    expect(overview.recentActivity[0]!.timestampUtcMs).toBeGreaterThanOrEqual(
      overview.recentActivity[overview.recentActivity.length - 1]!
        .timestampUtcMs,
    );

    const usage = computeSessionUsage(active);
    expect(usage.cardsDone).toBe(2);
    expect(usage.cardsTotal).toBe(3);
    expect(usage.passedQaAtOnce).toBe(1);
    expect(usage.passedOnRetry).toBe(1);
    expect(usage.notPassed).toBe(1);
    expect(usage.cardsSentBack).toBe(2);
    expect(usage.billedUsd).toBe(0);
    expect(usage.apiEquivalentUsd).toBeGreaterThan(0);
    expect(usage.incompleteAgentNames).toEqual(['QA']);
    expect(usage.agents).toHaveLength(2);

    const startSnap = computeReplaySnapshot(active, -0.5);
    expect(startSnap.clampedProgress).toBe(0);
    expect(startSnap.cardsDoneCount).toBe(0);

    const midSnap = computeReplaySnapshot(active, 0.5);
    expect(midSnap.clampedProgress).toBe(0.5);
    expect(midSnap.activeSpans.length + midSnap.completedSpans.length).toBeGreaterThan(0);
    expect(midSnap.cardsDoneCount).toBe(1);

    const endSnap = computeReplaySnapshot(active, 2);
    expect(endSnap.clampedProgress).toBe(1);
    expect(endSnap.cardsDoneCount).toBe(2);
    expect(endSnap.completedSpans.length).toBe(active.timeline.length);

    expect(recomputeSessionStatus(active.turns, active.cards)).toBe('NeedsYou');
  });
});

describe('useSessionStore personalized turns, cards, and attention resolution', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
  });

  it('stays empty with no fabricated starter sessions when offline, when backend returns empty, or when backend is unreachable', async () => {
    const offlineLoaded = await useSessionStore.getState().loadSessions();
    expect(offlineLoaded).toEqual([]);
    expect(useSessionStore.getState().sessions).toEqual([]);

    const emptyClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      listSessions: vi.fn<() => Promise<Session[]>>().mockResolvedValue([]),
    };
    const backendEmpty = await useSessionStore
      .getState()
      .loadSessions(emptyClient);
    expect(backendEmpty).toEqual([]);
    expect(useSessionStore.getState().sessions).toEqual([]);

    const failingClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      listSessions: vi
        .fn<() => Promise<Session[]>>()
        .mockRejectedValue(new TypeError('Failed to fetch')),
    };
    const backendFailed = await useSessionStore
      .getState()
      .loadSessions(failingClient);
    expect(backendFailed).toEqual([]);
    expect(useSessionStore.getState().sessions).toEqual([]);
  });

  it('handles None / Optional / Required personalized turns', async () => {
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
    const fixture = makeSampleSessionFixture(1_700_000_500_000);
    const fixtureWithPendingFollowup: Session = {
      ...fixture,
      turns: [
        ...fixture.turns,
        makeTurnFixture('trn_ship', {
          order_index: 2,
          round: 2,
          title: '3 Ship',
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
        }),
      ],
    };
    useSessionStore.getState().setSessions([fixtureWithPendingFollowup]);
    const initialAttention = computeAttentionItems([fixtureWithPendingFollowup]);
    const cardReviewItem = initialAttention.find(
      (item) => item.card_code === 'C-3',
    );
    expect(cardReviewItem).toBeDefined();

    if (cardReviewItem !== undefined) {
      await useSessionStore
        .getState()
        .resolveAttentionItem(cardReviewItem.id, 'approve');
    }

    const updated = useSessionStore
      .getState()
      .sessions.find((s) => s.id === fixtureWithPendingFollowup.id);
    expect(updated?.cards.find((c) => c.code === 'C-3')?.column).toBe('Done');
    expect(updated?.turns.find((t) => t.id === 'trn_review')?.status).toBe(
      'Done',
    );
    expect(updated?.status).toBe('Running');
  });
});

describe('Spec003ApiClient & Spec002ApiClient ui_meta wire parsing', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('parses directory browsing, sessions, turns, cards, attention, and error envelopes cleanly', async () => {
    const session = makeSampleSessionFixture(1_700_000_000_000);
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
          url.endsWith(`/api/sessions/${session.id}/turns/trn_build`) &&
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
          url.endsWith(`/api/sessions/${session.id}/cards/crd_C-1`) &&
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
        await client.updateSessionTurn(session.id, 'trn_build', {
          status: 'Done',
        })
      ).id,
    ).toBe(session.id);
    expect((await client.deleteSessionTurn(session.id, 'trn_build')).id).toBe(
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
        await client.updateSessionCard(session.id, 'crd_C-1', {
          column: 'Done',
        })
      ).id,
    ).toBe(session.id);
    expect((await client.deleteSessionCard(session.id, 'crd_C-1')).id).toBe(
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
