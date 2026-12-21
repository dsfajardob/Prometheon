import type {
  AgentProfile,
  AttentionItem,
  GateKind,
  InvocationRecord,
  ModelPrice,
  NodeId,
  OpenGate,
  Session,
  SessionCard,
  SessionId,
  SessionStatus,
  SessionTimelineSpan,
  SessionTurn,
} from '@prometheon/contracts';
import { loadBuiltInStarterAgents } from './definitionRegistry';
import { recomputeSessionStatus } from './kanbanRules';
import { NO_RUN_PRICES } from './modelPrices';
import type { RunPriceLookup } from './modelPrices';

export { recomputeSessionStatus };

const MS_PER_DAY = 86_400_000;

export interface Last30DaysDayBucket {
  readonly dayIso: string;
  readonly startUtcMs: number;
  readonly sessionsCount: number;
  readonly turnsCompleted: number;
  readonly totalTokens: number;
  readonly apiEquivalentUsd: number | null;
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
  /** `null`: no price is known for a model that used tokens. */
  readonly apiEquivalentUsd: number | null;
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
  readonly validOutputPercent: number | null;
  readonly errorsCount: number;
  readonly limitHits: number;
  readonly billedUsd: number;
  /** `null`: no price is known for a model that used tokens. */
  readonly apiEquivalentUsd: number | null;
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
  /** `null`: no price is known for a model that used tokens. */
  readonly apiEquivalentUsd: number | null;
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

/**
 * What the tokens would cost on the API at `price`, cached input tokens at the cached input
 * price; `null` when tokens were used and no price is known for the model.
 */
export function computeApiEquivalentUsd(
  inputTokens: number,
  outputTokens: number,
  cachedTokens: number,
  price: ModelPrice | undefined,
): number | null {
  if (price === undefined) {
    return inputTokens + outputTokens + cachedTokens > 0 ? null : 0;
  }
  const cachedRate = price.cached_input ?? price.input;
  const raw =
    (inputTokens * price.input +
      cachedTokens * cachedRate +
      outputTokens * price.output) /
    1_000_000;
  return Math.round(raw * 10_000) / 10_000;
}

function addUsd(total: number | null, usd: number | null): number | null {
  return total === null || usd === null ? null : total + usd;
}

function turnApiEquivalentUsd(
  turn: SessionTurn,
  priceOf: RunPriceLookup,
): number | null {
  if (turn.agents.length === 0) {
    const { input_tokens, output_tokens } = turn.tokens;
    return computeApiEquivalentUsd(input_tokens, output_tokens, 0, undefined);
  }
  return turn.agents.reduce<number | null>(
    (total, exec) =>
      addUsd(
        total,
        computeApiEquivalentUsd(
          exec.tokens.input_tokens,
          exec.tokens.output_tokens,
          exec.cached_tokens,
          priceOf(exec),
        ),
      ),
    0,
  );
}

/**
 * The node the daemon records the session chat's replies under: they belong to no step of the
 * flow. The same value as `COORDINATOR_NODE_ID` of `flow-contracts`.
 */
export const COORDINATOR_NODE_ID: NodeId = '_coordinator';

/** What one reply of the chat would cost on the API, model by model; `null` when a price is missing. */
function invocationApiEquivalentUsd(invocation: InvocationRecord, priceOf: RunPriceLookup): number | null {
  const usage = invocation.usage ?? [];
  if (usage.length === 0) {
    return computeApiEquivalentUsd(invocation.input_tokens, invocation.output_tokens, 0, undefined);
  }
  return usage.reduce<number | null>(
    (total, u) => addUsd(total, computeApiEquivalentUsd(
      u.usage.input_tokens, u.usage.output_tokens, u.cached_input_tokens,
      priceOf({ agent_id: invocation.agent_id, model_label: u.model }),
    )),
    0,
  );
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

/** The gates that review the work of a session as a whole: their turn's item speaks for its cards. */
const SESSION_REVIEW_GATES: ReadonlySet<GateKind> = new Set<GateKind>(['approve_output', 'approve_card', 'node_human_review']);

/**
 * Whether a person may delete `card` from `cards`, as the Board and the daemon decide it: a
 * Backlog card that no other card waits for.
 */
export function cardDeletable(card: SessionCard, cards: readonly SessionCard[]): boolean {
  return card.column === 'Backlog' && !cards.some((c) => c.id !== card.id && c.depends_on_codes.includes(card.code));
}

/**
 * The items of Home's "Needs you". A card is approved only at its own open gate (`gates`, the
 * daemon's open gates): a card in Human review that a review gate of the whole session holds is
 * left to that gate's turn item, and one with no gate, like a Blocked card, only opens the board.
 */
export function computeAttentionItems(
  sessions: readonly Session[],
  agents: readonly AgentProfile[] = [],
  gates: readonly OpenGate[] = [],
): readonly AttentionItem[] {
  const items: AttentionItem[] = [];

  for (const session of sessions) {
    const sessionGates = gates.filter((g) => g.session_id === session.id && (g.closed_note ?? null) === null);
    const sessionReview = sessionGates.some((g) => (g.card_id ?? null) === null && SESSION_REVIEW_GATES.has(g.kind));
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
      const ownGate = sessionGates.some((g) => g.card_id === card.id);
      if (card.column === 'HumanReview' && (ownGate || !sessionReview)) {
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
          action_label: 'Open the board',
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
          action_label: 'Open the board',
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
    case 'BlockedNeedsYou':
      return 0;
    case 'Running':
      return 1;
    case 'Failed':
      return 2;
    case 'Paused':
    case 'Pausing':
      return 3;
    case 'Completed':
    case 'Stopped':
    case 'Cancelled':
    case 'StoppedAtLimit':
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
  priceOf: RunPriceLookup = NO_RUN_PRICES,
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
      usd: number | null;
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
      usd: 0,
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
  let totalUsd: number | null = 0;

  const activityEntries: RecentActivityEntry[] = [];

  for (const session of scopedSessions) {
    if (session.status === 'Completed') {
      completedSessions += 1;
    } else if (
      session.status === 'Running' ||
      session.status === 'NeedsYou' ||
      session.status === 'BlockedNeedsYou' ||
      session.status === 'Paused'
    ) {
      activeSessions += 1;
    }
    if (session.status === 'NeedsYou' || session.status === 'BlockedNeedsYou') {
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
      const turnUsd = turnApiEquivalentUsd(turn, priceOf);
      totalUsd = addUsd(totalUsd, turnUsd);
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
        turnBucket.usd = addUsd(turnBucket.usd, turnUsd);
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
      apiEquivalentUsd: entry?.usd ?? 0,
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
    apiEquivalentUsd: totalUsd,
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
  /** Replies in the session chat, which belong to no turn. */
  chatReplies: number;
  successfulTurnsCount: number;
  errorsCount: number;
  limitHits: number;
  apiEquivalentUsd: number | null;
  incomplete: boolean;
}

export function computeSessionUsage(
  session: Session,
  priceOf: RunPriceLookup = NO_RUN_PRICES,
  /** The session's invocation records: the chat's replies among them count for the agent that answered. */
  invocations: readonly InvocationRecord[] = [],
  /** Names those agents; one missing here is named by its id. */
  roster: readonly AgentProfile[] = [],
): SessionUsageSummary {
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
      chatReplies: 0,
      successfulTurnsCount: 0,
      errorsCount: 0,
      limitHits: 0,
      apiEquivalentUsd: 0,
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
      acc.apiEquivalentUsd = addUsd(
        acc.apiEquivalentUsd,
        computeApiEquivalentUsd(
          exec.tokens.input_tokens,
          exec.tokens.output_tokens,
          exec.cached_tokens,
          priceOf(exec),
        ),
      );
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
      case 'InstructionUpdated':
      case 'QueueWait':
        break;
      default: {
        const unreachable: never = span.kind;
        return unreachable;
      }
    }
  }

  // The chat's replies run outside every turn: what they spent goes to the agent that answered.
  let chatApiEquivalentUsd: number | null = 0;
  for (const reply of invocations) {
    if (reply.node_id !== COORDINATOR_NODE_ID) {
      continue;
    }
    const cached = (reply.usage ?? []).reduce((sum, u) => sum + u.cached_input_tokens, 0);
    const usd = invocationApiEquivalentUsd(reply, priceOf);
    inputTokens += reply.input_tokens;
    outputTokens += reply.output_tokens;
    cachedTokens += cached;
    chatApiEquivalentUsd = addUsd(chatApiEquivalentUsd, usd);
    const acc = ensureAgent(roster.find((a) => a.id === reply.agent_id)?.name ?? reply.agent_id);
    acc.inputTokens += reply.input_tokens;
    acc.outputTokens += reply.output_tokens;
    acc.cachedTokens += cached;
    acc.apiEquivalentUsd = addUsd(acc.apiEquivalentUsd, usd);
    acc.durationMs += reply.duration_ms;
    acc.answersCount += 1;
    acc.chatReplies += 1;
    if (!reply.succeeded) {
      acc.errorsCount += 1;
    }
    if (reply.incomplete_metrics) {
      acc.incomplete = true;
    }
    if (reply.moved != null) {
      acc.limitHits += 1;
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
    const validOutputPercent: number | null =
      acc.turnsCount > 0
        ? Math.round((acc.successfulTurnsCount / acc.turnsCount) * 100)
        : null;
    const runs = acc.turnsCount + acc.chatReplies;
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
      avgDurationMs: runs > 0 ? Math.round(acc.durationMs / runs) : 0,
      turnsCount: acc.turnsCount,
      validOutputPercent,
      errorsCount: acc.errorsCount,
      limitHits: acc.limitHits,
      billedUsd: 0,
      apiEquivalentUsd: acc.apiEquivalentUsd,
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
    apiEquivalentUsd: session.turns.reduce<number | null>(
      (total, turn) => addUsd(total, turnApiEquivalentUsd(turn, priceOf)),
      chatApiEquivalentUsd,
    ),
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

export function createStarterAgents(
  nowUtcMs: number = Date.now(),
): readonly AgentProfile[] {
  return loadBuiltInStarterAgents(nowUtcMs);
}

/**
 * Whether a turn or card of the session stopped part-way and waits to resume: the session is
 * `Paused` and the daemon's session read marked the work `stopped_by` a pause, stop now or a
 * restart. Derived from live state only, so it clears by itself once the session resumes or
 * the work runs again.
 */
export function isWaitingToResume(
  session: Pick<Session, 'status'>,
  work: Pick<SessionTurn, 'stopped_by'> | Pick<SessionCard, 'stopped_by'>,
): boolean {
  return session.status === 'Paused' && work.stopped_by !== undefined && work.stopped_by !== null;
}
