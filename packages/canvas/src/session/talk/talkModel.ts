import type {
  AgentMessageKind, AgentMessageRecord, AgentProfile, ConversationRecord, NodeId, Session, SessionTurn, TurnConversationItem, UserQuestion,
} from '@prometheon/contracts';
import type { ConversationsListing, RunningInvocation } from '@prometheon/domain';
import { conversationAgentOf, isConversationAtLimit } from '../ConversationThreadsPanel';

/** Who speaks or is spoken to: the id gives the face, the name the words. */
export interface TalkWho {
  readonly agentId?: string | undefined;
  readonly name: string;
}

/** Names the agent of a flow node in this step. */
export type WhoIs = (node: NodeId) => TalkWho;

/** A consult message seen go by live (`consult_asked` / `consult_answered`), before the stored one is read. */
export interface LiveTalkMessage {
  readonly seq: number;
  readonly at: number;
  readonly kind: AgentMessageKind;
  readonly conversationId: string;
  readonly threadId: string;
  readonly from: NodeId;
  readonly to: NodeId;
  /** The first 240 characters of the message, secrets already masked by the daemon. */
  readonly preview: string;
}

/** A consult asked live whose answer has not come and whose run has not ended. */
export interface LiveAsking {
  readonly conversationId: string;
  readonly threadId: string;
  readonly to: NodeId;
}

export interface TalkLive {
  readonly messages: readonly LiveTalkMessage[];
  readonly asking: readonly LiveAsking[];
}

export interface BuildTalkOptions {
  /** What the session stream said since the view opened. */
  readonly live?: TalkLive | undefined;
  /** The session's runs going on now: a consult run of the asked agent is its answer on the way. */
  readonly running?: readonly RunningInvocation[] | undefined;
}

/** Who says a line: an agent, or the person (`name` as the step recorded it; `null`: the view's own word). */
export type TalkSpeaker =
  | { readonly kind: 'agent'; readonly who: TalkWho }
  | { readonly kind: 'you'; readonly name: string | null };

/** What a line does, beside its speaker's name. */
export type TalkVerb =
  | { readonly kind: 'asks'; readonly to: TalkWho }
  | { readonly kind: 'answers'; readonly to: TalkWho }
  | { readonly kind: 'asks-you' }
  /** An agent answered a question to the person while the session answers for them. */
  | { readonly kind: 'answers-for-you'; readonly to: TalkWho }
  | { readonly kind: 'says' };

/** A line nobody says: one muted sentence. */
export type TalkNote =
  | { readonly kind: 'limit'; readonly conversation: ConversationRecord; readonly from: TalkWho; readonly to: TalkWho }
  | { readonly kind: 'brief'; readonly text: string }
  | { readonly kind: 'no-answer'; readonly who: TalkWho }
  | { readonly kind: 'default'; readonly who: TalkWho; readonly answer: string }
  | { readonly kind: 'left-to'; readonly who: TalkWho };

export type TalkSource = 'talk' | 'questions' | 'notes';

interface TalkLineBase {
  readonly id: string;
  /** When, never earlier than the line before it from the same source. */
  readonly at: number;
  readonly source: TalkSource;
}

export interface TalkSayLine extends TalkLineBase {
  readonly type: 'say';
  readonly speaker: TalkSpeaker;
  readonly verb: TalkVerb;
  readonly text: string;
  /** The theme's `chat-bubble` kind. */
  readonly bubble: 'agent' | 'user';
  /** Same speaker, same verb and peer as the line before, within two minutes: drawn without face and name. */
  readonly grouped: boolean;
  /** The consult thread of an agent's question or answer; `first` on its first line. */
  readonly thread?: { readonly conversationId: string; readonly threadId: string; readonly first: boolean } | undefined;
  /** The question to the person this line asks or answers. */
  readonly question?: UserQuestion | undefined;
  /** Drawn from a live frame's preview; the stored words follow. */
  readonly live: boolean;
  /** A question to the person that waits for their answer. */
  readonly waitsForYou: boolean;
}

export interface TalkNoteLine extends TalkLineBase {
  readonly type: 'note';
  readonly note: TalkNote;
}

export type TalkLine = TalkSayLine | TalkNoteLine;

/** A question to an agent whose answer is on its way: one row at the end of the talk. */
export interface TalkWaiting {
  readonly key: string;
  readonly who: TalkWho;
}

export interface Talk {
  readonly lines: readonly TalkLine[];
  readonly waiting: readonly TalkWaiting[];
}

/** Lines of one speaker within this long of each other share one face. */
export const TALK_GROUP_MS: number = 2 * 60_000;
/** A live frame and a stored message of the same thread and kind this close in time are one message. */
const LIVE_MATCH_MS = 10_000;
const SOURCE_RANK: Readonly<Record<TalkSource, number>> = { talk: 0, questions: 1, notes: 2 };
const PERSON_ROLES = new Set(['reviewer', 'operator']);

/**
 * Names a step's nodes: the agent its conversations recorded for the node, then the session's
 * flow as launched, then the node's own label; the name is the step's, else the roster's.
 */
export function talkWhoIs(
  session: Session,
  turn: SessionTurn,
  conversations: readonly ConversationRecord[],
  roster: readonly AgentProfile[],
): WhoIs {
  const bindings = new Map((session.launch_snapshot?.flow.agents ?? []).map((b) => [b.node_id, b] as const));
  const nameOf = (agentId: string): string | undefined =>
    turn.agents.find((a) => a.agent_id === agentId)?.agent_name ?? roster.find((p) => p.id === agentId)?.name;
  return (node) => {
    let agentId: string | undefined;
    for (const c of conversations) {
      const recorded = conversationAgentOf(c, node);
      if (recorded !== null) { agentId = recorded; break; }
    }
    const binding = bindings.get(node);
    agentId ??= binding?.agent_id ?? undefined;
    const name = (agentId === undefined ? undefined : nameOf(agentId)) ?? binding?.label ?? node;
    return agentId === undefined ? { name } : { agentId, name };
  };
}

/** Keeps a list's own order: a time earlier than the one before it is raised to it. */
function raised<T extends { readonly at: number }>(items: readonly T[]): T[] {
  let floor = Number.NEGATIVE_INFINITY;
  return items.map((item) => {
    const at = Math.max(item.at, floor);
    floor = at;
    return at === item.at ? item : { ...item, at };
  });
}

function byTime<T extends { readonly at: number; readonly id: string }>(a: T, b: T): number {
  return a.at - b.at || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

type Draft = Omit<TalkSayLine, 'grouped'> | TalkNoteLine;

function say(fields: Omit<TalkSayLine, 'type' | 'grouped' | 'live' | 'waitsForYou'> & Partial<Pick<TalkSayLine, 'live' | 'waitsForYou'>>): Draft {
  return { type: 'say', live: false, waitsForYou: false, ...fields };
}

function note(id: string, at: number, source: TalkSource, value: TalkNote): TalkNoteLine {
  return { type: 'note', id, at, source, note: value };
}

/** A live frame already stored: same conversation, thread and kind, close in time; each stored message takes one frame. */
function unstoredLive(live: readonly LiveTalkMessage[], stored: readonly AgentMessageRecord[]): LiveTalkMessage[] {
  const taken = new Set<string>();
  return live.filter((frame) => {
    const match = stored.find((m) =>
      !taken.has(m.id) && m.conversation_id === frame.conversationId && m.thread_id === frame.threadId && m.kind === frame.kind
      && Math.abs(m.created_at_utc_ms - frame.at) <= LIVE_MATCH_MS);
    if (match === undefined) return true;
    taken.add(match.id);
    return false;
  });
}

interface TalkMessage {
  readonly id: string;
  readonly at: number;
  readonly kind: AgentMessageKind;
  readonly conversationId: string;
  readonly threadId: string;
  readonly sender: NodeId;
  readonly recipient: NodeId;
  readonly text: string;
  readonly live: boolean;
}

/** The consults of the step: each message, a limit line after a conversation's last, and who answers now. */
function consultLines(
  listing: ConversationsListing | null,
  whoIs: WhoIs,
  stepRunning: boolean,
  options: BuildTalkOptions,
): { readonly lines: Draft[]; readonly waiting: TalkWaiting[] } {
  const stored = listing?.messages ?? [];
  const messages: TalkMessage[] = [
    ...stored.map((m) => ({
      id: m.id, at: m.created_at_utc_ms, kind: m.kind, conversationId: m.conversation_id, threadId: m.thread_id,
      sender: m.sender, recipient: m.recipient, text: m.content, live: false,
    })),
    ...unstoredLive(options.live?.messages ?? [], stored).map((f) => ({
      id: `live-${String(f.seq)}`, at: f.at, kind: f.kind, conversationId: f.conversationId, threadId: f.threadId,
      sender: f.from, recipient: f.to, text: f.preview, live: true,
    })),
  ].sort(byTime);

  const threadKey = (m: { readonly conversationId: string; readonly threadId: string }): string => `${m.conversationId}|${m.threadId}`;
  const asking = new Set((options.live?.asking ?? []).map(threadKey));
  const consultRuns = new Set((options.running ?? []).flatMap((r) => (r.kind === 'consult' && r.nodeId !== null ? [r.nodeId] : [])));
  const lastOfConversation = new Map<string, string>();
  for (const m of messages) lastOfConversation.set(m.conversationId, m.id);
  // A question is answered by the next answer of its thread; one still open at the end of its
  // thread may be on its way, one followed by anything else never was.
  const openByThread = new Map<string, TalkMessage[]>();
  const unanswered = new Set<string>();
  for (const m of messages) {
    const open = openByThread.get(threadKey(m)) ?? [];
    if (m.kind === 'question') {
      open.push(m);
    } else {
      open.shift();
      for (const q of open) unanswered.add(q.id);
      open.length = 0;
    }
    openByThread.set(threadKey(m), open);
  }
  const waiting: TalkWaiting[] = [];
  const lastOpen = new Set<string>();
  for (const [key, open] of openByThread) {
    const last = open[open.length - 1];
    for (const q of open.slice(0, -1)) unanswered.add(q.id);
    if (last === undefined) continue;
    if (asking.has(key) || consultRuns.has(last.recipient)) {
      waiting.push({ key, who: whoIs(last.recipient) });
    } else if (!stepRunning) {
      unanswered.add(last.id);
    }
    lastOpen.add(last.id);
  }

  const conversations = new Map((listing?.conversations ?? []).map((c) => [c.id, c] as const));
  const seenThreads = new Set<string>();
  const lines: Draft[] = [];
  for (const m of messages) {
    const to = whoIs(m.recipient);
    const first = !seenThreads.has(threadKey(m));
    seenThreads.add(threadKey(m));
    lines.push(say({
      id: m.id, at: m.at, source: 'talk', speaker: { kind: 'agent', who: whoIs(m.sender) },
      verb: m.kind === 'question' ? { kind: 'asks', to } : { kind: 'answers', to }, text: m.text, bubble: 'agent',
      thread: { conversationId: m.conversationId, threadId: m.threadId, first }, live: m.live,
    }));
    if (m.kind === 'question' && unanswered.has(m.id)) lines.push(note(`no-answer-${m.id}`, m.at, 'talk', { kind: 'no-answer', who: to }));
    const conversation = conversations.get(m.conversationId);
    if (conversation !== undefined && lastOfConversation.get(m.conversationId) === m.id && isConversationAtLimit(conversation)) {
      lines.push(note(`limit-${conversation.id}`, m.at, 'talk', {
        kind: 'limit', conversation, from: whoIs(conversation.from_node), to: whoIs(conversation.to_node),
      }));
    }
  }
  return { lines, waiting };
}

/** The questions to the person: each asking, then its answer when it has one. */
function questionLines(questions: readonly UserQuestion[], whoIs: WhoIs): Draft[] {
  const lines: Draft[] = [];
  for (const q of questions) {
    const asker = whoIs(q.node_id);
    const answeredBy = q.answered_by ?? null;
    lines.push(say({
      id: `question-${q.id}`, at: q.asked_at_utc_ms, source: 'questions', speaker: { kind: 'agent', who: asker },
      verb: { kind: 'asks-you' }, text: q.prompt_text, bubble: 'agent', question: q, waitsForYou: answeredBy === null,
    }));
    if (answeredBy === null) continue;
    const at = q.answered_at_utc_ms ?? q.asked_at_utc_ms;
    const id = `answer-${q.id}`;
    switch (answeredBy) {
      case 'human':
        lines.push(q.answer_mode === 'you_decide'
          ? note(id, at, 'questions', { kind: 'left-to', who: asker })
          : say({ id, at, source: 'questions', speaker: { kind: 'you', name: null }, verb: { kind: 'answers', to: asker }, text: q.answer ?? '', bubble: 'user', question: q }));
        break;
      case 'orchestrator': {
        const by = q.attribution;
        lines.push(say({
          id, at, source: 'questions', speaker: { kind: 'agent', who: by == null ? { name: '' } : { agentId: by.agent_id, name: by.agent_name } },
          verb: { kind: 'answers-for-you', to: asker }, text: q.answer ?? '', bubble: 'agent', question: q,
        }));
        break;
      }
      case 'default_fallback':
        lines.push(note(id, at, 'questions', { kind: 'default', who: asker, answer: q.answer ?? q.default_answer }));
        break;
      default: {
        const unreachable: never = answeredBy;
        return unreachable;
      }
    }
  }
  return lines.sort(byTime);
}

/** The step's own notes, in the order they were written: the person's, a spec revision, an agent's. */
function noteLines(items: readonly TurnConversationItem[], turn: SessionTurn): Draft[] {
  return items.map((item) => {
    const role = item.role.trim().toLowerCase();
    if (role === 'brief') return note(item.id, item.timestamp_utc_ms, 'notes', { kind: 'brief', text: item.text });
    if (PERSON_ROLES.has(role)) {
      const name = item.speaker.trim();
      return say({
        id: item.id, at: item.timestamp_utc_ms, source: 'notes', speaker: { kind: 'you', name: name.length > 0 ? name : null },
        verb: { kind: 'says' }, text: item.text, bubble: 'user',
      });
    }
    const agentId = turn.agents.find((a) => a.agent_name === item.speaker)?.agent_id ?? undefined;
    const who: TalkWho = agentId === undefined ? { name: item.speaker } : { agentId, name: item.speaker };
    return say({ id: item.id, at: item.timestamp_utc_ms, source: 'notes', speaker: { kind: 'agent', who }, verb: { kind: 'says' }, text: item.text, bubble: 'agent' });
  });
}

/** Takes the earliest head of the lists each time, so no list is reordered; ties by source, then id. */
function mergeByTime(lists: readonly (readonly Draft[])[]): Draft[] {
  const heads = lists.map(() => 0);
  const out: Draft[] = [];
  for (;;) {
    let pick = -1;
    for (let i = 0; i < lists.length; i += 1) {
      const head = lists[i]?.[heads[i] ?? 0];
      if (head === undefined) continue;
      const best = pick < 0 ? undefined : lists[pick]?.[heads[pick] ?? 0];
      if (best === undefined || head.at < best.at
        || (head.at === best.at && (SOURCE_RANK[head.source] < SOURCE_RANK[best.source]
          || (SOURCE_RANK[head.source] === SOURCE_RANK[best.source] && head.id < best.id)))) pick = i;
    }
    if (pick < 0) return out;
    const taken = lists[pick]?.[heads[pick] ?? 0];
    if (taken !== undefined) out.push(taken);
    heads[pick] = (heads[pick] ?? 0) + 1;
  }
}

function speakerKey(speaker: TalkSpeaker): string {
  return speaker.kind === 'you' ? 'you' : `agent:${speaker.who.agentId ?? speaker.who.name}`;
}

function verbKey(verb: TalkVerb): string {
  return verb.kind === 'asks' || verb.kind === 'answers' || verb.kind === 'answers-for-you'
    ? `${verb.kind}:${verb.to.agentId ?? verb.to.name}`
    : verb.kind;
}

/**
 * A step's talk as one list in time order: what its agents asked and answered each other, what
 * they asked the person and how it was answered, and the step's own notes. Each source keeps its
 * own order; a question to an agent whose answer is on its way ends the talk as a waiting row.
 */
export function buildTalk(
  turn: SessionTurn,
  conversations: ConversationsListing | null,
  questions: readonly UserQuestion[],
  whoIs: WhoIs,
  options: BuildTalkOptions = {},
): Talk {
  const consults = consultLines(conversations, whoIs, turn.status === 'Running', options);
  const merged = mergeByTime([
    raised(consults.lines),
    raised(questionLines(questions, whoIs)),
    raised(noteLines(turn.conversation, turn)),
  ]);
  const lines: TalkLine[] = [];
  let previous: TalkLine | undefined;
  for (const line of merged) {
    if (line.type === 'note') {
      lines.push(line);
    } else {
      const grouped = previous?.type === 'say'
        && speakerKey(previous.speaker) === speakerKey(line.speaker)
        && verbKey(previous.verb) === verbKey(line.verb)
        && line.at - previous.at <= TALK_GROUP_MS;
      lines.push({ ...line, grouped });
    }
    previous = lines[lines.length - 1];
  }
  return { lines, waiting: consults.waiting };
}
