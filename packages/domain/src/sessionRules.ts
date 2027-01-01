import type {
  AgentId,
  AgentProfile,
  BoardColumn,
  HandoverRecord,
  InvocationRecord,
  ModelPrice,
  NodeId,
  NodeRunStatus,
  ReplayFrame,
  Session,
  SessionCard,
  SessionId,
  SessionPipelineNodeSummary,
  SessionPipelineResponse,
  SessionStatus,
  SessionTimelineSpan,
  SessionTreeRow,
  SessionTurn,
  TurnAgentExecution,
  TurnId,
  TurnStatus,
} from '@prometheon/contracts';
import { flowConfigMakesCards, recomputeSessionStatus } from './kanbanRules';
import { NO_RUN_PRICES } from './modelPrices';
import type { RunPriceLookup } from './modelPrices';

export { createStarterAgents } from './definitionRegistry';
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

/** What some runs of a turn spent, and what that would cost on the API, for one agent. */
interface SpendPart {
  /** The turn's agent they count for; `null` for an agent the turn does not list (a consulted peer). */
  readonly exec: TurnAgentExecution | null;
  readonly agentId: AgentId | null;
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cachedTokens: number;
  readonly usd: number | null;
}

/** What a turn spent over every try of it, and its share for each agent. */
interface TurnSpend {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cachedTokens: number;
  readonly usd: number | null;
  readonly parts: readonly SpendPart[];
}

/** `total` shared out by `weights` (evenly when they are all 0), in whole tokens that add up to it. */
function shareOut(total: number, weights: readonly number[]): number[] {
  const sum = weights.reduce((a, b) => a + b, 0);
  let given = 0;
  return weights.map((weight, i) => {
    if (i === weights.length - 1) return total - given;
    const part = Math.floor(sum > 0 ? (total * weight) / sum : total / weights.length);
    given += part;
    return part;
  });
}

function rowPart(exec: TurnAgentExecution, inputTokens: number, outputTokens: number, priceOf: RunPriceLookup): SpendPart {
  return {
    exec, agentId: exec.agent_id ?? null, inputTokens, outputTokens, cachedTokens: exec.cached_tokens,
    usd: computeApiEquivalentUsd(inputTokens, outputTokens, exec.cached_tokens, priceOf(exec)),
  };
}

/**
 * What `turn` spent over every try of it, and what that would cost on the API. An agent's row
 * keeps only its latest try's tokens (FINDINGS #42), so money is never read from the rows alone:
 * the turn's run records price each run by the CLI and model it ran on, consultations included,
 * and an agent with no work record there (one that only answered a consult) counts its row too. With no record at all, the turn's own tokens (every
 * try's, never fewer than its rows') are shared among its agents as their rows' tokens are. A turn
 * with no agent keeps its tokens, with no price.
 */
function turnSpend(turn: SessionTurn, priceOf: RunPriceLookup, invocations: readonly InvocationRecord[]): TurnSpend {
  const { input_tokens, output_tokens } = turn.tokens;
  if (turn.agents.length === 0) {
    const usd = computeApiEquivalentUsd(input_tokens, output_tokens, 0, undefined);
    return { inputTokens: input_tokens, outputTokens: output_tokens, cachedTokens: 0, usd, parts: [] };
  }
  const records = invocations.filter((r) => r.turn_id === turn.id && r.node_id !== COORDINATOR_NODE_ID);
  let parts: SpendPart[];
  if (records.length > 0) {
    // Only an agent's own work stands for its row: a consult it answered here is a question of another agent's.
    const recorded = new Set<AgentId>(records.filter((r) => r.kind !== 'consult').map((r) => r.agent_id));
    parts = records.map((r) => ({
      exec: turn.agents.find((a) => a.agent_id === r.agent_id) ?? null,
      agentId: r.agent_id,
      inputTokens: r.input_tokens,
      outputTokens: r.output_tokens,
      cachedTokens: (r.usage ?? []).reduce((sum, u) => sum + u.cached_input_tokens, 0),
      usd: invocationApiEquivalentUsd(r, priceOf),
    }));
    for (const exec of turn.agents) {
      if (exec.agent_id == null || !recorded.has(exec.agent_id)) {
        parts.push(rowPart(exec, exec.tokens.input_tokens, exec.tokens.output_tokens, priceOf));
      }
    }
  } else {
    const rowInput = turn.agents.map((a) => a.tokens.input_tokens);
    const rowOutput = turn.agents.map((a) => a.tokens.output_tokens);
    const total = (rows: readonly number[], own: number): number => Math.max(own, rows.reduce((a, b) => a + b, 0));
    const inputs = shareOut(total(rowInput, input_tokens), rowInput);
    const outputs = shareOut(total(rowOutput, output_tokens), rowOutput);
    parts = turn.agents.map((exec, i) => rowPart(exec, inputs[i] ?? 0, outputs[i] ?? 0, priceOf));
  }
  return {
    inputTokens: parts.reduce((sum, p) => sum + p.inputTokens, 0),
    outputTokens: parts.reduce((sum, p) => sum + p.outputTokens, 0),
    cachedTokens: parts.reduce((sum, p) => sum + p.cachedTokens, 0),
    usd: parts.reduce<number | null>((sum, p) => addUsd(sum, p.usd), 0),
    parts,
  };
}

/**
 * The node the daemon records the session chat's replies under: they belong to no step of the
 * flow. The same value as `COORDINATOR_NODE_ID` of `flow-contracts`.
 */
export const COORDINATOR_NODE_ID: NodeId = '_coordinator';

/**
 * What one run would cost on the API, model by model, on the CLI it ran on (the one a fallback
 * moved it to, else its agent's); `null` when a price is missing.
 */
function invocationApiEquivalentUsd(invocation: InvocationRecord, priceOf: RunPriceLookup): number | null {
  const usage = invocation.usage ?? [];
  if (usage.length === 0) {
    return computeApiEquivalentUsd(invocation.input_tokens, invocation.output_tokens, 0, undefined);
  }
  const ranOn = invocation.moved == null ? {} : { harness_id: invocation.moved.harness_id };
  return usage.reduce<number | null>(
    (total, u) => addUsd(total, computeApiEquivalentUsd(
      u.usage.input_tokens, u.usage.output_tokens, u.cached_input_tokens,
      priceOf({ agent_id: invocation.agent_id, model_label: u.model, ...ranOn }),
    )),
    0,
  );
}

/**
 * Whether a person may delete `card` from `cards`, as the Board and the daemon decide it: a
 * Backlog card that no other card waits for.
 */
export function cardDeletable(card: SessionCard, cards: readonly SessionCard[]): boolean {
  return card.column === 'Backlog' && !cards.some((c) => c.id !== card.id && c.depends_on_codes.includes(card.code));
}

function sessionPriorityRank(status: SessionStatus): number {
  switch (status) {
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 0;
    case 'Running':
    case 'BetweenRounds':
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

/**
 * The sessions to go on with, those that need you first: a finished or a cancelled session has
 * nothing left to go on with (it stays in Home's history).
 */
export function computeContinueSessions(
  sessions: readonly Session[],
): readonly Session[] {
  return sessions
    .filter((session) => session.status !== 'Completed' && session.status !== 'Cancelled')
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

/** One part of a session's stand line: a code a screen words in its language, with its values. */
export interface SessionStandPart {
  readonly code: 'round' | 'turnOf' | 'stepWaitingOnCard' | 'waitingOn' | 'failed' | 'running' | 'completedTurns' | 'completed' | 'pausedBefore' | 'readyFor' | 'status' | 'cardsDone';
  readonly params: Readonly<Record<string, string | number>>;
}

const STAND_ENGLISH: Readonly<Record<SessionStandPart['code'], string>> = {
  round: 'Round {round}', turnOf: 'Turn {n} of {total}', stepWaitingOnCard: '{step} waiting on {card}', waitingOn: 'Waiting on {name}',
  failed: '{step} failed', running: 'Running {step}', completedTurns: 'Completed {count} turns', completed: 'Completed',
  pausedBefore: 'Paused before {step}', readyFor: 'Ready for {step}', status: '{status}', cardsDone: '{done} of {total} cards done',
};

/** The stand line in English, its parts joined by " · ". */
export function describeSessionStand(session: Session): string {
  return sessionStandParts(session).map((p) => STAND_ENGLISH[p.code].replace(/\{(\w+)\}/gu, (whole, name: string) => String(p.params[name] ?? whole))).join(' · ');
}

/** Where a session stands, as parts: its round or turn, what it waits on or runs, its cards done. */
export function sessionStandParts(session: Session): readonly SessionStandPart[] {
  const parts: SessionStandPart[] = [];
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
    parts.push({ code: 'round', params: { round: session.current_round } });
  } else if (session.turns.length > 0 && activeTurn !== undefined) {
    const idx = session.turns.findIndex((t) => t.id === activeTurn.id);
    const turnNumber = idx >= 0 ? idx + 1 : 1;
    parts.push({ code: 'turnOf', params: { n: turnNumber, total: session.turns.length } });
  }

  if (waitingTurn !== undefined && waitingCard !== undefined) {
    parts.push({ code: 'stepWaitingOnCard', params: { step: stripLeadingStepNumber(waitingTurn.title), card: waitingCard.code } });
  } else if (waitingTurn !== undefined) {
    parts.push({ code: 'waitingOn', params: { name: stripLeadingStepNumber(waitingTurn.title) } });
  } else if (waitingCard !== undefined) {
    parts.push({ code: 'waitingOn', params: { name: waitingCard.code } });
  } else if (failedTurn !== undefined) {
    parts.push({ code: 'failed', params: { step: stripLeadingStepNumber(failedTurn.title) } });
  } else if (runningTurn !== undefined) {
    parts.push({ code: 'running', params: { step: stripLeadingStepNumber(runningTurn.title) } });
  } else if (session.status === 'Completed') {
    parts.push(session.turns.length > 0 ? { code: 'completedTurns', params: { count: session.turns.length } } : { code: 'completed', params: {} });
  } else if (pendingTurn !== undefined) {
    parts.push({ code: session.status === 'Paused' ? 'pausedBefore' : 'readyFor', params: { step: stripLeadingStepNumber(pendingTurn.title) } });
  } else {
    parts.push({ code: 'status', params: { status: session.status } });
  }

  if (totalCards > 0) {
    parts.push({ code: 'cardsDone', params: { done: doneCards, total: totalCards } });
  }

  return parts;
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
      const turnUsd = turnSpend(turn, priceOf, []).usd;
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

  const nameOfAgent = (id: AgentId | null): string => (id === null ? 'unknown' : roster.find((a) => a.id === id)?.name ?? id);
  let turnsApiEquivalentUsd: number | null = 0;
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

    // Every try of the turn counts, consultations included: the agents' rows hold their latest.
    const spend = turnSpend(turn, priceOf, invocations);
    inputTokens += spend.inputTokens;
    outputTokens += spend.outputTokens;
    cachedTokens += spend.cachedTokens;
    turnsApiEquivalentUsd = addUsd(turnsApiEquivalentUsd, spend.usd);
    for (const part of spend.parts) {
      const acc = part.exec === null
        ? ensureAgent(nameOfAgent(part.agentId))
        : ensureAgent(part.exec.agent_name, part.exec.agent_role, part.exec.model_label);
      acc.inputTokens += part.inputTokens;
      acc.outputTokens += part.outputTokens;
      acc.cachedTokens += part.cachedTokens;
      acc.apiEquivalentUsd = addUsd(acc.apiEquivalentUsd, part.usd);
    }

    for (const exec of turn.agents) {
      const acc = ensureAgent(
        exec.agent_name,
        exec.agent_role,
        exec.model_label,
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
    const acc = ensureAgent(nameOfAgent(reply.agent_id));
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
  // From the first start to the last end: steps that overlap (a review beside the build) count
  // once. Only with no times at all is it the steps' durations added up.
  const wallTimeMs = spanWindowMs > 0 ? spanWindowMs : sumTurnDurationMs;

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
    apiEquivalentUsd: addUsd(turnsApiEquivalentUsd, chatApiEquivalentUsd),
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

// ── Replay of stored events ─────────────────────────────────────────────────────────────
// The Replay view plays the session's stored frames back; nothing runs again.

/** How much faster than real time a replay may play. */
export const REPLAY_SPEEDS: readonly number[] = [1, 5, 20, 100];

/** Where the session stood at one moment of a replay. */
export interface ReplayFrameState {
  /** How many frames had happened by then. */
  readonly shown: number;
  /** Each node's last state by then, by node id. */
  readonly nodes: ReadonlyMap<string, NodeRunStatus>;
  /** Each card's column by then, by card id. */
  readonly cards: ReadonlyMap<string, BoardColumn>;
  /** The values emitted by then, newest first. */
  readonly values: readonly ReplayFrame[];
  /** The one-line summaries of rounds whose events were pruned, reached by then. */
  readonly roundLines: readonly ReplayFrame[];
}

/** The first and last moments of `frames`, `null` with no frame. */
export function replayRange(frames: readonly ReplayFrame[]): { readonly startMs: number; readonly endMs: number } | null {
  if (frames.length === 0) return null;
  let startMs = Number.POSITIVE_INFINITY;
  let endMs = Number.NEGATIVE_INFINITY;
  for (const frame of frames) {
    startMs = Math.min(startMs, frame.at_utc_ms);
    endMs = Math.max(endMs, frame.at_utc_ms);
  }
  return { startMs, endMs };
}

/** The state after every frame up to `atMs`, in the order the frames were stored. */
export function replayStateAt(frames: readonly ReplayFrame[], atMs: number): ReplayFrameState {
  const nodes = new Map<string, NodeRunStatus>();
  const cards = new Map<string, BoardColumn>();
  const values: ReplayFrame[] = [];
  const roundLines: ReplayFrame[] = [];
  let shown = 0;
  for (const frame of frames) {
    if (frame.at_utc_ms > atMs) continue;
    shown += 1;
    switch (frame.kind) {
      case 'NodeState':
        if (frame.node_id != null && frame.node_status != null) nodes.set(frame.node_id, frame.node_status);
        break;
      case 'CardMoved':
        if (frame.card_id != null && frame.column != null) cards.set(frame.card_id, frame.column);
        break;
      case 'ValueEmitted':
        values.unshift(frame);
        break;
      case 'RoundLine':
        roundLines.push(frame);
        break;
      case 'TurnStarted':
      case 'TurnFinished':
        break;
      default:
        frame.kind satisfies never;
    }
  }
  return { shown, nodes, cards, values, roundLines };
}

/** The replay clock after `elapsedMs` of real time at `speed`, held at `endMs`. */
export function advanceReplayClock(currentMs: number, elapsedMs: number, speed: number, endMs: number): number {
  return Math.min(endMs, currentMs + Math.max(0, elapsedMs) * Math.max(1, speed));
}

/** A session a flow step started, with what it handed back once it ended. */
export interface ChildFlowRun {
  readonly row: SessionTreeRow;
  readonly handover: HandoverRecord | undefined;
}

/** One run of a flow step: the attempt that counts now and the attempts it took the place of, newest first. */
export interface ChildFlowWork {
  readonly nodeId: NodeId;
  /** The card it worked, when its flow step runs once per card. */
  readonly cardCode: string | null;
  readonly round: number;
  readonly active: ChildFlowRun;
  readonly earlier: readonly ChildFlowRun[];
}

export interface ChildFlowRound {
  readonly round: number;
  readonly work: readonly ChildFlowWork[];
}

/**
 * The sessions `session`'s flow steps started, by round, the newest round first. A child at
 * attempt 1 is a new run of its step; a later attempt takes the place of the step's run (of the
 * same card and round, when its row says them) at the attempt before it (the tree lists sessions
 * in the order they started). A run's round is the one its row says, else the one its handover
 * names, else that of the step's newest turn.
 */
export function groupChildFlowRuns(
  session: Session,
  rows: readonly SessionTreeRow[],
  handovers: ReadonlyMap<SessionId, HandoverRecord>,
): readonly ChildFlowRound[] {
  const runs: { readonly nodeId: NodeId; readonly list: ChildFlowRun[] }[] = [];
  for (const row of rows) {
    const nodeId = row.parent_node_id;
    if (row.parent_session_id !== session.id || nodeId == null) continue;
    const run: ChildFlowRun = { row, handover: handovers.get(row.session_id) };
    const attempt = row.attempt ?? 1;
    const same = (other: SessionTreeRow): boolean => (row.card_code == null || other.card_code === row.card_code) && (row.round == null || other.round == null || other.round === row.round);
    const retried = attempt > 1 ? runs.findLast((r) => {
      const last = r.list.at(-1)?.row;
      return r.nodeId === nodeId && last !== undefined && same(last) && (last.attempt ?? 1) === attempt - 1;
    }) : undefined;
    if (retried !== undefined) retried.list.push(run);
    else runs.push({ nodeId, list: [run] });
  }
  const steps = session.launch_snapshot?.flow.subflow_nodes ?? [];
  const stepRound = (nodeId: NodeId): number => {
    const stepId = steps.find((s) => s.node_id === nodeId)?.turn_id;
    const rounds = session.turns.filter((t) => stepId != null && t.step_id === stepId).map((t) => t.round);
    return rounds.length > 0 ? Math.max(...rounds) : session.current_round;
  };
  const byRound = new Map<number, ChildFlowWork[]>();
  for (const { nodeId, list } of runs) {
    const active = list.at(-1);
    if (active === undefined) continue;
    const round = list.find((r) => r.row.round != null)?.row.round ?? list.find((r) => r.handover !== undefined)?.handover?.parent_round ?? stepRound(nodeId);
    const cardCode = list.find((r) => r.row.card_code != null)?.row.card_code ?? null;
    byRound.set(round, [...(byRound.get(round) ?? []), { nodeId, cardCode, round, active, earlier: list.slice(0, -1).reverse() }]);
  }
  return [...byRound.entries()].sort(([a], [b]) => b - a).map(([round, work]) => ({ round, work }));
}

/** The sessions below `sessionId` in its pipeline, each child right after its parent, with its depth below `sessionId` (1 for a child). */
function pipelineBelow(pipeline: SessionPipelineResponse, sessionId: SessionId): readonly (readonly [SessionPipelineNodeSummary, number])[] {
  const kids = new Map<SessionId, SessionPipelineNodeSummary[]>();
  for (const node of pipeline.nodes) {
    const parent = node.session.parent_session_id;
    if (parent != null) kids.set(parent, [...(kids.get(parent) ?? []), node]);
  }
  const out: (readonly [SessionPipelineNodeSummary, number])[] = [];
  const seen = new Set<SessionId>([sessionId]);
  const walk = (id: SessionId, depth: number): void => {
    for (const node of kids.get(id) ?? []) {
      if (seen.has(node.session.session_id)) continue;
      seen.add(node.session.session_id);
      out.push([node, depth]);
      walk(node.session.session_id, depth + 1);
    }
  };
  walk(sessionId, 1);
  return out;
}

/** Text from records as one line of Markdown, its marks escaped as the daemon's summary escapes them. */
function markdownLine(text: string): string {
  return text.replace(/[\\`*_[\]#|!~<>]/g, '\\$&').split(/\s+/).filter((w) => w.length > 0).join(' ');
}

/**
 * `markdown` with the sessions below `sessionId` folded in as its last section: each one's summary
 * line under its parent, then what it handed back (the note, and what it left open).
 */
export function foldNestedSummary(markdown: string, pipeline: SessionPipelineResponse | null, sessionId: SessionId): string {
  const lines = (pipeline === null ? [] : pipelineBelow(pipeline, sessionId)).flatMap(([node, depth]) => {
    const pad = '  '.repeat(depth - 1);
    const attempt = (node.session.attempt ?? 1) > 1 ? ` (attempt ${String(node.session.attempt)})` : '';
    const out = [`${pad}- **${markdownLine(node.session.title)}**${attempt}: ${markdownLine(node.summary)}`];
    const handover = node.handover;
    if (handover != null) {
      const note = (handover.note_text ?? '').trim() || handover.deterministic_note;
      if (note.trim().length > 0) out.push(`${pad}  - Handed back: ${markdownLine(note)}`);
      if (handover.open_items.length > 0) out.push(`${pad}  - Left open: ${handover.open_items.map(markdownLine).join('; ')}`);
    }
    return out;
  });
  return lines.length === 0 ? markdown : `${markdown.trimEnd()}\n\n## Sessions inside\n\n${lines.join('\n')}\n`;
}

/** The sessions below `sessionId` with a board: their frozen flow makes cards, or they hold cards. */
export function nestedCardBoards(pipeline: SessionPipelineResponse, sessionId: SessionId, agents?: readonly AgentProfile[]): readonly SessionPipelineNodeSummary[] {
  const makesCards = (node: SessionPipelineNodeSummary): boolean => pipeline.tree_flows.some((f) =>
    f.flow_id === node.session.flow_id && (f.pinned_version ?? null) === (node.pinned_version ?? null) && flowConfigMakesCards(f.flow, agents));
  return pipelineBelow(pipeline, sessionId).map(([node]) => node).filter((node) => node.session.cards_count > 0 || makesCards(node));
}

/**
 * The sessions `sessionId`'s flow steps started to work each of its cards, by the card code their
 * row says (else the pipeline's), the newest round (when the rows say it) and attempt first.
 */
export function childRunsByCard(pipeline: SessionPipelineResponse, sessionId: SessionId): ReadonlyMap<string, readonly SessionPipelineNodeSummary[]> {
  const out = new Map<string, SessionPipelineNodeSummary[]>();
  const newer = (a: SessionPipelineNodeSummary, b: SessionPipelineNodeSummary): number =>
    (b.session.round ?? 0) - (a.session.round ?? 0) || (b.session.attempt ?? 1) - (a.session.attempt ?? 1);
  for (const node of pipeline.nodes) {
    const code = node.session.card_code ?? node.card_code;
    if (node.session.parent_session_id !== sessionId || code == null) continue;
    out.set(code, [...(out.get(code) ?? []), node].sort(newer));
  }
  return out;
}

/** One running session as Home's "Running now" shows it. */
export interface RunningNowStrip {
  readonly session: Session;
  /** One dot per turn, in the session's order. */
  readonly turnDots: readonly { readonly turnId: TurnId; readonly status: TurnStatus }[];
  /** The agents whose run is going on now, each once. */
  readonly workingAgentIds: readonly AgentId[];
  /** From the running turn's start to `nowMs`; `null` while no turn runs (between rounds). */
  readonly elapsedMs: number | null;
  /** Turns done or skipped, of all turns; 0 without turns. */
  readonly progressRatio: number;
}

/** Work still goes on: started CLI runs finish while `Pausing`; `BetweenRounds` starts its next round by itself. */
const RUNNING_NOW_STATUSES: readonly SessionStatus[] = ['Running', 'Pausing', 'BetweenRounds'];

/** The sessions running now, in the order given, projected for Home's strips. */
export function computeRunningNowStrips(
  sessions: readonly Session[],
  nowMs: number,
): readonly RunningNowStrip[] {
  return sessions
    .filter((session) => RUNNING_NOW_STATUSES.includes(session.status))
    .map((session) => {
      const turns = session.turns.slice().sort((a, b) => a.order_index - b.order_index);
      const workingAgentIds: AgentId[] = [];
      let startMs: number | null = null;
      let finished = 0;
      for (const turn of turns) {
        if (turn.status === 'Done' || turn.status === 'Skipped') finished += 1;
        if (turn.status !== 'Running') continue;
        if (turn.started_at_utc_ms != null) startMs = Math.max(startMs ?? 0, turn.started_at_utc_ms);
        for (const agent of turn.agents) {
          const id = agent.agent_id;
          if (agent.status === 'Running' && id !== null && id !== undefined && !workingAgentIds.includes(id)) {
            workingAgentIds.push(id);
          }
        }
      }
      return {
        session,
        turnDots: turns.map((turn) => ({ turnId: turn.id, status: turn.status })),
        workingAgentIds,
        elapsedMs: startMs === null ? null : Math.max(0, nowMs - startMs),
        progressRatio: turns.length === 0 ? 0 : finished / turns.length,
      };
    });
}
