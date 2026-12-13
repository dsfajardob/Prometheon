import type {
  AgentBackingKind,
  AgentCategory,
  AgentProfile,
  AttentionItem,
  CliProviderId,
  OutputContract,
  Session,
  SessionAssetRecord,
  SessionCard,
  SessionId,
  SessionStatus,
  SessionTimelineSpan,
  SessionTurn,
  TurnAgentExecution,
} from '@prometheon/contracts';
import { getHarnessClass } from './harnessClasses';

const MS_PER_DAY = 86_400_000;

export interface Last30DaysDayBucket {
  readonly dayIso: string;
  readonly startUtcMs: number;
  readonly sessionsCount: number;
  readonly turnsCompleted: number;
  readonly totalTokens: number;
  readonly apiEquivalentUsd: number;
}

export interface RecentActivityEntry {
  readonly id: string;
  readonly sessionId: SessionId;
  readonly sessionTitle: string;
  readonly text: string;
  readonly timestampUtcMs: number;
}

export interface Last30DaysOverview {
  readonly totalSessions: number;
  readonly completedSessions: number;
  readonly activeSessions: number;
  readonly needsYouCount: number;
  readonly turnsCompleted: number;
  readonly cardsDone: number;
  readonly cardsTotal: number;
  readonly totalInputTokens: number;
  readonly totalOutputTokens: number;
  readonly billedUsd: number;
  readonly apiEquivalentUsd: number;
  readonly dailyBuckets: readonly Last30DaysDayBucket[];
  readonly recentActivity: readonly RecentActivityEntry[];
}

export interface PlanWaveGroup {
  readonly name: string;
  readonly cardCount: number;
  readonly doneCount: number;
}

export interface PlanWaveColumn {
  readonly waveNumber: number;
  readonly label: string;
  readonly cards: readonly SessionCard[];
}

export interface PlanWavesSummary {
  readonly doneCards: readonly SessionCard[];
  readonly waves: readonly PlanWaveColumn[];
  readonly longestChainWaves: number;
  readonly linkedGroups: readonly PlanWaveGroup[];
  readonly hasCycle: boolean;
}

export interface AgentUsageRow {
  readonly agentName: string;
  readonly agentRole: string;
  readonly modelLabel: string;
  readonly workCount: number;
  readonly answersCount: number;
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cachedTokens: number;
  readonly durationMs: number;
  readonly avgDurationMs: number;
  readonly turnsCount: number;
  readonly validOutputPercent: number;
  readonly errorsCount: number;
  readonly limitHits: number;
  readonly billedUsd: number;
  readonly apiEquivalentUsd: number;
  readonly incomplete: boolean;
}

export interface SessionUsageSummary {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cachedTokens: number;
  readonly wallTimeMs: number;
  readonly cardsDone: number;
  readonly cardsTotal: number;
  readonly passedQaAtOnce: number;
  readonly passedOnRetry: number;
  readonly notPassed: number;
  readonly cardsSentBack: number;
  readonly billedUsd: number;
  readonly apiEquivalentUsd: number;
  readonly incompleteAgentNames: readonly string[];
  readonly agents: readonly AgentUsageRow[];
}

export type ReplayTurnState = 'done' | 'active' | 'pending';
export type ReplayAgentState = 'done' | 'active' | 'idle';

export interface ReplayTurnStatus {
  readonly turn: SessionTurn;
  readonly state: ReplayTurnState;
}

export interface ReplayAgentStatus {
  readonly agentName: string;
  readonly status: ReplayAgentState;
  readonly currentLabel: string | null;
}

export interface ReplaySnapshot {
  readonly clampedProgress: number;
  readonly sessionStartMs: number;
  readonly sessionEndMs: number;
  readonly currentTimestampMs: number;
  readonly turns: readonly ReplayTurnStatus[];
  readonly activeSpans: readonly SessionTimelineSpan[];
  readonly completedSpans: readonly SessionTimelineSpan[];
  readonly agents: readonly ReplayAgentStatus[];
  readonly completedCards: readonly SessionCard[];
  readonly cardsDoneCount: number;
}

export function computeApiEquivalentUsd(
  inputTokens: number,
  outputTokens: number,
): number {
  const raw = (inputTokens * 3 + outputTokens * 15) / 1_000_000;
  return Math.round(raw * 10_000) / 10_000;
}

export function recomputeSessionStatus(
  turns: readonly SessionTurn[],
  cards: readonly SessionCard[],
  currentStatus?: SessionStatus,
): SessionStatus {
  if (turns.some((turn) => turn.status === 'Failed')) {
    return 'Failed';
  }
  if (
    turns.some((turn) => turn.status === 'WaitingForYou') ||
    cards.some(
      (card) => card.column === 'HumanReview' || card.column === 'Blocked',
    )
  ) {
    return 'NeedsYou';
  }
  if (turns.some((turn) => turn.status === 'Running')) {
    return 'Running';
  }
  const allTurnsFinished =
    turns.length > 0 &&
    turns.every((turn) => turn.status === 'Done' || turn.status === 'Skipped');
  const allCardsDone =
    cards.length === 0 || cards.every((card) => card.column === 'Done');
  if (allTurnsFinished && allCardsDone) {
    return 'Completed';
  }
  if (currentStatus === 'Paused') {
    return 'Paused';
  }
  if (turns.some((turn) => turn.status === 'Pending')) {
    return 'Running';
  }
  return currentStatus ?? 'Paused';
}

function isHumanSpeaker(speaker: string): boolean {
  const normalized = speaker.trim().toLowerCase();
  return (
    normalized === 'you' ||
    normalized === 'user' ||
    normalized === 'human' ||
    normalized === 'operator'
  );
}

export function computeAttentionItems(
  sessions: readonly Session[],
  agents: readonly AgentProfile[] = [],
): readonly AttentionItem[] {
  const items: AttentionItem[] = [];

  for (const session of sessions) {
    for (const turn of session.turns) {
      if (turn.status === 'WaitingForYou') {
        items.push({
          id: `attn-turn-${session.id}-${turn.id}`,
          kind: turn.human_gate ? 'HumanReviewGate' : 'TurnWaitingForYou',
          session_id: session.id,
          session_title: session.title,
          project_id: session.project_id ?? null,
          project_name: session.project_name,
          turn_id: turn.id,
          card_code: null,
          sentence: turn.human_gate
            ? `Human gate waiting on "${turn.title}" (Round ${String(turn.round)})`
            : `Turn "${turn.title}" is waiting for your input`,
          action_label: turn.human_gate ? 'Approve gate' : 'Continue turn',
          waiting_since_utc_ms:
            turn.started_at_utc_ms ?? session.updated_at_utc_ms,
        });
      } else if (turn.status === 'Failed') {
        items.push({
          id: `attn-failed-${session.id}-${turn.id}`,
          kind: 'FailedTurn',
          session_id: session.id,
          session_title: session.title,
          project_id: session.project_id ?? null,
          project_name: session.project_name,
          turn_id: turn.id,
          card_code: null,
          sentence: `Turn "${turn.title}" failed in Round ${String(turn.round)}`,
          action_label: 'Retry turn',
          waiting_since_utc_ms:
            turn.ended_at_utc_ms ?? session.updated_at_utc_ms,
        });
      }

      if (turn.status !== 'Done' && turn.status !== 'Skipped') {
        for (let idx = 0; idx < turn.conversation.length; idx += 1) {
          const entry = turn.conversation[idx];
          if (entry === undefined) {
            continue;
          }
          if (isHumanSpeaker(entry.speaker)) {
            continue;
          }
          if (!entry.text.trim().endsWith('?')) {
            continue;
          }
          const hasReplyAfter = turn.conversation
            .slice(idx + 1)
            .some((later) => isHumanSpeaker(later.speaker));
          if (!hasReplyAfter) {
            items.push({
              id: `attn-question-${session.id}-${turn.id}-${entry.id}`,
              kind: 'AgentQuestion',
              session_id: session.id,
              session_title: session.title,
              project_id: session.project_id ?? null,
              project_name: session.project_name,
              turn_id: turn.id,
              card_code: null,
              sentence: `${entry.speaker}: ${entry.text}`,
              action_label: 'Continue',
              waiting_since_utc_ms: entry.timestamp_utc_ms,
            });
          }
        }
      }
    }

    for (const card of session.cards) {
      if (card.column === 'HumanReview') {
        items.push({
          id: `attn-review-${session.id}-${card.id}`,
          kind: 'HumanReviewGate',
          session_id: session.id,
          session_title: session.title,
          project_id: session.project_id ?? null,
          project_name: session.project_name,
          turn_id: null,
          card_code: card.code,
          sentence: `Card ${card.code} (${card.title}) is waiting for human review`,
          action_label: 'Approve card',
          waiting_since_utc_ms: card.updated_at_utc_ms,
        });
      } else if (card.column === 'Blocked') {
        items.push({
          id: `attn-blocked-${session.id}-${card.id}`,
          kind: 'BlockedCard',
          session_id: session.id,
          session_title: session.title,
          project_id: session.project_id ?? null,
          project_name: session.project_name,
          turn_id: null,
          card_code: card.code,
          sentence: `Card ${card.code} (${card.title}) is blocked`,
          action_label: 'Unblock card',
          waiting_since_utc_ms: card.updated_at_utc_ms,
        });
      }
    }
  }

  for (const agent of agents) {
    const quotaWindows = agent.ui_meta?.quota_windows ?? [];
    for (const window of quotaWindows) {
      if (window.used_percent >= 95) {
        items.push({
          id: `attn-quota-${agent.id}-${window.label}`,
          kind: 'QuotaWarning',
          session_id: '',
          session_title: agent.name,
          project_id: agent.project_id ?? null,
          project_name:
            agent.project_id !== null && agent.project_id !== undefined
              ? 'Project Agent'
              : 'Global Roster',
          turn_id: null,
          card_code: null,
          sentence: `${agent.name} quota "${window.label}" at ${String(window.used_percent)}% (${window.reset_note})`,
          action_label: 'Inspect quota',
          waiting_since_utc_ms: agent.updated_at_utc_ms,
        });
      }
    }
  }

  return [...items].sort(
    (a, b) => b.waiting_since_utc_ms - a.waiting_since_utc_ms,
  );
}

function sessionPriorityRank(status: SessionStatus): number {
  switch (status) {
    case 'NeedsYou':
      return 0;
    case 'Running':
      return 1;
    case 'Failed':
      return 2;
    case 'Paused':
      return 3;
    case 'Completed':
      return 4;
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function computeContinueSessions(
  sessions: readonly Session[],
): readonly Session[] {
  return sessions
    .filter((session) => session.status !== 'Completed')
    .slice()
    .sort((a, b) => {
      const rankDiff =
        sessionPriorityRank(a.status) - sessionPriorityRank(b.status);
      if (rankDiff !== 0) {
        return rankDiff;
      }
      return b.updated_at_utc_ms - a.updated_at_utc_ms;
    });
}

function stripLeadingStepNumber(title: string): string {
  return title.replace(/^\d+\s+/, '').trim() || title;
}

export function describeSessionStand(session: Session): string {
  const parts: string[] = [];
  const totalCards = session.cards.length;
  const doneCards = session.cards.filter(
    (card) => card.column === 'Done',
  ).length;
  const waitingCard = session.cards.find(
    (card) => card.column === 'HumanReview' || card.column === 'Blocked',
  );

  const waitingTurn = session.turns.find(
    (turn) => turn.status === 'WaitingForYou',
  );
  const runningTurn = session.turns.find((turn) => turn.status === 'Running');
  const failedTurn = session.turns.find((turn) => turn.status === 'Failed');
  const pendingTurn = session.turns.find((turn) => turn.status === 'Pending');
  const activeTurn =
    session.turns.find((turn) => turn.id === session.active_turn_id) ??
    waitingTurn ??
    runningTurn ??
    failedTurn ??
    pendingTurn ??
    session.turns[session.turns.length - 1];

  if (session.current_round > 0 && totalCards > 0) {
    parts.push(`Round ${String(session.current_round)}`);
  } else if (session.turns.length > 0 && activeTurn !== undefined) {
    const idx = session.turns.findIndex((t) => t.id === activeTurn.id);
    const turnNumber = idx >= 0 ? idx + 1 : 1;
    parts.push(
      `Turn ${String(turnNumber)} of ${String(session.turns.length)}`,
    );
  }

  if (waitingTurn !== undefined && waitingCard !== undefined) {
    parts.push(
      `${stripLeadingStepNumber(waitingTurn.title)} waiting on ${waitingCard.code}`,
    );
  } else if (waitingTurn !== undefined) {
    parts.push(`Waiting on ${stripLeadingStepNumber(waitingTurn.title)}`);
  } else if (waitingCard !== undefined) {
    parts.push(`Waiting on ${waitingCard.code}`);
  } else if (failedTurn !== undefined) {
    parts.push(`${stripLeadingStepNumber(failedTurn.title)} failed`);
  } else if (runningTurn !== undefined) {
    parts.push(`Running ${stripLeadingStepNumber(runningTurn.title)}`);
  } else if (session.status === 'Completed') {
    parts.push(
      session.turns.length > 0
        ? `Completed ${String(session.turns.length)} turns`
        : 'Completed',
    );
  } else if (pendingTurn !== undefined) {
    parts.push(
      session.status === 'Paused'
        ? `Paused before ${stripLeadingStepNumber(pendingTurn.title)}`
        : `Ready for ${stripLeadingStepNumber(pendingTurn.title)}`,
    );
  } else {
    parts.push(session.status);
  }

  if (totalCards > 0) {
    parts.push(`${String(doneCards)} of ${String(totalCards)} cards done`);
  }

  return parts.join(' · ');
}

function utcMidnightMs(timestampMs: number): number {
  const date = new Date(timestampMs);
  return Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate());
}

function formatDayIso(midnightMs: number): string {
  return new Date(midnightMs).toISOString().slice(0, 10);
}

export function computeLast30DaysOverview(
  sessions: readonly Session[],
  nowUtcMs: number = Date.now(),
): Last30DaysOverview {
  const todayMidnight = utcMidnightMs(nowUtcMs);
  const windowStart = todayMidnight - 29 * MS_PER_DAY;
  const windowEnd = todayMidnight + MS_PER_DAY;

  const bucketStarts: number[] = [];
  const bucketMap = new Map<
    number,
    {
      sessions: Set<SessionId>;
      turnsCompleted: number;
      inputTokens: number;
      outputTokens: number;
    }
  >();

  for (let i = 0; i < 30; i += 1) {
    const start = windowStart + i * MS_PER_DAY;
    bucketStarts.push(start);
    bucketMap.set(start, {
      sessions: new Set<SessionId>(),
      turnsCompleted: 0,
      inputTokens: 0,
      outputTokens: 0,
    });
  }

  const scopedSessions = sessions.filter(
    (session) =>
      session.updated_at_utc_ms >= windowStart &&
      session.created_at_utc_ms < windowEnd,
  );

  let completedSessions = 0;
  let activeSessions = 0;
  let needsYouCount = 0;
  let turnsCompleted = 0;
  let cardsDone = 0;
  let cardsTotal = 0;
  let totalInputTokens = 0;
  let totalOutputTokens = 0;

  const activityEntries: RecentActivityEntry[] = [];

  for (const session of scopedSessions) {
    if (session.status === 'Completed') {
      completedSessions += 1;
    } else if (
      session.status === 'Running' ||
      session.status === 'NeedsYou' ||
      session.status === 'Paused'
    ) {
      activeSessions += 1;
    }
    if (session.status === 'NeedsYou') {
      needsYouCount += 1;
    }

    const sessionBucketStart = utcMidnightMs(session.updated_at_utc_ms);
    const sessionBucket = bucketMap.get(sessionBucketStart);
    if (sessionBucket !== undefined) {
      sessionBucket.sessions.add(session.id);
    }

    cardsTotal += session.cards.length;
    for (const card of session.cards) {
      if (card.column === 'Done') {
        cardsDone += 1;
      }
    }

    for (const turn of session.turns) {
      totalInputTokens += turn.tokens.input_tokens;
      totalOutputTokens += turn.tokens.output_tokens;
      if (turn.status === 'Done') {
        turnsCompleted += 1;
      }

      const turnTs =
        turn.ended_at_utc_ms ??
        turn.started_at_utc_ms ??
        session.updated_at_utc_ms;
      const turnBucketStart = utcMidnightMs(turnTs);
      const turnBucket = bucketMap.get(turnBucketStart);
      if (turnBucket !== undefined) {
        turnBucket.sessions.add(session.id);
        if (turn.status === 'Done') {
          turnBucket.turnsCompleted += 1;
        }
        turnBucket.inputTokens += turn.tokens.input_tokens;
        turnBucket.outputTokens += turn.tokens.output_tokens;
      }

      for (const act of turn.activity) {
        activityEntries.push({
          id: `${session.id}-${turn.id}-${act.id}`,
          sessionId: session.id,
          sessionTitle: session.title,
          text: act.text,
          timestampUtcMs: act.timestamp_utc_ms,
        });
      }
    }
  }

  const dailyBuckets: Last30DaysDayBucket[] = bucketStarts.map((start) => {
    const entry = bucketMap.get(start);
    const input = entry?.inputTokens ?? 0;
    const output = entry?.outputTokens ?? 0;
    return {
      dayIso: formatDayIso(start),
      startUtcMs: start,
      sessionsCount: entry?.sessions.size ?? 0,
      turnsCompleted: entry?.turnsCompleted ?? 0,
      totalTokens: input + output,
      apiEquivalentUsd: computeApiEquivalentUsd(input, output),
    };
  });

  activityEntries.sort((a, b) => b.timestampUtcMs - a.timestampUtcMs);

  return {
    totalSessions: scopedSessions.length,
    completedSessions,
    activeSessions,
    needsYouCount,
    turnsCompleted,
    cardsDone,
    cardsTotal,
    totalInputTokens,
    totalOutputTokens,
    billedUsd: 0,
    apiEquivalentUsd: computeApiEquivalentUsd(
      totalInputTokens,
      totalOutputTokens,
    ),
    dailyBuckets,
    recentActivity: activityEntries.slice(0, 20),
  };
}

export function computePlanWaves(
  cards: readonly SessionCard[],
): PlanWavesSummary {
  const doneCards: SessionCard[] = [];
  const remainingCards: SessionCard[] = [];

  const groupOrder: string[] = [];
  const groupStats = new Map<
    string,
    { cardCount: number; doneCount: number }
  >();

  for (const card of cards) {
    if (card.column === 'Done') {
      doneCards.push(card);
    } else {
      remainingCards.push(card);
    }

    const groupName = card.group_name?.trim() ?? '';
    if (groupName.length > 0) {
      const existing = groupStats.get(groupName);
      if (existing === undefined) {
        groupOrder.push(groupName);
        groupStats.set(groupName, {
          cardCount: 1,
          doneCount: card.column === 'Done' ? 1 : 0,
        });
      } else {
        existing.cardCount += 1;
        if (card.column === 'Done') {
          existing.doneCount += 1;
        }
      }
    }
  }

  const linkedGroups: PlanWaveGroup[] = groupOrder.map((name) => {
    const stats = groupStats.get(name);
    return {
      name,
      cardCount: stats?.cardCount ?? 0,
      doneCount: stats?.doneCount ?? 0,
    };
  });

  if (remainingCards.length === 0) {
    return {
      doneCards,
      waves: [],
      longestChainWaves: 0,
      linkedGroups,
      hasCycle: false,
    };
  }

  const remainingByCode = new Map<string, SessionCard>();
  for (const card of remainingCards) {
    remainingByCode.set(card.code, card);
  }

  const inDegree = new Map<string, number>();
  const dependents = new Map<string, string[]>();

  for (const card of remainingCards) {
    inDegree.set(card.code, 0);
    dependents.set(card.code, []);
  }

  for (const card of remainingCards) {
    const uniqueDeps = new Set<string>();
    for (const depCode of card.depends_on_codes) {
      if (depCode !== card.code && remainingByCode.has(depCode)) {
        uniqueDeps.add(depCode);
      } else if (depCode === card.code) {
        uniqueDeps.add(depCode);
      }
    }
    inDegree.set(card.code, uniqueDeps.size);
    for (const depCode of uniqueDeps) {
      if (depCode !== card.code) {
        const list = dependents.get(depCode);
        if (list !== undefined) {
          list.push(card.code);
        }
      }
    }
  }

  const waves: PlanWaveColumn[] = [];
  const scheduled = new Set<string>();
  let frontier = remainingCards
    .filter((card) => (inDegree.get(card.code) ?? 0) === 0)
    .map((card) => card.code);

  let waveNumber = 1;
  while (frontier.length > 0) {
    const waveCards: SessionCard[] = [];
    const nextFrontier: string[] = [];

    for (const code of frontier) {
      if (scheduled.has(code)) {
        continue;
      }
      scheduled.add(code);
      const card = remainingByCode.get(code);
      if (card !== undefined) {
        waveCards.push(card);
      }
    }

    if (waveCards.length === 0) {
      break;
    }

    waves.push({
      waveNumber,
      label: `Wave ${String(waveNumber)}`,
      cards: waveCards,
    });
    waveNumber += 1;

    for (const card of waveCards) {
      const children = dependents.get(card.code) ?? [];
      for (const childCode of children) {
        if (scheduled.has(childCode)) {
          continue;
        }
        const nextDegree = (inDegree.get(childCode) ?? 0) - 1;
        inDegree.set(childCode, nextDegree);
        if (nextDegree <= 0) {
          nextFrontier.push(childCode);
        }
      }
    }

    frontier = nextFrontier;
  }

  const cycleRemainder = remainingCards.filter(
    (card) => !scheduled.has(card.code),
  );
  const hasCycle = cycleRemainder.length > 0;
  if (hasCycle) {
    waves.push({
      waveNumber,
      label: `Wave ${String(waveNumber)}`,
      cards: cycleRemainder,
    });
  }

  return {
    doneCards,
    waves,
    longestChainWaves: waves.length,
    linkedGroups,
    hasCycle,
  };
}

interface AgentAccumulator {
  agentName: string;
  agentRole: string;
  modelLabel: string;
  workCount: number;
  answersCount: number;
  inputTokens: number;
  outputTokens: number;
  cachedTokens: number;
  durationMs: number;
  turnsCount: number;
  successfulTurnsCount: number;
  errorsCount: number;
  limitHits: number;
  incomplete: boolean;
}

export function computeSessionUsage(session: Session): SessionUsageSummary {
  let inputTokens = 0;
  let outputTokens = 0;
  let cachedTokens = 0;
  let sumTurnDurationMs = 0;

  let earliestStartMs: number | null = null;
  let latestEndMs: number | null = null;

  const agentOrder: string[] = [];
  const agentMap = new Map<string, AgentAccumulator>();

  function ensureAgent(
    name: string,
    role: string = 'Agent',
    modelLabel: string = 'unknown',
  ): AgentAccumulator {
    const existing = agentMap.get(name);
    if (existing !== undefined) {
      if (existing.agentRole === 'Agent' && role !== 'Agent') {
        existing.agentRole = role;
      }
      if (existing.modelLabel === 'unknown' && modelLabel !== 'unknown') {
        existing.modelLabel = modelLabel;
      }
      return existing;
    }
    const created: AgentAccumulator = {
      agentName: name,
      agentRole: role,
      modelLabel,
      workCount: 0,
      answersCount: 0,
      inputTokens: 0,
      outputTokens: 0,
      cachedTokens: 0,
      durationMs: 0,
      turnsCount: 0,
      successfulTurnsCount: 0,
      errorsCount: 0,
      limitHits: 0,
      incomplete: false,
    };
    agentOrder.push(name);
    agentMap.set(name, created);
    return created;
  }

  for (const turn of session.turns) {
    sumTurnDurationMs += turn.duration_ms;
    if (
      turn.started_at_utc_ms !== null &&
      turn.started_at_utc_ms !== undefined
    ) {
      earliestStartMs =
        earliestStartMs === null
          ? turn.started_at_utc_ms
          : Math.min(earliestStartMs, turn.started_at_utc_ms);
    }
    if (turn.ended_at_utc_ms !== null && turn.ended_at_utc_ms !== undefined) {
      latestEndMs =
        latestEndMs === null
          ? turn.ended_at_utc_ms
          : Math.max(latestEndMs, turn.ended_at_utc_ms);
    }

    if (turn.agents.length === 0) {
      inputTokens += turn.tokens.input_tokens;
      outputTokens += turn.tokens.output_tokens;
    }

    for (const exec of turn.agents) {
      inputTokens += exec.tokens.input_tokens;
      outputTokens += exec.tokens.output_tokens;
      cachedTokens += exec.cached_tokens;

      const acc = ensureAgent(
        exec.agent_name,
        exec.agent_role,
        exec.model_label,
      );
      acc.inputTokens += exec.tokens.input_tokens;
      acc.outputTokens += exec.tokens.output_tokens;
      acc.cachedTokens += exec.cached_tokens;
      acc.durationMs += exec.duration_ms;
      acc.turnsCount += 1;
      if (exec.status === 'Done' || exec.status === 'Skipped') {
        acc.successfulTurnsCount += 1;
      }
      if (exec.status === 'Failed') {
        acc.errorsCount += 1;
      }
      if (exec.incomplete_metrics) {
        acc.incomplete = true;
      }
      if (
        exec.note !== null &&
        exec.note !== undefined &&
        /quota|limit|429|fallback/i.test(exec.note)
      ) {
        acc.limitHits += 1;
      }
      acc.answersCount += exec.consult_targets.length;
    }
  }

  for (const span of session.timeline) {
    earliestStartMs =
      earliestStartMs === null
        ? span.start_utc_ms
        : Math.min(earliestStartMs, span.start_utc_ms);
    latestEndMs =
      latestEndMs === null
        ? span.end_utc_ms
        : Math.max(latestEndMs, span.end_utc_ms);

    const acc = ensureAgent(span.agent_name);
    switch (span.kind) {
      case 'Work':
      case 'CodeNode':
        acc.workCount += 1;
        break;
      case 'QuestionAnswer':
        acc.answersCount += 1;
        break;
      case 'Retry':
      case 'FallbackModel':
        acc.limitHits += 1;
        break;
      case 'Stuck':
        acc.errorsCount += 1;
        break;
      case 'GateWait':
        break;
      default: {
        const unreachable: never = span.kind;
        return unreachable;
      }
    }
  }

  const spanWindowMs =
    earliestStartMs !== null && latestEndMs !== null && latestEndMs > earliestStartMs
      ? latestEndMs - earliestStartMs
      : 0;
  const wallTimeMs = Math.max(sumTurnDurationMs, spanWindowMs);

  let cardsDone = 0;
  let passedQaAtOnce = 0;
  let passedOnRetry = 0;
  let notPassed = 0;
  let cardsSentBack = 0;

  for (const card of session.cards) {
    if (card.sent_back_count > 0) {
      cardsSentBack += 1;
    }
    if (card.column === 'Done') {
      cardsDone += 1;
      if (card.passed_qa_first_try) {
        passedQaAtOnce += 1;
      } else {
        passedOnRetry += 1;
      }
    } else {
      notPassed += 1;
    }
  }

  const incompleteAgentNames: string[] = [];
  const agents: AgentUsageRow[] = agentOrder.map((name) => {
    const acc = agentMap.get(name);
    if (acc === undefined) {
      throw new Error(`Missing accumulator for ${name}`);
    }
    if (acc.incomplete) {
      incompleteAgentNames.push(acc.agentName);
    }
    const workCount =
      acc.workCount > 0 ? acc.workCount : acc.turnsCount;
    const validOutputPercent =
      acc.turnsCount > 0
        ? Math.round((acc.successfulTurnsCount / acc.turnsCount) * 100)
        : 100;
    return {
      agentName: acc.agentName,
      agentRole: acc.agentRole,
      modelLabel: acc.modelLabel,
      workCount,
      answersCount: acc.answersCount,
      inputTokens: acc.inputTokens,
      outputTokens: acc.outputTokens,
      cachedTokens: acc.cachedTokens,
      durationMs: acc.durationMs,
      avgDurationMs:
        acc.turnsCount > 0 ? Math.round(acc.durationMs / acc.turnsCount) : 0,
      turnsCount: acc.turnsCount,
      validOutputPercent,
      errorsCount: acc.errorsCount,
      limitHits: acc.limitHits,
      billedUsd: 0,
      apiEquivalentUsd: computeApiEquivalentUsd(
        acc.inputTokens,
        acc.outputTokens,
      ),
      incomplete: acc.incomplete,
    };
  });

  return {
    inputTokens,
    outputTokens,
    cachedTokens,
    wallTimeMs,
    cardsDone,
    cardsTotal: session.cards.length,
    passedQaAtOnce,
    passedOnRetry,
    notPassed,
    cardsSentBack,
    billedUsd: 0,
    apiEquivalentUsd: computeApiEquivalentUsd(inputTokens, outputTokens),
    incompleteAgentNames,
    agents,
  };
}

export function computeReplaySnapshot(
  session: Session,
  progressRatio: number,
): ReplaySnapshot {
  const clampedProgress = Number.isFinite(progressRatio)
    ? Math.min(1, Math.max(0, progressRatio))
    : 0;

  let sessionStartMs = session.created_at_utc_ms;
  let sessionEndMs = Math.max(sessionStartMs, session.updated_at_utc_ms);

  for (const turn of session.turns) {
    if (
      turn.started_at_utc_ms !== null &&
      turn.started_at_utc_ms !== undefined
    ) {
      sessionStartMs = Math.min(sessionStartMs, turn.started_at_utc_ms);
      sessionEndMs = Math.max(sessionEndMs, turn.started_at_utc_ms);
    }
    if (turn.ended_at_utc_ms !== null && turn.ended_at_utc_ms !== undefined) {
      sessionEndMs = Math.max(sessionEndMs, turn.ended_at_utc_ms);
    }
  }

  for (const span of session.timeline) {
    sessionStartMs = Math.min(sessionStartMs, span.start_utc_ms);
    sessionEndMs = Math.max(sessionEndMs, span.end_utc_ms);
  }

  const currentTimestampMs = Math.round(
    sessionStartMs + clampedProgress * Math.max(0, sessionEndMs - sessionStartMs),
  );

  const turns: ReplayTurnStatus[] = session.turns.map((turn) => {
    const startedAt = turn.started_at_utc_ms;
    if (
      turn.status === 'Pending' ||
      startedAt === null ||
      startedAt === undefined
    ) {
      return { turn, state: 'pending' };
    }
    if (startedAt > currentTimestampMs) {
      return { turn, state: 'pending' };
    }
    const endedAt = turn.ended_at_utc_ms;
    const isTerminalStatus =
      turn.status === 'Done' ||
      turn.status === 'Skipped' ||
      turn.status === 'Failed';
    if (
      isTerminalStatus &&
      endedAt !== null &&
      endedAt !== undefined &&
      endedAt <= currentTimestampMs
    ) {
      return { turn, state: 'done' };
    }
    return { turn, state: 'active' };
  });

  const activeSpans: SessionTimelineSpan[] = [];
  const completedSpans: SessionTimelineSpan[] = [];

  for (const span of session.timeline) {
    if (span.end_utc_ms <= currentTimestampMs) {
      completedSpans.push(span);
    } else if (
      span.start_utc_ms <= currentTimestampMs &&
      currentTimestampMs < span.end_utc_ms
    ) {
      activeSpans.push(span);
    }
  }

  const knownAgentNames: string[] = [];
  const seenAgents = new Set<string>();
  for (const span of session.timeline) {
    if (!seenAgents.has(span.agent_name)) {
      seenAgents.add(span.agent_name);
      knownAgentNames.push(span.agent_name);
    }
  }
  for (const turn of session.turns) {
    for (const exec of turn.agents) {
      if (!seenAgents.has(exec.agent_name)) {
        seenAgents.add(exec.agent_name);
        knownAgentNames.push(exec.agent_name);
      }
    }
  }

  const agents: ReplayAgentStatus[] = knownAgentNames.map((agentName) => {
    const activeSpan = activeSpans.find(
      (span) => span.agent_name === agentName,
    );
    if (activeSpan !== undefined) {
      return {
        agentName,
        status: 'active',
        currentLabel: activeSpan.label,
      };
    }

    const agentCompletedSpans = completedSpans.filter(
      (span) => span.agent_name === agentName,
    );
    const lastCompleted =
      agentCompletedSpans[agentCompletedSpans.length - 1];
    if (lastCompleted !== undefined) {
      return {
        agentName,
        status: 'done',
        currentLabel: lastCompleted.label,
      };
    }

    const doneTurn = turns.find(
      (entry) =>
        entry.state === 'done' &&
        entry.turn.agents.some((exec) => exec.agent_name === agentName),
    );
    if (doneTurn !== undefined) {
      return {
        agentName,
        status: 'done',
        currentLabel: doneTurn.turn.title,
      };
    }

    return {
      agentName,
      status: 'idle',
      currentLabel: null,
    };
  });

  const completedCards = session.cards.filter(
    (card) =>
      card.column === 'Done' &&
      (clampedProgress >= 1 || card.updated_at_utc_ms <= currentTimestampMs),
  );

  return {
    clampedProgress,
    sessionStartMs,
    sessionEndMs,
    currentTimestampMs,
    turns,
    activeSpans,
    completedSpans,
    agents,
    completedCards,
    cardsDoneCount: completedCards.length,
  };
}

function makeExec(
  agentName: string,
  agentRole: string,
  modelLabel: string,
  status: TurnAgentExecution['status'],
  durationMs: number,
  inputTokens: number,
  outputTokens: number,
  cachedTokens: number,
  options: {
    readonly agentId?: string;
    readonly note?: string | null;
    readonly consultTargets?: readonly string[];
    readonly incompleteMetrics?: boolean;
  } = {},
): TurnAgentExecution {
  return {
    agent_id: options.agentId ?? null,
    agent_name: agentName,
    agent_role: agentRole,
    model_label: modelLabel,
    status,
    duration_ms: durationMs,
    tokens: { input_tokens: inputTokens, output_tokens: outputTokens },
    cached_tokens: cachedTokens,
    note: options.note ?? null,
    consult_targets: [...(options.consultTargets ?? [])],
    incomplete_metrics: options.incompleteMetrics ?? false,
  };
}

export function createStarterSessions(
  nowUtcMs: number = Date.now(),
): readonly Session[] {
  const t0 = nowUtcMs - 45 * 60_000;
  const min = 60_000;

  const session1Id: SessionId = 'ses_01JCALC_ROUND3';
  const session1ProjectId = 'prj_01JCALCULADORA';

  const calcCardSpecs: ReadonlyArray<{
    readonly code: string;
    readonly title: string;
    readonly group: string;
    readonly deps: readonly string[];
    readonly agent: string;
    readonly round: number;
    readonly column: SessionCard['column'];
    readonly firstTry: boolean;
    readonly sentBack: number;
    readonly offsetMin: number;
    readonly size: SessionCard['size'];
  }> = [
    { code: 'C-1', title: 'Tokenizer & lexer for math expressions', group: 'Core Engine', deps: [], agent: 'Backend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 8, size: 'S' },
    { code: 'C-2', title: 'Recursive-descent parser & AST nodes', group: 'Core Engine', deps: ['C-1'], agent: 'Backend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 10, size: 'M' },
    { code: 'C-3', title: 'Scientific evaluator (trig, log, pow)', group: 'Core Engine', deps: ['C-2'], agent: 'Backend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 12, size: 'M' },
    { code: 'C-4', title: 'Expression history & undo stack', group: 'Core Engine', deps: ['C-3'], agent: 'Backend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 14, size: 'S' },
    { code: 'C-5', title: 'Responsive calculator keypad grid', group: 'UI & Layout', deps: ['C-3'], agent: 'Frontend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 15, size: 'M' },
    { code: 'C-6', title: 'Keyboard shortcut bindings & focus ring', group: 'UI & Layout', deps: ['C-5'], agent: 'Frontend Dev', round: 1, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 17, size: 'S' },
    { code: 'C-7', title: 'Display readout & precision formatting', group: 'UI & Layout', deps: ['C-3', 'C-5'], agent: 'Frontend Dev', round: 1, column: 'Done', firstTry: false, sentBack: 1, offsetMin: 19, size: 'S' },
    { code: 'C-8', title: '2D function sampler y = f(x)', group: 'Plot Renderer', deps: ['C-3'], agent: 'Backend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 21, size: 'M' },
    { code: 'C-9', title: 'Canvas HiDPI coordinate grid & axes', group: 'Plot Renderer', deps: ['C-8'], agent: 'Frontend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 23, size: 'L' },
    { code: 'C-10', title: 'Adaptive discontinuity & asymptote guard', group: 'Plot Renderer', deps: ['C-8'], agent: 'Backend Dev', round: 2, column: 'Done', firstTry: false, sentBack: 1, offsetMin: 25, size: 'M' },
    { code: 'C-11', title: 'Pan & wheel zoom viewport transforms', group: 'Plot Renderer', deps: ['C-9'], agent: 'Frontend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 27, size: 'M' },
    { code: 'C-12', title: 'Multi-curve color legend & trace hover', group: 'Plot Renderer', deps: ['C-9', 'C-11'], agent: 'Frontend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 29, size: 'M' },
    { code: 'C-13', title: 'Polar & parametric equation toggle', group: 'Plot Renderer', deps: ['C-8', 'C-9'], agent: 'Backend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 30, size: 'M' },
    { code: 'C-14', title: 'Error banner & domain warnings', group: 'UI & Layout', deps: ['C-7', 'C-10'], agent: 'Frontend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 32, size: 'S' },
    { code: 'C-15', title: 'LocalStorage preset equations store', group: 'UI & Layout', deps: ['C-4'], agent: 'Frontend Dev', round: 2, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 33, size: 'S' },
    { code: 'C-16', title: 'PNG/SVG graph export utility', group: 'Plot Renderer', deps: ['C-12'], agent: 'Frontend Dev', round: 3, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 35, size: 'S' },
    { code: 'C-17', title: 'Unit tests for parser & trig edge cases', group: 'QA & Hardening', deps: ['C-10'], agent: 'QA', round: 3, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 37, size: 'M' },
    { code: 'C-18', title: 'Canvas plot interaction tests', group: 'QA & Hardening', deps: ['C-11', 'C-12'], agent: 'QA', round: 3, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 38, size: 'M' },
    { code: 'C-19', title: 'Accessibility contrast & ARIA labels', group: 'QA & Hardening', deps: ['C-6', 'C-14'], agent: 'Frontend Dev', round: 3, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 40, size: 'S' },
    { code: 'C-20', title: 'Verify dark-theme plot axis contrast & export gate', group: 'QA & Hardening', deps: ['C-16', 'C-19'], agent: 'QA', round: 3, column: 'HumanReview', firstTry: false, sentBack: 1, offsetMin: 43, size: 'M' },
    { code: 'C-21', title: 'Bundle release build & changelog notes', group: 'QA & Hardening', deps: ['C-17', 'C-18'], agent: 'Orchestrator', round: 3, column: 'Done', firstTry: true, sentBack: 0, offsetMin: 41, size: 'S' },
  ];

  const calcCards: SessionCard[] = calcCardSpecs.map((spec, idx) => ({
    id: `crd_calc_${String(idx + 1)}`,
    session_id: session1Id,
    code: spec.code,
    title: spec.title,
    brief: `${spec.title} for the calculadora web application.`,
    column: spec.column,
    group_name: spec.group,
    tags: [spec.group.toLowerCase().replace(/[^a-z0-9]+/g, '-')],
    depends_on_codes: [...spec.deps],
    assigned_agent_name: spec.agent,
    author_name: 'PM',
    round: spec.round,
    iteration: spec.sentBack + 1,
    max_iterations: 3,
    size: spec.size,
    branch_name: `feat/calc-${spec.code.toLowerCase()}`,
    commits_count: spec.column === 'Done' ? 2 : 1,
    passed_qa_first_try: spec.firstTry,
    sent_back_count: spec.sentBack,
    total_tokens: 4_200 + idx * 350,
    updated_at_utc_ms: t0 + spec.offsetMin * min,
  }));

  const calcTurns: SessionTurn[] = [
    {
      id: 'trn_calc_1',
      session_id: session1Id,
      order_index: 0,
      round: 0,
      title: '1 Spec',
      requires: 'Project workspace brief',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Text',
        description: 'Structured specification for calculator & plot engine',
      },
      human_gate: false,
      loop_label: null,
      status: 'Done',
      started_at_utc_ms: t0,
      ended_at_utc_ms: t0 + 3 * min,
      duration_ms: 3 * min,
      tokens: { input_tokens: 18_400, output_tokens: 4_100 },
      agents: [
        makeExec('PM', 'Product', 'claude-sonnet-4-6', 'Done', 2 * min, 10_200, 2_400, 3_500, {
          agentId: 'agt_starter_pm',
          consultTargets: ['Architect'],
        }),
        makeExec('Architect', 'Dev', 'claude-opus-4-6', 'Done', 1 * min, 8_200, 1_700, 2_100, {
          agentId: 'agt_starter_architect',
        }),
      ],
      outputs: [
        {
          id: 'out_calc_spec',
          label: 'Calculator & Plot Spec',
          kind: 'Text',
          summary: 'Defined scientific math parser, 2D canvas plotter, and keyboard layout.',
          card_code: null,
          branch_or_path: 'docs/calculator-spec.md',
          status_badge: 'Ready',
          asset_hash: null,
          created_at_utc_ms: t0 + 3 * min,
        },
      ],
      conversation: [
        {
          id: 'conv_calc_1',
          speaker: 'PM',
          role: 'Product',
          text: 'Captured calculator core, scientific functions, and 2D plotting requirements.',
          timestamp_utc_ms: t0 + 2 * min,
        },
      ],
      activity: [
        {
          id: 'act_calc_1',
          text: 'PM drafted calculator & graphics plot specification',
          timestamp_utc_ms: t0 + 3 * min,
        },
      ],
    },
    {
      id: 'trn_calc_2',
      session_id: session1Id,
      order_index: 1,
      round: 0,
      title: '2 Planning',
      requires: '1 Spec',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Data',
        description: 'Dependency-ordered card breakdown (19 initial cards)',
      },
      human_gate: false,
      loop_label: null,
      status: 'Done',
      started_at_utc_ms: t0 + 3 * min,
      ended_at_utc_ms: t0 + 7 * min,
      duration_ms: 4 * min,
      tokens: { input_tokens: 24_000, output_tokens: 6_800 },
      agents: [
        makeExec('Architect', 'Dev', 'claude-opus-4-6', 'Done', 4 * min, 24_000, 6_800, 5_400, {
          agentId: 'agt_starter_architect',
          consultTargets: ['Backend Dev', 'Frontend Dev'],
        }),
      ],
      outputs: [
        {
          id: 'out_calc_plan',
          label: '19 cards created (C-1..C-19)',
          kind: 'Data',
          summary: 'Decomposed Core Engine, Plot Renderer, UI & Layout, and QA waves.',
          card_code: null,
          branch_or_path: null,
          status_badge: '19 cards',
          asset_hash: null,
          created_at_utc_ms: t0 + 7 * min,
        },
      ],
      conversation: [],
      activity: [
        {
          id: 'act_calc_2',
          text: 'Architect decomposed 19 initial cards across 4 feature groups',
          timestamp_utc_ms: t0 + 7 * min,
        },
      ],
    },
    {
      id: 'trn_calc_r1',
      session_id: session1Id,
      order_index: 2,
      round: 1,
      title: 'R1 Core Engine & Keypad',
      requires: '2 Planning',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Code',
        description: 'Expression parser and keypad foundation',
      },
      human_gate: false,
      loop_label: 'dev-loop',
      status: 'Done',
      started_at_utc_ms: t0 + 7 * min,
      ended_at_utc_ms: t0 + 20 * min,
      duration_ms: 13 * min,
      tokens: { input_tokens: 41_500, output_tokens: 14_200 },
      agents: [
        makeExec('Backend Dev', 'Dev', 'gpt-5.4', 'Done', 7 * min, 22_500, 7_800, 6_000, {
          agentId: 'agt_starter_backend',
        }),
        makeExec('Frontend Dev', 'Dev', 'claude-sonnet-4-6', 'Done', 6 * min, 19_000, 6_400, 4_200, {
          agentId: 'agt_starter_frontend',
        }),
      ],
      outputs: [
        {
          id: 'out_calc_r1',
          label: 'Round 1 commits (C-1..C-7)',
          kind: 'Code',
          summary: 'Delivered tokenizer, AST evaluator, and responsive keypad.',
          card_code: 'C-7',
          branch_or_path: 'feat/calc-r1',
          status_badge: 'Merged',
          asset_hash: null,
          created_at_utc_ms: t0 + 20 * min,
        },
      ],
      conversation: [],
      activity: [
        {
          id: 'act_calc_r1',
          text: 'Round 1 delivered C-1 through C-7 and integrated into feat/calc-r1',
          timestamp_utc_ms: t0 + 20 * min,
        },
      ],
    },
    {
      id: 'trn_calc_r2',
      session_id: session1Id,
      order_index: 3,
      round: 2,
      title: 'R2 Graphics Plotter',
      requires: 'R1 Core Engine & Keypad',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Code',
        description: '2D canvas plotter, pan/zoom, and trace inspector',
      },
      human_gate: false,
      loop_label: 'dev-loop',
      status: 'Done',
      started_at_utc_ms: t0 + 20 * min,
      ended_at_utc_ms: t0 + 34 * min,
      duration_ms: 14 * min,
      tokens: { input_tokens: 52_000, output_tokens: 18_900 },
      agents: [
        makeExec('Backend Dev', 'Dev', 'gpt-5.4', 'Done', 6 * min, 24_000, 8_400, 5_100, {
          agentId: 'agt_starter_backend',
        }),
        makeExec('Frontend Dev', 'Dev', 'claude-sonnet-4-6', 'Done', 8 * min, 28_000, 10_500, 7_300, {
          agentId: 'agt_starter_frontend',
        }),
      ],
      outputs: [
        {
          id: 'out_calc_r2',
          label: 'Round 2 commits (C-8..C-15)',
          kind: 'Code',
          summary: 'Delivered 2D plotter, HiDPI grid, pan/zoom, and multi-curve legend.',
          card_code: 'C-15',
          branch_or_path: 'feat/calc-r2',
          status_badge: 'Merged',
          asset_hash: null,
          created_at_utc_ms: t0 + 34 * min,
        },
      ],
      conversation: [],
      activity: [
        {
          id: 'act_calc_r2',
          text: 'Round 2 completed 2D graphics plotter & pan/zoom controls (C-8..C-15)',
          timestamp_utc_ms: t0 + 34 * min,
        },
      ],
    },
    {
      id: 'trn_calc_3',
      session_id: session1Id,
      order_index: 4,
      round: 3,
      title: '3 Implementation',
      requires: 'R2 Graphics Plotter',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Code',
        description: 'Round 3 export, QA hardening, and release packaging',
      },
      human_gate: false,
      loop_label: 'dev-loop',
      status: 'Done',
      started_at_utc_ms: t0 + 34 * min,
      ended_at_utc_ms: t0 + 42 * min,
      duration_ms: 8 * min,
      tokens: { input_tokens: 36_400, output_tokens: 11_600 },
      agents: [
        makeExec('Backend Dev', 'Dev', 'gpt-5.4', 'Done', 2.5 * min, 11_200, 3_800, 2_400, {
          agentId: 'agt_starter_backend',
        }),
        makeExec('Frontend Dev', 'Dev', 'claude-sonnet-4-6', 'Done', 3 * min, 14_600, 4_900, 3_100, {
          agentId: 'agt_starter_frontend',
        }),
        makeExec('QA', 'Qa', 'claude-sonnet-4-6', 'Done', 2.5 * min, 10_600, 2_900, 1_800, {
          agentId: 'agt_starter_qa',
          incompleteMetrics: true,
        }),
      ],
      outputs: [
        {
          id: 'out_calc_3',
          label: 'Round 3 implementation & test suite',
          kind: 'Code',
          summary: 'Completed C-16..C-19 & C-21; queued C-20 for human visual review.',
          card_code: 'C-20',
          branch_or_path: 'feat/calc-r3',
          status_badge: '20/21 Done',
          asset_hash: null,
          created_at_utc_ms: t0 + 42 * min,
        },
      ],
      conversation: [],
      activity: [
        {
          id: 'act_calc_3',
          text: 'Backend Dev, Frontend Dev, and QA completed Round 3 implementation (C-16..C-21)',
          timestamp_utc_ms: t0 + 42 * min,
        },
      ],
    },
    {
      id: 'trn_calc_4',
      session_id: session1Id,
      order_index: 5,
      round: 3,
      title: '4 Review',
      requires: '3 Implementation',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Verdict',
        description: 'Human review gate on dark-theme plot contrast (C-20)',
      },
      human_gate: true,
      loop_label: null,
      status: 'WaitingForYou',
      started_at_utc_ms: t0 + 42 * min,
      ended_at_utc_ms: null,
      duration_ms: 3 * min,
      tokens: { input_tokens: 4_200, output_tokens: 950 },
      agents: [
        makeExec('QA', 'Qa', 'claude-sonnet-4-6', 'WaitingForYou', 3 * min, 4_200, 950, 600, {
          agentId: 'agt_starter_qa',
          note: 'Awaiting human sign-off on C-20 plot contrast export',
        }),
      ],
      outputs: [],
      conversation: [
        {
          id: 'conv_calc_4',
          speaker: 'QA',
          role: 'Qa',
          text: 'Should C-20 keep subtle #6B7280 gridlines or brighten to #94A3B8 for PNG export?',
          timestamp_utc_ms: t0 + 43 * min,
        },
      ],
      activity: [
        {
          id: 'act_calc_4',
          text: '4 Review paused at human gate for card C-20',
          timestamp_utc_ms: t0 + 43 * min,
        },
      ],
    },
    {
      id: 'trn_calc_5',
      session_id: session1Id,
      order_index: 6,
      round: 3,
      title: '5 Integration',
      requires: '4 Review',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Code',
        description: 'Merge Round 3 branch and tag calculadora v1.0',
      },
      human_gate: false,
      loop_label: 'dev-loop',
      status: 'Pending',
      started_at_utc_ms: null,
      ended_at_utc_ms: null,
      duration_ms: 0,
      tokens: { input_tokens: 0, output_tokens: 0 },
      agents: [
        makeExec('Orchestrator', 'Dev', 'claude-opus-4-6', 'Pending', 0, 0, 0, 0),
      ],
      outputs: [],
      conversation: [],
      activity: [],
    },
  ];

  const calcTimeline: SessionTimelineSpan[] = [
    { id: 'spn_1', agent_name: 'PM', turn_id: 'trn_calc_1', card_code: null, kind: 'Work', label: 'Draft specification', start_utc_ms: t0, end_utc_ms: t0 + 2 * min },
    { id: 'spn_2', agent_name: 'Architect', turn_id: 'trn_calc_1', card_code: null, kind: 'QuestionAnswer', label: 'Review math parser scope', start_utc_ms: t0 + 2 * min, end_utc_ms: t0 + 3 * min },
    { id: 'spn_3', agent_name: 'Architect', turn_id: 'trn_calc_2', card_code: null, kind: 'Work', label: 'Decompose 19 cards', start_utc_ms: t0 + 3 * min, end_utc_ms: t0 + 7 * min },
    { id: 'spn_4', agent_name: 'Backend Dev', turn_id: 'trn_calc_r1', card_code: 'C-1', kind: 'Work', label: 'Lexer, parser & evaluator (C-1..C-4)', start_utc_ms: t0 + 7 * min, end_utc_ms: t0 + 14 * min },
    { id: 'spn_5', agent_name: 'Frontend Dev', turn_id: 'trn_calc_r1', card_code: 'C-5', kind: 'Work', label: 'Keypad & display (C-5..C-7)', start_utc_ms: t0 + 13 * min, end_utc_ms: t0 + 18 * min },
    { id: 'spn_6', agent_name: 'Frontend Dev', turn_id: 'trn_calc_r1', card_code: 'C-7', kind: 'Retry', label: 'Retry precision formatting (C-7)', start_utc_ms: t0 + 18 * min, end_utc_ms: t0 + 20 * min },
    { id: 'spn_7', agent_name: 'Backend Dev', turn_id: 'trn_calc_r2', card_code: 'C-8', kind: 'Work', label: 'Sampler & asymptote guard (C-8..C-10)', start_utc_ms: t0 + 20 * min, end_utc_ms: t0 + 26 * min },
    { id: 'spn_8', agent_name: 'Frontend Dev', turn_id: 'trn_calc_r2', card_code: 'C-9', kind: 'Work', label: 'HiDPI plot canvas & pan/zoom (C-9..C-12)', start_utc_ms: t0 + 22 * min, end_utc_ms: t0 + 32 * min },
    { id: 'spn_9', agent_name: 'QA', turn_id: 'trn_calc_3', card_code: 'C-17', kind: 'CodeNode', label: 'Run parser & canvas test suite', start_utc_ms: t0 + 34 * min, end_utc_ms: t0 + 39 * min },
    { id: 'spn_10', agent_name: 'Orchestrator', turn_id: 'trn_calc_3', card_code: 'C-21', kind: 'Work', label: 'Package Round 3 candidate', start_utc_ms: t0 + 39 * min, end_utc_ms: t0 + 42 * min },
    { id: 'spn_11', agent_name: 'QA', turn_id: 'trn_calc_4', card_code: 'C-20', kind: 'GateWait', label: 'Waiting human review on C-20', start_utc_ms: t0 + 42 * min, end_utc_ms: t0 + 45 * min },
  ];

  const calcAssets: SessionAssetRecord[] = [
    {
      id: 'ast_calc_spec',
      filename: 'calculator-spec.md',
      kind: 'Text',
      mime: 'text/markdown',
      size_bytes: 6_420,
      turn_id: 'trn_calc_1',
      producer_agent: 'PM',
      blake3_hash: 'blake3_calc_spec_01',
      preview_url_or_path: 'docs/calculator-spec.md',
      created_at_utc_ms: t0 + 3 * min,
    },
    {
      id: 'ast_calc_plot',
      filename: 'sinx-plot-preview.png',
      kind: 'Image',
      mime: 'image/png',
      size_bytes: 84_320,
      turn_id: 'trn_calc_3',
      producer_agent: 'Frontend Dev',
      blake3_hash: 'blake3_calc_plot_02',
      preview_url_or_path: 'artifacts/sinx-plot-preview.png',
      created_at_utc_ms: t0 + 40 * min,
    },
    {
      id: 'ast_calc_qa_log',
      filename: 'vitest-round3.log',
      kind: 'Log',
      mime: 'text/plain',
      size_bytes: 12_890,
      turn_id: 'trn_calc_3',
      producer_agent: 'QA',
      blake3_hash: 'blake3_calc_log_03',
      preview_url_or_path: 'logs/vitest-round3.log',
      created_at_utc_ms: t0 + 41 * min,
    },
  ];

  const session1: Session = {
    id: session1Id,
    project_id: session1ProjectId,
    project_name: 'calculadora',
    title: 'create a simple web calculator with graphics plot feature',
    brief:
      'Build a scientific web calculator with an interactive 2D function plot canvas, pan/zoom controls, and PNG/SVG export.',
    status: 'NeedsYou',
    yolo_enabled: false,
    delivered_round: 2,
    current_round: 3,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: 'trn_calc_4',
    linked_run_id: 'run_01JCALC_03',
    turns: calcTurns,
    cards: calcCards,
    timeline: calcTimeline,
    assets: calcAssets,
    created_at_utc_ms: t0,
    updated_at_utc_ms: nowUtcMs,
  };

  // Session 2: Personalized turns demonstrating None / Optional / Required outputs
  const s2Start = nowUtcMs - 2 * 60 * 60_000;
  const session2Id: SessionId = 'ses_01JPERSONALIZED_TURNS';

  const session2Turns: SessionTurn[] = [
    {
      id: 'trn_pers_1',
      session_id: session2Id,
      order_index: 0,
      round: 1,
      title: 'Workspace Discovery',
      requires: 'Project folders',
      output_spec: {
        requirement: 'None',
        expected_kind: null,
        description: 'Inspect repository structure silently without emitting files',
      },
      human_gate: false,
      loop_label: null,
      status: 'Done',
      started_at_utc_ms: s2Start,
      ended_at_utc_ms: s2Start + 4 * min,
      duration_ms: 4 * min,
      tokens: { input_tokens: 9_600, output_tokens: 1_100 },
      agents: [
        makeExec('Architect', 'Dev', 'claude-opus-4-6', 'Done', 4 * min, 9_600, 1_100, 2_000, {
          agentId: 'agt_starter_architect',
        }),
      ],
      outputs: [],
      conversation: [],
      activity: [
        {
          id: 'act_pers_1',
          text: 'Architect finished Workspace Discovery (no output required)',
          timestamp_utc_ms: s2Start + 4 * min,
        },
      ],
    },
    {
      id: 'trn_pers_2',
      session_id: session2Id,
      order_index: 1,
      round: 1,
      title: 'Generate UI Concepts',
      requires: 'Workspace Discovery',
      output_spec: {
        requirement: 'Optional',
        expected_kind: 'Asset',
        description: 'Optional visual concept renders or 3D viewport prop',
      },
      human_gate: false,
      loop_label: null,
      status: 'Done',
      started_at_utc_ms: s2Start + 5 * min,
      ended_at_utc_ms: s2Start + 11 * min,
      duration_ms: 6 * min,
      tokens: { input_tokens: 14_200, output_tokens: 3_400 },
      agents: [
        makeExec('Concept Artist', 'Artist', 'claude-sonnet-4-6', 'Done', 6 * min, 14_200, 3_400, 1_500, {
          agentId: 'agt_starter_artist',
        }),
      ],
      outputs: [
        {
          id: 'out_pers_img',
          label: 'Sober Shell Concept',
          kind: 'Asset',
          summary: 'High-contrast slate theme concept mockup.',
          card_code: null,
          branch_or_path: 'assets/sober-shell-concept.png',
          status_badge: 'Image',
          asset_hash: 'blake3_concept_img_01',
          created_at_utc_ms: s2Start + 10 * min,
        },
        {
          id: 'out_pers_glb',
          label: 'Viewport Widget Mesh',
          kind: 'Asset',
          summary: 'Low-poly interactive 3D gizmo asset.',
          card_code: null,
          branch_or_path: 'assets/viewport-gizmo.glb',
          status_badge: 'Model3d',
          asset_hash: 'blake3_concept_glb_02',
          created_at_utc_ms: s2Start + 11 * min,
        },
      ],
      conversation: [],
      activity: [
        {
          id: 'act_pers_2',
          text: 'Concept Artist optionally produced 2 visual assets (PNG + GLB)',
          timestamp_utc_ms: s2Start + 11 * min,
        },
      ],
    },
    {
      id: 'trn_pers_3',
      session_id: session2Id,
      order_index: 2,
      round: 1,
      title: 'Architecture Check',
      requires: 'Generate UI Concepts',
      output_spec: {
        requirement: 'Required',
        expected_kind: 'Verdict',
        description: 'Required architecture review verdict before handoff',
      },
      human_gate: false,
      loop_label: null,
      status: 'Pending',
      started_at_utc_ms: null,
      ended_at_utc_ms: null,
      duration_ms: 0,
      tokens: { input_tokens: 0, output_tokens: 0 },
      agents: [
        makeExec('Architect', 'Dev', 'claude-opus-4-6', 'Pending', 0, 0, 0, 0, {
          agentId: 'agt_starter_architect',
        }),
      ],
      outputs: [],
      conversation: [],
      activity: [],
    },
  ];

  const session2Assets: SessionAssetRecord[] = [
    {
      id: 'ast_pers_img',
      filename: 'sober-shell-concept.png',
      kind: 'Image',
      mime: 'image/png',
      size_bytes: 142_000,
      turn_id: 'trn_pers_2',
      producer_agent: 'Concept Artist',
      blake3_hash: 'blake3_concept_img_01',
      preview_url_or_path: 'assets/sober-shell-concept.png',
      created_at_utc_ms: s2Start + 10 * min,
    },
    {
      id: 'ast_pers_glb',
      filename: 'viewport-gizmo.glb',
      kind: 'Model3d',
      mime: 'model/gltf-binary',
      size_bytes: 318_400,
      turn_id: 'trn_pers_2',
      producer_agent: 'Concept Artist',
      blake3_hash: 'blake3_concept_glb_02',
      preview_url_or_path: 'assets/viewport-gizmo.glb',
      created_at_utc_ms: s2Start + 11 * min,
    },
  ];

  const session2: Session = {
    id: session2Id,
    project_id: 'prj_01JPROMETHEON',
    project_name: 'Prometheon',
    title: 'design sober asset pipeline & personalized turns',
    brief:
      'Prototype a resumable custom turn sequence supporting None, Optional, and Required output policies.',
    status: 'Paused',
    yolo_enabled: true,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterFinalTurn',
    commit_author_mode: 'UseGitConfig',
    active_turn_id: 'trn_pers_3',
    linked_run_id: null,
    turns: session2Turns,
    cards: [],
    timeline: [
      {
        id: 'spn_pers_1',
        agent_name: 'Architect',
        turn_id: 'trn_pers_1',
        card_code: null,
        kind: 'Work',
        label: 'Workspace Discovery',
        start_utc_ms: s2Start,
        end_utc_ms: s2Start + 4 * min,
      },
      {
        id: 'spn_pers_2',
        agent_name: 'Concept Artist',
        turn_id: 'trn_pers_2',
        card_code: null,
        kind: 'Work',
        label: 'Generate UI Concepts',
        start_utc_ms: s2Start + 5 * min,
        end_utc_ms: s2Start + 11 * min,
      },
    ],
    assets: session2Assets,
    created_at_utc_ms: s2Start,
    updated_at_utc_ms: nowUtcMs - 10 * min,
  };

  return [session1, session2];
}

interface StarterAgentSpec {
  readonly id: string;
  readonly name: string;
  readonly role: string;
  readonly category: AgentCategory;
  readonly provider: CliProviderId;
  readonly model: string;
  readonly glyph: string;
  readonly color: string;
  readonly quotaPercent: number;
  readonly backingKind: AgentBackingKind;
  readonly outputContract: OutputContract;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly capabilities: readonly string[];
  readonly tools: {
    readonly read: boolean;
    readonly edit: boolean;
    readonly shell: boolean;
    readonly web: boolean;
  };
}

export function createStarterAgents(
  nowUtcMs: number = Date.now(),
): readonly AgentProfile[] {
  const specs: readonly StarterAgentSpec[] = [
    {
      id: 'agt_cli_antigravity',
      name: 'Antigravity',
      role: 'CLI Harness',
      category: 'Cli',
      provider: 'Antigravity',
      model: 'gemini-4-carbon',
      glyph: 'AG',
      color: '#64748B',
      quotaPercent: 24,
      backingKind: 'CliHarnessClass',
      outputContract: { kind: 'any' },
      systemPrompt: '',
      mainPrompt: '',
      capabilities: ['raw-cli', 'nano-banana'],
      tools: { read: true, edit: true, shell: true, web: true },
    },
    {
      id: 'agt_cli_claude',
      name: 'Claude Code',
      role: 'CLI Harness',
      category: 'Cli',
      provider: 'ClaudeCode',
      model: 'claude-opus-4-6',
      glyph: 'CC',
      color: '#D97706',
      quotaPercent: 42,
      backingKind: 'CliHarnessClass',
      outputContract: { kind: 'any' },
      systemPrompt: '',
      mainPrompt: '',
      capabilities: ['raw-cli', 'slash-commands', 'mcp', 'worktree-aware'],
      tools: { read: true, edit: true, shell: true, web: true },
    },
    {
      id: 'agt_cli_codex',
      name: 'Codex',
      role: 'CLI Harness',
      category: 'Cli',
      provider: 'Codex',
      model: 'gpt-5.4',
      glyph: 'CX',
      color: '#059669',
      quotaPercent: 31,
      backingKind: 'CliHarnessClass',
      outputContract: { kind: 'any' },
      systemPrompt: '',
      mainPrompt: '',
      capabilities: [
        'raw-cli',
        'slash-commands',
        'sandbox-exec',
        'worktree-aware',
      ],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_cli_pi',
      name: 'Pi',
      role: 'CLI Harness',
      category: 'Cli',
      provider: 'Pi',
      model: 'pi-default',
      glyph: 'PI',
      color: '#7C3AED',
      quotaPercent: 12,
      backingKind: 'CliHarnessClass',
      outputContract: { kind: 'any' },
      systemPrompt: '',
      mainPrompt: '',
      capabilities: ['raw-cli', 'slash-commands', 'minimal-agent'],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_cli_opencode',
      name: 'OpenCode',
      role: 'CLI Harness',
      category: 'Cli',
      provider: 'OpenCode',
      model: 'qwen3.5-4b-agentic-coder-v4-mlx',
      glyph: 'OC',
      color: '#2563EB',
      quotaPercent: 18,
      backingKind: 'CliHarnessClass',
      outputContract: { kind: 'any' },
      systemPrompt: '',
      mainPrompt: '',
      capabilities: [
        'raw-cli',
        'slash-commands',
        'local-models',
        'sessions',
      ],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_starter_backend',
      name: 'Backend Dev',
      role: 'Backend Engineer',
      category: 'Dev',
      provider: 'Codex',
      model: 'gpt-5.4',
      glyph: 'BD',
      color: '#0369A1',
      quotaPercent: 48,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'code',
        check_command: 'cargo test --workspace',
      },
      systemPrompt:
        'You are Backend Dev, a senior Rust and systems API engineer. Build pure, strictly typed domain modules, SQLite persistence, and axum handlers with zero unwrap() or unsafe code.',
      mainPrompt:
        'Implement {{brief}} in an isolated git worktree. Ensure {{requirement}} passes `cargo test --workspace` cleanly.',
      capabilities: ['sandbox-exec', 'worktree-aware'],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_starter_frontend',
      name: 'Frontend Dev',
      role: 'Frontend Engineer',
      category: 'Dev',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      glyph: 'FD',
      color: '#4F46E5',
      quotaPercent: 39,
      backingKind: 'ConfigFile',
      outputContract: { kind: 'code', check_command: 'pnpm test' },
      systemPrompt:
        'You are Frontend Dev, a React 19 + TypeScript 7 + Tailwind v4 UI engineer. Build minimalist, sober matte-carbon views (#0b0b0d / #121215 / border-zinc-800), prioritize plain user workflows over engine jargon, surface typed outputs clearly, and consume specta contracts with zero `any` or unsafe casts.',
      mainPrompt:
        'Implement UI changes for {{brief}} matching {{requirement}}. Verify typechecking and frontend tests pass.',
      capabilities: ['mcp', 'worktree-aware'],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_starter_systems',
      name: 'Systems Dev',
      role: 'Systems & Tooling Engineer',
      category: 'Dev',
      provider: 'Antigravity',
      model: 'gemini-4-neon',
      glyph: 'SD',
      color: '#0D9488',
      quotaPercent: 27,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'code',
        check_command: 'cargo clippy --workspace',
      },
      systemPrompt:
        'You are Systems Dev, responsible for host-native process management, git worktrees, CAS storage, and cross-platform CLI harness drivers.',
      mainPrompt:
        'Deliver systems and tooling work for {{brief}}. Keep process cleanup deterministic and pass `cargo clippy --workspace`.',
      capabilities: ['worktree-aware', 'subagents'],
      tools: { read: true, edit: true, shell: true, web: false },
    },
    {
      id: 'agt_starter_artist',
      name: 'Nano Banana Artist',
      role: 'Visual & Asset Artist',
      category: 'Artist',
      provider: 'Antigravity',
      model: 'gemini-4-carbon',
      glyph: 'NB',
      color: '#9333EA',
      quotaPercent: 19,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'asset',
        accepted_mimes: ['image/png', 'image/webp', 'model/gltf-binary'],
      },
      systemPrompt:
        "You are Nano Banana Artist. Leverage Antigravity's Nano Banana (`/nano-banana`) visual asset generation pipeline to produce high-craft PNG/WebP UI illustrations, textures, and `.glb` 3D assets aligned with project art direction.",
      mainPrompt:
        'Generate visual assets for {{brief}} using Nano Banana. Emit valid PNG, WebP, or GLB files satisfying {{requirement}}.',
      capabilities: ['nano-banana'],
      tools: { read: true, edit: true, shell: false, web: true },
    },
    {
      id: 'agt_starter_pm',
      name: 'PM',
      role: 'Product Manager',
      category: 'Product',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      glyph: 'PM',
      color: '#B45309',
      quotaPercent: 22,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'cards',
        placeholder_note: 'Kanban board cards output (placeholder)',
      },
      systemPrompt:
        'You are PM, a pragmatic product manager. Keep UX minimalist and user-centric without internal engine jargon, and decompose briefs into dependency-ordered Kanban board cards for parallel worktree execution.',
      mainPrompt:
        'Break down {{brief}} into dependency-ordered Kanban cards for the implementation team. Satisfy {{requirement}}.',
      capabilities: ['slash-commands', 'mcp'],
      tools: { read: true, edit: false, shell: false, web: true },
    },
    {
      id: 'agt_starter_qa',
      name: 'QA',
      role: 'Quality Assurance',
      category: 'Qa',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      glyph: 'QA',
      color: '#BE123C',
      quotaPercent: 54,
      backingKind: 'ConfigFile',
      outputContract: { kind: 'verdict' },
      systemPrompt:
        'You are QA, an adversarial quality assurance engineer. Run builds, linters, and test suites, verify edge cases, and emit a deterministic pass/fail verdict for loop controllers.',
      mainPrompt:
        'Verify implementation against {{requirement}} for {{brief}}. Report pass/fail verdict JSON (`tests_passed`) with concrete failure evidence if not passed.',
      capabilities: ['slash-commands', 'worktree-aware'],
      tools: { read: true, edit: false, shell: true, web: false },
    },
    {
      id: 'agt_starter_architect',
      name: 'Architect',
      role: 'System Architect',
      category: 'Dev',
      provider: 'ClaudeCode',
      model: 'claude-opus-4-6',
      glyph: 'AR',
      color: '#0F766E',
      quotaPercent: 36,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'text',
        expected_files: ['docs/architecture.md'],
      },
      systemPrompt:
        'You are Architect, the lead system designer. Define shared trait/specta contracts first before parallel worktrees branch, partition non-overlapping module slices, and pause new waves if subscription quota reaches 95%.',
      mainPrompt:
        'Author the architecture specification for {{brief}} in `docs/architecture.md`, addressing {{requirement}}.',
      capabilities: ['mcp', 'worktree-aware'],
      tools: { read: true, edit: true, shell: false, web: false },
    },
    {
      id: 'agt_starter_researcher',
      name: 'Deep Researcher',
      role: 'Codebase & Domain Researcher',
      category: 'Research',
      provider: 'Antigravity',
      model: 'gemini-4-carbon',
      glyph: 'DR',
      color: '#1D4ED8',
      quotaPercent: 16,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'text',
        expected_files: ['docs/research.md'],
      },
      systemPrompt:
        'You are Deep Researcher. Survey existing codebase patterns, dependencies, constraints, and prior art thoroughly before recommending implementation paths.',
      mainPrompt:
        'Research {{brief}} across the repository and write verified findings to `docs/research.md` per {{requirement}}.',
      capabilities: ['subagents', 'worktree-aware'],
      tools: { read: true, edit: false, shell: false, web: true },
    },
    {
      id: 'agt_starter_writer',
      name: 'Technical Writer',
      role: 'Specs & Documentation Writer',
      category: 'Writer',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      glyph: 'TW',
      color: '#475569',
      quotaPercent: 21,
      backingKind: 'ConfigFile',
      outputContract: {
        kind: 'text',
        expected_files: ['docs/guide.md'],
      },
      systemPrompt:
        'You are Technical Writer. Synthesize specs, API contracts, verification outputs, and operator instructions into concise, accurate markdown documentation.',
      mainPrompt:
        'Produce clear operator and developer documentation for {{brief}} in `docs/guide.md` satisfying {{requirement}}.',
      capabilities: ['slash-commands'],
      tools: { read: true, edit: true, shell: false, web: false },
    },
  ];

  return specs.map((spec) => {
    const harness = getHarnessClass(spec.provider);
    const isRawCli = spec.backingKind === 'CliHarnessClass';
    return {
      id: spec.id,
      project_id: null,
      name: spec.name,
      role: spec.role,
      avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness',
        provider: spec.provider,
        model: spec.model,
        effort: 'High',
        system_prompt: spec.systemPrompt,
        main_prompt: spec.mainPrompt,
        tools: {
          read: spec.tools.read,
          edit: spec.tools.edit,
          shell: spec.tools.shell,
          web: spec.tools.web,
          library_item_ids: [],
        },
      },
      output_contract: spec.outputContract,
      budgets: {
        timeout_secs: 300,
        max_turns: 12,
        max_consults: 3,
      },
      ui_meta: {
        category: spec.category,
        archived: false,
        icon_glyph: spec.glyph,
        icon_color: spec.color,
        brain_write: spec.category === 'Dev' || spec.category === 'Product',
        stop_on_repeat: true,
        fallback_models: [],
        fallback_when_judging: false,
        quota_windows: [
          {
            label: '5h rolling window',
            used_percent: spec.quotaPercent,
            reset_note: 'Resets in 3h',
          },
        ],
        backing_kind: spec.backingKind,
        harness_class: harness.className,
        config_file_path: isRawCli ? null : `agents/${spec.id}.json`,
        capabilities: [...spec.capabilities],
      },
      created_at_utc_ms: nowUtcMs,
      updated_at_utc_ms: nowUtcMs,
    };
  });
}
