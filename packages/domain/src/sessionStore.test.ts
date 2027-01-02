import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  ApiErrorEnvelope,
  BrowseDirectoryResponse,
  InvocationRecord,
  Session,
  SessionCard,
} from '@prometheon/contracts';
import {
  agentConfigFileToProfile,
  defaultDefinitionRegistry,
} from './definitionRegistry';
import { parseFlowTurnDef } from './apiClient';
import type { BuilderWebSocketLike } from './builderApiClient';
import { createSpec002ApiClient } from './spec002ApiClient';
import { GateConflictError, createSpec003ApiClient, parseSessionEventFrame } from './spec003ApiClient';
import type { SessionEventHandlers } from './spec003ApiClient';
import { useAttentionStore } from './attentionStore';
import type { AttentionRow } from './attentionApiClient';
import { Spec002ApiError } from './wireHelpers';
import {
  COORDINATOR_NODE_ID,
  computeContinueSessions,
  computeLast30DaysOverview,
  computePlanWaves,
  computeReplaySnapshot,
  computeSessionUsage,
  createStarterAgents,
  describeSessionStand,
  recomputeSessionStatus,
} from './sessionRules';
import { deliverNotice, useSessionStore } from './sessionStore';
import {
  makeCard,
  makeExec,
  makeSession,
  makeTurn,
} from './testing/sessionFixtures';

function makeSampleSessionFixture(now: number): Session {
  const t0 = now - 30 * 60_000;
  const min = 60_000;
  return makeSession({
    status: 'NeedsYou',
    delivered_round: 1,
    current_round: 2,
    active_turn_id: 'trn_review',
    turns: [
      makeTurn({
        id: 'trn_build',
        order_index: 0,
        round: 1,
        title: '1 Build',
        started_at_utc_ms: t0,
        ended_at_utc_ms: t0 + 10 * min,
        duration_ms: 10 * min,
        tokens: { input_tokens: 10_000, output_tokens: 3_000 },
        agents: [
          makeExec({
            agent_name: 'Backend Dev',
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
      makeTurn({
        id: 'trn_review',
        order_index: 1,
        round: 2,
        title: '2 Review',
        human_gate: true,
        status: 'WaitingForYou',
        started_at_utc_ms: t0 + 10 * min,
        duration_ms: 5 * min,
        tokens: { input_tokens: 2_000, output_tokens: 500 },
        agents: [
          makeExec({
            agent_name: 'QA',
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
      makeCard({
        code: 'C-1',
        column: 'Done',
        passed_qa_first_try: true,
        sent_back_count: 0,
        updated_at_utc_ms: t0 + 6 * min,
      }),
      makeCard({
        code: 'C-2',
        column: 'Done',
        passed_qa_first_try: false,
        sent_back_count: 1,
        updated_at_utc_ms: t0 + 20 * min,
      }),
      makeCard({
        code: 'C-3',
        column: 'HumanReview',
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
    created_at_utc_ms: t0,
    updated_at_utc_ms: now,
  });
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

    expect(computeContinueSessions([])).toEqual([]);

    const emptyOverview = computeLast30DaysOverview([], now);
    expect(emptyOverview).toMatchObject({
      totalSessions: 0,
      completedSessions: 0,
      activeSessions: 0,
      turnsCompleted: 0,
      cardsDone: 0,
      cardsTotal: 0,
      totalInputTokens: 0,
      totalOutputTokens: 0,
      apiEquivalentUsd: 0,
      recentActivity: [],
    });

    const emptySession = makeSession({
      id: 'ses_empty',
      created_at_utc_ms: now,
      updated_at_utc_ms: now,
    });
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
    expect(timelineOnlyUsage.agents[0]?.validOutputPercent).toBeNull();
  });

  it('computes topological plan waves, longest chain, linked groups, and handles cycles safely', () => {
    const cards: SessionCard[] = [
      makeCard({ code: 'C-1', column: 'Done', group_name: 'Foundation' }),
      makeCard({
        code: 'C-2',
        column: 'InProgress',
        group_name: 'Engine',
        depends_on_codes: ['C-1'],
      }),
      makeCard({
        code: 'C-3',
        column: 'Backlog',
        group_name: 'Engine',
        depends_on_codes: ['C-2'],
      }),
      makeCard({
        code: 'C-4',
        column: 'Backlog',
        group_name: 'UI',
        depends_on_codes: ['C-3'],
      }),
      makeCard({
        code: 'C-5',
        column: 'ToTest',
        group_name: 'UI',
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
      makeCard({ code: 'C-A', depends_on_codes: ['C-B'] }),
      makeCard({ code: 'C-B', depends_on_codes: ['C-A'] }),
    ]);
    expect(cyclic.hasCycle).toBe(true);
    expect(cyclic.waves).toHaveLength(1);
    expect(cyclic.waves[0]?.cards.map((c) => c.code)).toEqual(['C-A', 'C-B']);
  });

  it('computes last 30 days overview, session usage, stand description, and replay snapshot', () => {
    const now = Date.UTC(2026, 11, 13, 12, 0, 0);
    const active = makeSampleSessionFixture(now);
    const paused = makeSession({
      id: 'ses_fixture_2',
      title: 'paused design session',
      status: 'Paused',
      created_at_utc_ms: now - 30 * 60_000,
      updated_at_utc_ms: now - 10 * 60_000,
    });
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
    // No harness file prices the model: no cost is shown.
    expect(overview.apiEquivalentUsd).toBeNull();
    const priceOf = (run: { readonly model_label: string }) =>
      run.model_label === 'test-model' ? { input: 3, output: 15 } : undefined;
    expect(
      computeLast30DaysOverview(sessions, now, priceOf).apiEquivalentUsd,
    ).toBeGreaterThan(0);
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
    expect(usage.apiEquivalentUsd).toBeNull();
    // 12k input and 3.5k output tokens at $3 and $15 per million.
    expect(computeSessionUsage(active, priceOf).apiEquivalentUsd).toBe(0.0885);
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

  it('counts the chat replies for the agent that answered, in one row, and leaves a session without them as it was', () => {
    // The daemon's constant: another value would drop every reply without a word.
    const contract = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'crates', 'flow-contracts', 'src', 'coordinator.rs');
    expect(/pub const COORDINATOR_NODE_ID: &str = "([^"]*)";/.exec(readFileSync(contract, 'utf8'))?.[1]).toBe(COORDINATOR_NODE_ID);
    expect(COORDINATOR_NODE_ID).toBe('_coordinator');

    const reply = (id: string, extra: Partial<InvocationRecord> = {}): InvocationRecord => ({
      id, run_id: `run_${id}`, node_id: COORDINATOR_NODE_ID, agent_id: 'agt_chat', iteration: 0, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 3_000, input_tokens: 100, output_tokens: 20, incomplete_metrics: false,
      kind: 'consult', session_id: 'ses_chat', ...extra,
    });
    const priced = reply('inv_1', { usage: [{ model: 'fast-1', usage: { input_tokens: 100, output_tokens: 20 }, cached_input_tokens: 100, cache_write_tokens: 0, reasoning_tokens: 0 }] });
    const moved = reply('inv_2', { succeeded: false, moved: { meant_harness_id: 'fake_cli', meant_model: 'fast-1', harness_id: 'other_cli', model: 'slow-1', reason: 'timeout' } });
    const work = reply('inv_work', { node_id: 'agent-dev', agent_id: 'agt_dev' });
    const session = makeSession({
      id: 'ses_chat',
      turns: [makeTurn({ agents: [makeExec({ agent_name: 'Developer', duration_ms: 10_000, tokens: { input_tokens: 1_000, output_tokens: 200 } })] })],
    });
    const starter = createStarterAgents(1)[0];
    if (starter === undefined) throw new Error('a starter agent ships');
    const roster: AgentProfile[] = [{ ...starter, id: 'agt_chat', name: 'Planner' }];
    const before = computeSessionUsage(session);
    expect(computeSessionUsage(session, undefined, [work], roster)).toEqual(before);

    const usage = computeSessionUsage(session, undefined, [priced, moved, work], roster);
    expect(usage.agents.map((a) => a.agentName)).toEqual(['Developer', 'Planner']);
    expect(usage.agents[1]).toMatchObject({
      workCount: 0, answersCount: 2, inputTokens: 200, outputTokens: 40, cachedTokens: 100, durationMs: 6_000, avgDurationMs: 3_000,
      turnsCount: 0, validOutputPercent: null, errorsCount: 1, limitHits: 1, apiEquivalentUsd: null,
    });
    expect([usage.inputTokens, usage.outputTokens, usage.cachedTokens, usage.wallTimeMs]).toEqual([1_200, 240, 100, before.wallTimeMs]);
    // Priced model by model; an agent no longer in the roster is named by its id.
    const priceOf = (run: { readonly model_label: string }) => (run.model_label === 'fast-1' || run.model_label === 'test-model' ? { input: 3, output: 15 } : undefined);
    const pricedUsage = computeSessionUsage(session, priceOf, [priced]);
    expect(pricedUsage.agents[1]).toMatchObject({ agentName: 'agt_chat', apiEquivalentUsd: 0.0009 });
    expect(pricedUsage.apiEquivalentUsd).toBeCloseTo(0.0069, 6);
  });

  it('costs every try of a step, each recorded run on its own model, though the rows keep only the latest try (FINDINGS #42)', () => {
    // The reviewer failed (900 in, 90 out) and ran again (300, 30); its row keeps the retry, the step both.
    const turn = makeTurn({
      id: 'trn_build',
      tokens: { input_tokens: 1_300, output_tokens: 130 },
      agents: [
        makeExec({ agent_id: 'agt_writer', agent_name: 'Writer', model_label: 'm-cheap', tokens: { input_tokens: 100, output_tokens: 10 } }),
        makeExec({ agent_id: 'agt_reviewer', agent_name: 'Reviewer', model_label: 'm-dear', tokens: { input_tokens: 300, output_tokens: 30 } }),
      ],
    });
    const session = makeSession({ id: 'ses_retry', turns: [turn] });
    // Prices that give each run a whole number of the cent hundredths a cost is rounded to.
    const flat = (): { input: number; output: number } => ({ input: 100, output: 1_000 });
    const at = (input: number, output: number): number => (input * 100 + output * 1_000) / 1_000_000;
    // No record: the step's own tokens, shared as the rows are, are what is costed.
    const shared = computeSessionUsage(session, flat);
    expect([shared.inputTokens, shared.outputTokens]).toEqual([1_300, 130]);
    expect(shared.apiEquivalentUsd).toBeCloseTo(at(1_300, 130), 8);
    expect(shared.agents.map((a) => [a.agentName, a.inputTokens, a.outputTokens])).toEqual([['Writer', 325, 32], ['Reviewer', 975, 98]]);
    expect(computeLast30DaysOverview([session], session.updated_at_utc_ms, flat).apiEquivalentUsd).toBeCloseTo(at(1_300, 130), 8);
    // A single agent is costed the whole step.
    const alone = makeSession({ turns: [makeTurn({ tokens: turn.tokens, agents: [makeExec({ tokens: { input_tokens: 300, output_tokens: 30 } })] })] });
    expect(computeSessionUsage(alone, flat).apiEquivalentUsd).toBeCloseTo(at(1_300, 130), 8);

    // With records: each run on its own model and CLI, the failed try and a consulted peer's answer included.
    const run = (id: string, agent: string, model: string, input: number, output: number, extra: Partial<InvocationRecord> = {}): InvocationRecord => ({
      id, run_id: 'run_1', node_id: `node-${agent}`, agent_id: agent, iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1_000, input_tokens: input, output_tokens: output, incomplete_metrics: false,
      kind: 'work', session_id: 'ses_retry', turn_id: 'trn_build',
      usage: [{ model, usage: { input_tokens: input, output_tokens: output }, cached_input_tokens: 0, cache_write_tokens: 0, reasoning_tokens: 0 }],
      ...extra,
    });
    const records = [
      run('inv_w', 'agt_writer', 'm-cheap', 100, 10),
      run('inv_r1', 'agt_reviewer', 'm-dear', 900, 90, { succeeded: false, error_class: 'internal_error' }),
      run('inv_r2', 'agt_reviewer', 'm-moved', 300, 30, {
        moved: { meant_harness_id: 'cli_a', meant_model: 'm-dear', harness_id: 'cli_b', model: 'm-moved', reason: 'rate_limit' },
      }),
      run('inv_ask', 'agt_peer', 'm-cheap', 40, 4, { kind: 'consult' }),
    ];
    const prices: Record<string, { input: number; output: number }> = { 'm-cheap': { input: 100, output: 200 }, 'm-dear': { input: 1_000, output: 2_000 } };
    const priceOf = (r: { readonly model_label: string; readonly harness_id?: string }) =>
      r.harness_id === 'cli_b' ? { input: 500, output: 500 } : prices[r.model_label];
    const roster: AgentProfile[] = [];
    const usage = computeSessionUsage(session, priceOf, records, roster);
    expect([usage.inputTokens, usage.outputTokens]).toEqual([1_340, 134]);
    const writer = (100 * 100 + 10 * 200) / 1e6;
    const reviewer = (900 * 1_000 + 90 * 2_000) / 1e6 + (300 * 500 + 30 * 500) / 1e6;
    const peer = (40 * 100 + 4 * 200) / 1e6;
    expect(usage.apiEquivalentUsd).toBeCloseTo(writer + reviewer + peer, 8);
    expect(usage.agents.map((a) => [a.agentName, a.inputTokens, a.apiEquivalentUsd])).toEqual([
      ['Writer', 100, expect.closeTo(writer, 8)],
      ['Reviewer', 1_200, expect.closeTo(reviewer, 8)],
      ['agt_peer', 40, expect.closeTo(peer, 8)],
    ]);

    // A step with no agent keeps its tokens and has no price, records or not.
    const bare = makeSession({ turns: [makeTurn({ id: 'trn_build', tokens: { input_tokens: 500, output_tokens: 50 }, agents: [] })] });
    for (const bareUsage of [computeSessionUsage(bare, flat), computeSessionUsage(bare, flat, records)]) {
      expect([bareUsage.inputTokens, bareUsage.outputTokens, bareUsage.apiEquivalentUsd]).toEqual([500, 50, null]);
      expect(bareUsage.agents).toEqual([]);
    }
  });

  it('keeps the row of an agent whose only record in the step is a consult it answered, and counts both', () => {
    // The reviewer's work has no record under this step (an older store); it answered one consult here.
    const turn = makeTurn({
      id: 'trn_build',
      tokens: { input_tokens: 400, output_tokens: 40 },
      agents: [
        makeExec({ agent_id: 'agt_writer', agent_name: 'Writer', model_label: 'm', tokens: { input_tokens: 100, output_tokens: 10 } }),
        makeExec({ agent_id: 'agt_reviewer', agent_name: 'Reviewer', model_label: 'm', tokens: { input_tokens: 300, output_tokens: 30 } }),
      ],
    });
    const session = makeSession({ id: 'ses_consult', turns: [turn] });
    const record = (id: string, agent: string, input: number, output: number, kind: 'work' | 'consult'): InvocationRecord => ({
      id, run_id: 'run_1', node_id: `node-${agent}`, agent_id: agent, iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1_000, input_tokens: input, output_tokens: output, incomplete_metrics: false,
      kind, session_id: 'ses_consult', turn_id: 'trn_build',
      usage: [{ model: 'm', usage: { input_tokens: input, output_tokens: output }, cached_input_tokens: 0, cache_write_tokens: 0, reasoning_tokens: 0 }],
    });
    const flat = (): { input: number; output: number } => ({ input: 100, output: 1_000 });
    const at = (input: number, output: number): number => (input * 100 + output * 1_000) / 1_000_000;
    const usage = computeSessionUsage(session, flat, [record('inv_w', 'agt_writer', 100, 10, 'work'), record('inv_ask', 'agt_reviewer', 50, 5, 'consult')]);
    expect(usage.agents.map((a) => [a.agentName, a.inputTokens, a.outputTokens])).toEqual([['Writer', 100, 10], ['Reviewer', 350, 35]]);
    expect(usage.agents[1]?.apiEquivalentUsd).toBeCloseTo(at(300, 30) + at(50, 5), 8);
    expect([usage.inputTokens, usage.outputTokens]).toEqual([450, 45]);
    expect(usage.apiEquivalentUsd).toBeCloseTo(at(100, 10) + at(300, 30) + at(50, 5), 8);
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
    expect(useSessionStore.getState().errorMessage).not.toBeNull();
    expect(useSessionStore.getState().errorMessage).toBe('Failed to fetch');
  });

  it('a session refused for the disclaimer leaves no error message', async () => {
    const refusal = new Spec002ApiError(409, 'Read and accept the local execution disclaimer before agents run.', [
      { field: 'disclaimer', code: 'DISCLAIMER_REQUIRED', message: 'Read and accept.' },
    ]);
    const client = {
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      createSession: vi.fn<() => Promise<Session>>().mockRejectedValue(refusal),
    };
    await expect(useSessionStore.getState().createSession({
      project_id: null, project_name: 'Demo', title: 'T', brief: '', yolo_enabled: false, turns: [],
    }, client)).rejects.toBe(refusal);
    expect(useSessionStore.getState().errorMessage).toBeNull();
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
    // A required output is never fabricated on the client; it comes from the agents.
    expect(afterReq?.turns[3]?.outputs).toHaveLength(0);
    expect(afterReq?.status).toBe('Completed');
  });

  it('never approves a review card with no gate open: the card stays and the reason is said', async () => {
    const fixture = makeSampleSessionFixture(1_700_000_500_000);
    const fixtureWithPendingFollowup: Session = {
      ...fixture,
      turns: [
        ...fixture.turns,
        makeTurn({
          id: 'trn_ship',
          order_index: 2,
          round: 2,
          title: '3 Ship',
          status: 'Pending',
        }),
      ],
    };
    useSessionStore.getState().setSessions([fixtureWithPendingFollowup]);
    // The row as the daemon lists a card in Human review that no gate holds.
    await useSessionStore.getState().resolveAttentionItem({
      id: 'att_card_review_crd_C-3', kind: 'HumanReviewGate', session_id: fixture.id, session_title: fixture.title,
      project_name: fixture.project_name, card_code: 'C-3', sentence: 'Card C-3 is ready for human review',
      action_label: 'Review', waiting_since_utc_ms: 1,
    }, 'approve');

    const updated = useSessionStore
      .getState()
      .sessions.find((s) => s.id === fixtureWithPendingFollowup.id);
    expect(updated?.cards.find((c) => c.code === 'C-3')?.column).toBe('HumanReview');
    expect(useSessionStore.getState().errorMessage).toBe('Nothing waits for your approval on C-3 now.');
  });

  it('resolves cross-workspace unloaded sessions, drops 409 answered rows without error, and throws on real failures', async () => {
    const unloaded = makeSession({
      id: 'ses_other_ws',
      project_name: 'other',
      status: 'NeedsYou',
      turns: [makeTurn({ id: 'trn_wait', session_id: 'ses_other_ws', title: '1 Spec', status: 'WaitingForYou' })],
    });
    const attentionRow = (id: string, over: Partial<AttentionRow>): AttentionRow => ({
      id,
      kind: 'TurnWaitingForYou',
      session_id: unloaded.id,
      session_title: unloaded.title,
      project_name: unloaded.project_name,
      turn_id: 'trn_wait',
      sentence: id,
      action_label: 'Continue',
      waiting_since_utc_ms: 1,
      ...over,
    });

    // 1. Unloaded session waiting turn: loads session via getSession, advances turn, drops row.
    const doneSession: Session = {
      ...unloaded,
      status: 'Completed',
      turns: unloaded.turns.map((t) => ({ ...t, status: 'Done' as const })),
    };
    const getSession = vi.fn<() => Promise<Session>>().mockResolvedValue(unloaded);
    const updateSessionTurn = vi.fn<() => Promise<Session>>().mockResolvedValue(doneSession);
    const listAttention = vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] }));
    const baseClient = createSpec003ApiClient('http://127.0.0.1:4321');
    const waitRow = attentionRow('att_turn_wait', {});
    useAttentionStore.setState({ items: [waitRow], loaded: true });
    expect(useSessionStore.getState().sessions).toEqual([]);
    await useSessionStore.getState().resolveAttentionItem(waitRow, 'continue', {
      ...baseClient,
      getSession,
      updateSessionTurn,
      listAttention,
    });
    expect(getSession).toHaveBeenCalledWith('ses_other_ws');
    expect(updateSessionTurn).toHaveBeenCalledWith('ses_other_ws', 'trn_wait', {
      status: 'Done',
      add_output: null,
      add_activity: 'Completed 1 Spec',
    });
    expect(useAttentionStore.getState().items).toEqual([]);
    expect(useSessionStore.getState().sessions[0]?.id).toBe('ses_other_ws');

    // 2. Closed gate 409 conflict: drops row cleanly with no error.
    const gate = {
      gate_id: 'gat_closed',
      session_id: 'ses_other_ws',
      kind: 'approve_output' as const,
      version: 1,
      prompt: 'Approve spec',
      turn_id: 'trn_wait',
      opened_at_utc_ms: 1,
    };
    const gateRow = attentionRow('att_gate_closed', { kind: 'HumanReviewGate', gate, action_label: 'Approve' });
    useSessionStore.getState().reset();
    useAttentionStore.setState({ items: [gateRow], loaded: true });
    await useSessionStore.getState().resolveAttentionItem(gateRow, 'approve', {
      ...baseClient,
      decideGate: vi.fn().mockRejectedValue(new GateConflictError({ error: 'Already decided', reason: 'closed', current_version: 2 })),
      getSession,
      listAttention,
    });
    expect(useAttentionStore.getState().items).toEqual([]);
    expect(useSessionStore.getState().errorMessage).toBeNull();
    expect(useSessionStore.getState().lastGateError).toBeNull();

    // 3. Turn retry on unloaded session + 409 already-retried conflict drops row, while 500 throws and keeps row.
    const failRow = attentionRow('att_turn_fail', { kind: 'FailedTurn', action_label: 'Retry' });
    useSessionStore.getState().reset();
    useAttentionStore.setState({ items: [failRow], loaded: true });
    await expect(
      useSessionStore.getState().resolveAttentionItem(failRow, 'retry', {
        ...baseClient,
        retrySessionTurn: vi.fn().mockRejectedValue(new Spec002ApiError(500, 'Disk full')),
        getSession,
      }),
    ).rejects.toThrow('Disk full');
    expect(useAttentionStore.getState().items.map((r) => r.id)).toEqual(['att_turn_fail']);

    await useSessionStore.getState().resolveAttentionItem(failRow, 'retry', {
      ...baseClient,
      retrySessionTurn: vi.fn().mockRejectedValue(new Spec002ApiError(409, 'The turn has no failed attempt to retry')),
      getSession,
    });
    expect(useAttentionStore.getState().items).toEqual([]);
    expect(useSessionStore.getState().errorMessage).toBeNull();
  });

  it('sends the round the session is in with a gate decision', async () => {
    const shown = makeSession({ id: 'ses_round', status: 'NeedsYou', current_round: 2 });
    const gate = {
      gate_id: 'gat_round',
      session_id: 'ses_round',
      kind: 'approve_output' as const,
      version: 1,
      prompt: 'Approve spec',
      opened_at_utc_ms: 1,
    };
    useSessionStore.getState().setSessions([shown]);
    useSessionStore.setState({ gates: [gate] });
    const stale = new GateConflictError({ error: 'Another round', reason: 'gate_round_stale', current_version: 1 });
    const decideGate = vi.fn().mockRejectedValue(stale);
    const ok = await useSessionStore.getState().decideGate(gate, { decision: 'approve' }, {
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      decideGate,
      getSession: vi.fn<() => Promise<Session>>().mockResolvedValue(shown),
      listAttention: vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] })),
    });
    expect(ok).toBe(false);
    expect(decideGate).toHaveBeenCalledWith('ses_round', 'gat_round', { expected_version: 1, decision: { decision: 'approve' }, round: 2 });
    expect(useSessionStore.getState().lastGateConflictReason).toBe('gate_round_stale');
  });

  it('uses the stored client fallback when addCard is called without a client argument', async () => {
    const base = makeSampleSessionFixture(1_700_000_500_000);
    const serverCard = makeCard({
      id: 'crd_remote_99',
      session_id: base.id,
      code: 'C-99',
      title: 'Server persisted card',
    });
    const serverSession: Session = { ...base, cards: [...base.cards, serverCard] };
    const createSessionCard = vi.fn(() => Promise.resolve(serverSession));
    const fakeClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      createSessionCard,
    };

    useSessionStore.getState().setSessions([base]);
    useSessionStore.getState().setClient(fakeClient);
    const req = {
      title: 'Server persisted card',
      brief: 'Persist through stored client',
      column: 'Backlog' as const,
      tags: [],
      depends_on_codes: [],
    };

    const result = await useSessionStore.getState().addCard(base.id, req);
    expect(createSessionCard).toHaveBeenCalledTimes(1);
    expect(createSessionCard).toHaveBeenCalledWith(base.id, req);
    expect(result?.cards.some((c) => c.id === 'crd_remote_99')).toBe(true);
  });
});

class FakeSocket implements BuilderWebSocketLike {
  readyState = 0;
  closed = false;
  readonly url: string;
  private readonly listeners = new Map<string, ((event: unknown) => void)[]>();
  constructor(url: string) {
    this.url = url;
  }
  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  close(): void {
    this.closed = true;
  }
  emit(type: string, event: unknown = {}): void {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }
  send(seq: number, stream: 'run' | 'session', type: string): void {
    const payload = { stream, event: { type } };
    this.emit('message', { data: JSON.stringify({ seq, ts_utc_ms: 1, session_id: 'ses_live', payload }) });
  }
}

describe('live session events, retry and step fields (TURN-05)', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('streams session events with seq replay after a dropped connection', () => {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    const client = createSpec003ApiClient('http://127.0.0.1:4321', {
      webSocketFactory: (url) => {
        const socket = new FakeSocket(url);
        sockets.push(socket);
        return socket;
      },
    });
    const seen: string[] = [];
    const stop = client.connectSessionEvents?.('ses_live', {
      onEvent: (frame) => seen.push(`${String(frame.seq)}:${frame.stream}:${frame.type}`),
    });
    expect(sockets[0]?.url).toBe('ws://127.0.0.1:4321/api/sessions/ses_live/ws');
    sockets[0]?.send(3, 'session', 'turn_started');
    sockets[0]?.send(4, 'run', 'node_state');
    sockets[0]?.send(4, 'session', 'turn_finished');
    sockets[0]?.emit('close');
    vi.runOnlyPendingTimers();
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/api/sessions/ses_live/ws?since_seq=4');
    sockets[1]?.send(5, 'session', 'output_checked');
    expect(seen).toEqual(['3:session:turn_started', '4:run:run', '5:session:output_checked']);
    stop?.();
    expect(sockets).toHaveLength(2);
  });

  it('reloads a watched session on each session event and shares one stream per session', async () => {
    const base = makeSession({ id: 'ses_live', turns: [makeTurn({ id: 'trn_a', session_id: 'ses_live' })] });
    const live = makeSession({
      ...base,
      turns: [makeTurn({ id: 'trn_a', session_id: 'ses_live', status: 'Running', activity: [{ id: 'a1', text: 'Agent started', timestamp_utc_ms: 1 }] })],
    });
    const captured: { handlers?: SessionEventHandlers } = {};
    const stop = vi.fn();
    const connectSessionEvents = vi.fn((_id: string, h: SessionEventHandlers) => {
      captured.handlers = h;
      return stop;
    });
    const getSession = vi.fn(() => Promise.resolve(live));
    useSessionStore.getState().setSessions([base]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), connectSessionEvents, getSession });

    const releaseA = useSessionStore.getState().watchSession(base.id);
    const releaseB = useSessionStore.getState().watchSession(base.id);
    expect(connectSessionEvents).toHaveBeenCalledTimes(1);
    captured.handlers?.onEvent({ seq: 1, stream: 'run', type: 'run' });
    expect(getSession).not.toHaveBeenCalled();
    captured.handlers?.onEvent({ seq: 2, stream: 'session', type: 'turn_started' });
    await vi.waitFor(() => {
      expect(useSessionStore.getState().sessions[0]?.turns[0]?.activity[0]?.text).toBe('Agent started');
    });
    releaseA();
    releaseA();
    expect(stop).not.toHaveBeenCalled();
    releaseB();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it('reads the cards of card_git_updated and reloads the session with their new counts (GETGIT-01)', async () => {
    const frame = parseSessionEventFrame({ seq: 7, payload: { stream: 'session', event: { type: 'card_git_updated', card_ids: ['crd_1'] } } });
    expect(frame.cardGitUpdated).toEqual(['crd_1']);
    expect(() => parseSessionEventFrame({ seq: 8, payload: { stream: 'session', event: { type: 'card_git_updated' } } })).toThrow();
    const base = makeSession({ id: 'ses_git', cards: [makeCard({ id: 'crd_1', session_id: 'ses_git', commits_count: 0 })] });
    const counted = makeSession({ ...base, cards: [makeCard({ id: 'crd_1', session_id: 'ses_git', commits_count: 2 })] });
    const captured: { handlers?: SessionEventHandlers } = {};
    const connectSessionEvents = vi.fn((_id: string, h: SessionEventHandlers) => {
      captured.handlers = h;
      return vi.fn();
    });
    const getSession = vi.fn(() => Promise.resolve(counted));
    useSessionStore.getState().setSessions([base]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), connectSessionEvents, getSession });
    const release = useSessionStore.getState().watchSession(base.id);
    captured.handlers?.onEvent(frame);
    await vi.waitFor(() => {
      expect(useSessionStore.getState().sessions[0]?.cards[0]?.commits_count).toBe(2);
    });
    release();
  });

  it('retries a failed turn through POST …/retry and reloads the session', async () => {
    const failed = makeSession({ id: 'ses_r', turns: [makeTurn({ id: 'trn_f', session_id: 'ses_r', status: 'Failed' })] });
    const retried = makeSession({ ...failed, turns: [makeTurn({ id: 'trn_f', session_id: 'ses_r', status: 'Running' })] });
    const fetchMock = vi.fn((url: string, init: RequestInit) =>
      Promise.resolve(
        init.method === 'POST'
          ? new Response('[]', { status: 202 })
          : new Response(JSON.stringify(retried), { status: 200 }),
      ),
    );
    vi.stubGlobal('fetch', fetchMock);
    useSessionStore.getState().setSessions([failed]);
    const ok = await useSessionStore.getState().retryTurn(failed.id, 'trn_f', createSpec003ApiClient('http://127.0.0.1:4321'));
    expect(ok).toBe(true);
    expect(fetchMock.mock.calls[0]?.[0]).toBe('http://127.0.0.1:4321/api/sessions/ses_r/turns/trn_f/retry');
    expect(fetchMock.mock.calls[0]?.[1].method).toBe('POST');
    expect(useSessionStore.getState().sessions[0]?.turns[0]?.status).toBe('Running');
  });

  it('keeps the declarative step fields of a saved flow', () => {
    const step = parseFlowTurnDef(
      {
        id: 'step_build', order_index: 0, title: 'Build', description: '', output_name: null, output_kind: null,
        conversation_turns: null, skippable_when: 'input_is_spec', step_mode: 'per_card_loop',
        prerequisite_outputs: ['spec'], max_parallel_cards: 3, app_tools: ['ask_user'],
      },
      'turn',
    );
    expect(step).toMatchObject({
      skippable_when: 'input_is_spec', step_mode: 'per_card_loop', prerequisite_outputs: ['spec'],
      max_parallel_cards: 3, app_tools: ['ask_user'],
    });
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
    const attention = { items: [], notices: [], activity: [] };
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
        if (url.endsWith('/api/fs/check') && method === 'POST') {
          return jsonOk({
            canonical_path: '/Users/dev/calculadora',
            is_writable_on_disk: true,
            git_branch: 'main',
          });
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
    const checked = await client.checkDirectory('/Users/dev/calculadora');
    expect(checked.is_writable_on_disk).toBe(true);
    expect(checked.canonical_path).toBe('/Users/dev/calculadora');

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
    expect(await client.listAttention()).toEqual(attention);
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

describe('deliverNotice (DELIVERY-07)', () => {
  const refused = {
    results: [{ folder_id: 'fld_main', outcome: { outcome: 'refused' as const, reason: 'Main Repo was not delivered: no step has worked in it yet.' } }],
  };

  it('shows every refusal while the status was never read', () => {
    expect(deliverNotice(refused, null)).toEqual({ kind: 'delivered', delivered: 0, conflicts: 0, reasons: ['Main Repo was not delivered: no step has worked in it yet.'] });
  });

  it('leaves out a refusal for a folder the status does not list', () => {
    expect(deliverNotice(refused, new Set(['fld_other']))).toEqual({ kind: 'none_deliverable' });
  });
});
