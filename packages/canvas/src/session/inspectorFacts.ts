import type { AgentProfile, HarnessOverview, InvocationRecord, Session, TurnId } from '@prometheon/contracts';
import type { ConversationsListing, RunningInvocation } from '@prometheon/domain';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import type { InvocationContextView, InvocationTryView } from '@prometheon/inspectors';
import { cliThatRan } from './cliThatRan';
import { buildConversationLabeler } from './ConversationThreadsPanel';
import { agentRunTotalsOf } from './graph/agentRunTotals';

/** What the session knows about an inspected invocation: the step it ran in and its agent's words. */
export interface InspectedInvocationFacts {
  /** The turn the invocation belongs to; `null`: not known (yet). */
  readonly turnId: TurnId | null;
  /** Whether that turn is one of this session's own turns now. */
  readonly turnInSession: boolean;
  readonly context: InvocationContextView;
}

/**
 * The step name, the agent's role and its model as the session shows them, for the inspector's
 * header; read from the invocation's record, else from the running list. Pure.
 */
export function inspectedInvocationFacts(
  session: Session,
  invocationId: string,
  records: readonly InvocationRecord[],
  running: readonly RunningInvocation[],
  agents: readonly AgentProfile[] = [],
  harnesses: readonly HarnessOverview[] = [],
): InspectedInvocationFacts {
  const record = records.find((r) => r.id === invocationId);
  const live = record === undefined ? running.find((r) => r.invocationId === invocationId) : undefined;
  const turnId = record?.turn_id ?? live?.turnId ?? null;
  const agentId = record?.agent_id ?? live?.agentId ?? null;
  const turn = turnId === null ? undefined : session.turns.find((t) => t.id === turnId);
  const exec = turn?.agents.find((a) => a.agent_id != null && a.agent_id === agentId)
    ?? session.turns.flatMap((t) => t.agents).find((a) => a.agent_id != null && a.agent_id === agentId);
  const tries = agentTries(session, invocationId, records, running);
  // The Graph's figures for the agent (its own runs there, its latest try): shown as the tries'
  // total only when they count exactly these tries (no other card, round or node, no earlier try).
  const totals = turnId === null || agentId === null ? null : agentRunTotalsOf(records, turnId, new Set([agentId]));
  const triesAreAll = tries.length >= 2 && totals !== null && !tries.some((item) => item.outcome === 'running')
    && totals.invocationIds.length === tries.length && tries.every((item) => totals.invocationIds.includes(item.invocationId));
  // A CLI agent ("Claude Code") the launch sent to another CLI goes by the CLI that ran (#37).
  const ranOn = cliThatRan(session, record?.node_id ?? live?.nodeId ?? null, agentId, agents, harnesses);
  return {
    turnId,
    turnInSession: turn !== undefined,
    context: {
      stepName: turn?.title ?? null,
      role: exec?.agent_role ?? null,
      modelLabel: exec?.model_label ?? null,
      agentName: exec?.agent_name ?? null,
      ...(ranOn?.agentIsTheCli === true ? { cliName: ranOn.name } : {}),
      tries,
      stepTotals: triesAreAll && totals !== null && totals.durationMs > 0
        ? { durationMs: totals.durationMs, tokens: totals.inputTokens + totals.outputTokens }
        : null,
    },
  };
}

/**
 * The runs of the same work as the inspected one, oldest first: the same agent and node in the same
 * step, for the same card and round, across the runs that resumed it (after an answer, a retry). A
 * run still going comes last. Consultations are other work. Pure.
 */
export function agentTries(
  session: Pick<Session, 'id'>,
  invocationId: string,
  records: readonly InvocationRecord[],
  running: readonly RunningInvocation[],
): readonly InvocationTryView[] {
  const record = records.find((r) => r.id === invocationId);
  const live = record === undefined ? running.find((r) => r.invocationId === invocationId) : undefined;
  const turnId = record?.turn_id ?? live?.turnId ?? null;
  const agentId = record?.agent_id ?? live?.agentId ?? null;
  const nodeId = record?.node_id ?? live?.nodeId ?? null;
  const cardId = record?.card_id ?? live?.cardId ?? null;
  if (turnId === null || agentId === null || record?.kind === 'consult' || live?.kind === 'consult') return [];
  const same = (r: { readonly turn: TurnId | null; readonly agent: string | null; readonly node: string | null; readonly card: string | null }): boolean =>
    r.turn === turnId && r.agent === agentId && (nodeId === null || r.node === nodeId) && r.card === cardId;
  const ended = records
    .filter((r) => r.kind !== 'consult' && (r.session_id == null || r.session_id === session.id)
      && (record === undefined || r.iteration === record.iteration)
      && same({ turn: r.turn_id ?? null, agent: r.agent_id, node: r.node_id, card: r.card_id ?? null }))
    .toSorted((a, b) => a.started_at_utc_ms - b.started_at_utc_ms)
    .map((r): InvocationTryView => {
      const tokens = r.input_tokens + r.output_tokens;
      return {
        invocationId: r.id,
        outcome: r.succeeded ? 'succeeded' : r.error_class === 'cancelled' ? 'stopped' : 'failed',
        durationMs: r.duration_ms,
        tokens: tokens > 0 ? tokens : null,
      };
    });
  const going = running
    .filter((r) => r.kind !== 'consult' && !records.some((x) => x.id === r.invocationId)
      && same({ turn: r.turnId, agent: r.agentId, node: r.nodeId, card: r.cardId }))
    .map((r): InvocationTryView => ({ invocationId: r.invocationId, outcome: 'running', durationMs: null, tokens: null }));
  return [...ended, ...going];
}

/** Whose question each consultation answered: the recipient of the answer that run wrote, by its id. Pure. */
export function consultAskers(listing: ConversationsListing | null, session: Pick<Session, 'turns'>): ReadonlyMap<string, string> {
  const askers = new Map<string, string>();
  if (listing === null) return askers;
  const labelFor = buildConversationLabeler(session.turns.flatMap((t) => t.agents));
  const conversations = new Map(listing.conversations.map((c) => [c.id, c]));
  for (const message of listing.messages) {
    const conversation = conversations.get(message.conversation_id);
    if (message.kind === 'answer' && message.invocation_id != null && conversation !== undefined) askers.set(message.invocation_id, labelFor(conversation, message.recipient));
  }
  return askers;
}

/**
 * How a consultation reads in a list of runs, where a work run says its round: whose question it
 * answered (the asker's name when known). `null` for a work run. Pure.
 */
export function consultRunWords(
  run: Pick<InvocationRecord, 'kind'>,
  askerName: string | null,
  t: (key: MessageKey, params?: MessageParams) => string,
): string | null {
  if (run.kind !== 'consult') return null;
  return askerName === null || askerName.trim().length === 0 ? t('invocation.answeredAQuestion') : t('invocation.answeredQuestion', { name: askerName });
}
