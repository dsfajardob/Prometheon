import { createContext, useContext, useEffect, useState } from 'react';
import type { Context, ReactElement } from 'react';
import type {
  AgentId, AgentMessageRecord, CardId, ConversationRecord, NodeId, SessionId, TurnAgentExecution, TurnId,
} from '@prometheon/contracts';
import type { ConversationsApiClient, ConversationsListing } from '@prometheon/domain';
import { Badge, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The client for `GET /api/conversations`, provided once at the app root. Without one nothing is fetched. */
export const ConversationsClientContext: Context<ConversationsApiClient | null> = createContext<ConversationsApiClient | null>(null);

const LIVE_REFRESH_MS = 4000;

export interface ConversationsScope {
  readonly sessionId: SessionId;
  readonly turnId?: TurnId | undefined;
  readonly cardId?: CardId | undefined;
}

/** Loads the consultations of a scope, refreshing while `live`; `null` until loaded or without a client. */
export function useConversations(scope: ConversationsScope | null, live: boolean): ConversationsListing | null {
  const client = useContext(ConversationsClientContext);
  const sessionId = scope?.sessionId;
  const turnId = scope?.turnId;
  const cardId = scope?.cardId;
  const key = `${client === null ? '' : 'client'}|${sessionId ?? ''}|${turnId ?? ''}|${cardId ?? ''}`;
  const [loaded, setLoaded] = useState<{ readonly key: string; readonly listing: ConversationsListing } | null>(null);
  useEffect(() => {
    if (client === null || sessionId === undefined) return undefined;
    let cancelled = false;
    const load = (): void => {
      client.listConversations({ sessionId, turnId, cardId }).then(
        (listing) => { if (!cancelled) setLoaded({ key, listing }); },
        () => { /* A failed read leaves the last listing in place. */ },
      );
    };
    load();
    const timer = live ? setInterval(load, LIVE_REFRESH_MS) : null;
    return () => {
      cancelled = true;
      if (timer !== null) clearInterval(timer);
    };
  }, [client, key, sessionId, turnId, cardId, live]);
  return loaded !== null && loaded.key === key ? loaded.listing : null;
}

export function isConversationAtLimit(conversation: ConversationRecord): boolean {
  return conversation.used >= conversation.max_messages;
}

export interface ConversationThread {
  readonly threadId: string;
  readonly messages: readonly AgentMessageRecord[];
}

export interface ConversationThreadGroup {
  readonly conversation: ConversationRecord;
  readonly threads: readonly ConversationThread[];
}

/** Each conversation with its question-and-answer threads, messages in the order they were written. */
export function groupConversationThreads(listing: ConversationsListing): readonly ConversationThreadGroup[] {
  const byTime = (a: { readonly created_at_utc_ms: number }, b: { readonly created_at_utc_ms: number }): number =>
    a.created_at_utc_ms - b.created_at_utc_ms;
  const messages = [...listing.messages].sort(byTime);
  return [...listing.conversations].sort(byTime).map((conversation) => {
    const threads = new Map<string, AgentMessageRecord[]>();
    for (const message of messages) {
      if (message.conversation_id !== conversation.id) continue;
      const thread = threads.get(message.thread_id) ?? [];
      thread.push(message);
      threads.set(message.thread_id, thread);
    }
    return {
      conversation,
      threads: Array.from(threads, ([threadId, items]) => ({ threadId, messages: items })),
    };
  });
}

/** Names a node of a conversation by the agent recorded for it, else by the node id. */
export type ConversationLabeler = (conversation: ConversationRecord, node: NodeId) => string;

/** The agent the conversation recorded for one of its nodes, if any. */
export function conversationAgentOf(conversation: ConversationRecord, node: NodeId): AgentId | null {
  if (node === conversation.from_node) return conversation.from_agent_id ?? null;
  if (node === conversation.to_node) return conversation.to_agent_id ?? null;
  return null;
}

/** Labels a conversation's nodes with the display names of the turn's agents. */
export function buildConversationLabeler(agents: readonly TurnAgentExecution[]): ConversationLabeler {
  const names = new Map<string, string>();
  for (const exec of agents) {
    if (exec.agent_id != null) names.set(exec.agent_id, exec.agent_name);
  }
  return (conversation, node) => {
    const agent = conversationAgentOf(conversation, node);
    return (agent === null ? undefined : names.get(agent)) ?? node;
  };
}

/** The latest conversation between an agent (any of its ids) and a consult target, in either direction. */
export function findTalkLineConversation(
  conversations: readonly ConversationRecord[],
  selfIds: readonly string[],
  target: string,
  labelFor: ConversationLabeler,
): ConversationRecord | null {
  const self = new Set(selfIds);
  let latest: ConversationRecord | null = null;
  for (const c of conversations) {
    const idOf = (node: NodeId): string => conversationAgentOf(c, node) ?? node;
    const isTarget = (node: NodeId): boolean => idOf(node) === target || labelFor(c, node) === target;
    const matches = (self.has(idOf(c.from_node)) && isTarget(c.to_node)) || (self.has(idOf(c.to_node)) && isTarget(c.from_node));
    if (matches && (latest === null || c.created_at_utc_ms >= latest.created_at_utc_ms)) latest = c;
  }
  return latest;
}

export function ConversationCounter(props: { readonly conversation: ConversationRecord; readonly testId: string }): ReactElement {
  const { conversation, testId } = props;
  return (
    <span
      data-testid={testId}
      title={tr('conversations.counterHint')}
      className={`shrink-0 tabular-nums ${isConversationAtLimit(conversation) ? 'text-status-warning' : 'text-muted-foreground'}`}
    >
      {`${String(conversation.used)}/${String(conversation.max_messages)}`}
    </span>
  );
}

export interface ConversationThreadsPanelProps extends ConversationsScope {
  readonly labelFor: ConversationLabeler;
  readonly live: boolean;
}

/** The consultations agents held along talk lines, grouped by conversation and thread. */
export function ConversationThreadsPanel(props: ConversationThreadsPanelProps): ReactElement | null {
  const { labelFor, live, sessionId, turnId, cardId } = props;
  useI18n();
  const listing = useConversations({ sessionId, turnId, cardId }, live);
  if (listing === null || listing.conversations.length === 0) return null;
  const groups = groupConversationThreads(listing);
  return (
    <section data-testid="conversation-threads-panel" className="space-y-2">
      <SectionHeading title={tr('conversations.title')} count={groups.length} />
      <div className="space-y-1.5">
        {groups.map(({ conversation, threads }) => (
          <div
            {...part('panel')}
            key={conversation.id}
            data-testid={`conversation-group-${conversation.id}`}
            className="space-y-2 rounded-md bg-muted/50 px-3.5 py-2.5 text-xs"
          >
            <div className="flex items-center justify-between gap-2 text-2xs">
              <span className="truncate font-medium text-secondary-foreground">
                {tr('conversations.pair', { from: labelFor(conversation, conversation.from_node), to: labelFor(conversation, conversation.to_node) })}
              </span>
              <span className="flex shrink-0 items-center gap-2">
                {isConversationAtLimit(conversation) ? (
                  <Badge tone="warning" testId={`conversation-limit-${conversation.id}`}>{tr('conversations.limit')}</Badge>
                ) : null}
                <ConversationCounter conversation={conversation} testId={`conversation-counter-${conversation.id}`} />
              </span>
            </div>
            {threads.map((thread) => (
              <div key={thread.threadId} data-testid={`conversation-thread-${thread.threadId}`} className="space-y-1 border-l border-border pl-3">
                {thread.messages.map((message) => (
                  <div key={message.id}>
                    <div className="text-2xs text-muted-foreground">
                      <span className="font-medium text-secondary-foreground">{labelFor(conversation, message.sender)}</span>
                      {message.kind === 'question' ? tr('conversations.asked') : tr('conversations.answered')}
                      <span className="font-medium text-secondary-foreground">{labelFor(conversation, message.recipient)}</span>
                    </div>
                    <p className="text-foreground">{message.content}</p>
                  </div>
                ))}
              </div>
            ))}
          </div>
        ))}
      </div>
    </section>
  );
}
