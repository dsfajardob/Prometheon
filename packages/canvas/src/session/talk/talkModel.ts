import type {
  AgentMessageKind, AgentMessageRecord, AgentProfile, ConversationRecord, FlowConnectionDef, InvocationRecord, NodeId, Session, SessionTurn,
  TurnConversationItem, UserQuestion,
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

/** What Talk reads of a stored run of the step. */
export type TalkRunRecord = Pick<
  InvocationRecord,
  'id' | 'node_id' | 'agent_id' | 'iteration' | 'succeeded' | 'started_at_utc_ms' | 'duration_ms' | 'error_class' | 'kind' | 'card_id'
>;

/** The step's runs, for each agent's closing words and the hand-offs between them. */
export interface TalkRuns {
  /** The step's stored runs (a run is stored when it ends). */
  readonly records: readonly TalkRunRecord[];
  /**
   * What each closing run (`closingRuns`) said last, as the daemon stored it, secrets already
   * replaced by its mark; `null`: nothing to show (none, or too long to keep inline). A run not
   * in the map is not read yet and draws no line.
   */
  readonly words: ReadonlyMap<string, string | null>;
  /** The flow's edges as launched: one from an agent to another agent that ran after it is a hand-off. */
  readonly connections?: readonly Pick<FlowConnectionDef, 'from_node' | 'from_port' | 'to_node'>[] | undefined;
}

export interface BuildTalkOptions {
  /** What the session stream said since the view opened. */
  readonly live?: TalkLive | undefined;
  /** The session's runs going on now: a consult run of the asked agent is its answer on the way. */
  readonly running?: readonly RunningInvocation[] | undefined;
  /** The step's runs: each agent says its closing words when a run of it ends (`closingRuns`). */
  readonly runs?: TalkRuns | undefined;
  /** `false` leaves the runs' closing words and hand-offs out (the talk before them). Default `true`. */
  readonly closingWords?: boolean | undefined;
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

/** What one agent handed to the next: its answer (`text`), its files (`workspace`), or both. */
export type TalkHanded = 'answer' | 'files' | 'both';

/** A line nobody says: one muted sentence. */
export type TalkNote =
  | { readonly kind: 'limit'; readonly conversation: ConversationRecord; readonly from: TalkWho; readonly to: TalkWho }
  /** An agent's run ended with no words to show (none, data, too long): it finished, failed or was stopped. */
  | { readonly kind: 'ended'; readonly who: TalkWho; readonly outcome: TalkRunOutcome; readonly work: TalkWork }
  | { readonly kind: 'handoff'; readonly from: TalkWho; readonly to: TalkWho; readonly handed: TalkHanded }
  | { readonly kind: 'brief'; readonly text: string }
  | { readonly kind: 'no-answer'; readonly who: TalkWho }
  | { readonly kind: 'default'; readonly who: TalkWho; readonly answer: string }
  | { readonly kind: 'left-to'; readonly who: TalkWho };

export type TalkSource = 'talk' | 'questions' | 'notes' | 'runs';

/** How a run ended, as its line says it. */
export type TalkRunOutcome = 'succeeded' | 'failed' | 'stopped';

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
  /** A run's closing words: how that run ended (`failed` draws the failure tone). */
  readonly outcome?: TalkRunOutcome | undefined;
  /** A run's closing words: the card it worked on, and its round when the step ran more than one. */
  readonly work?: TalkWork | undefined;
}

/** Which piece of work a run's line is about. */
export interface TalkWork {
  readonly cardId: string | null;
  readonly round: number | null;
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
const SOURCE_RANK: Readonly<Record<TalkSource, number>> = { talk: 0, questions: 1, notes: 2, runs: 3 };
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

/** How a stored run ended: a stop is the person's or the session's; any other end short of success failed. */
function outcomeOf(run: TalkRunRecord): TalkRunOutcome {
  return run.succeeded ? 'succeeded' : run.error_class === 'cancelled' ? 'stopped' : 'failed';
}

const endOf = (run: TalkRunRecord): number => run.started_at_utc_ms + Math.max(0, run.duration_ms);

/** A run that starts this soon before the one before it ended still came after it (rounded clocks). */
const HANDOFF_SLACK_MS = 2_000;

/**
 * The runs whose closing words Talk says, by the time they ended: every run that ended well (a
 * revision after a check sent the work back is a turn of the talk), and of the tries that did
 * not, only the last of its piece of work (one agent on one node, one card, one round, as the
 * drawer's tries list counts them), so a try that was tried again says nothing. A consultation is
 * already its answer line; a try that ended to ask the person is its question. Pure.
 */
export function closingRuns(records: readonly TalkRunRecord[], questions: readonly UserQuestion[]): TalkRunRecord[] {
  const asked = new Set(questions.map((q) => q.invocation_id));
  const workOf = (run: TalkRunRecord): string => [run.node_id, run.agent_id, run.card_id ?? '', String(run.iteration)].join('|');
  const last = new Map<string, TalkRunRecord>();
  for (const run of records) {
    if (run.kind === 'consult') continue;
    const held = last.get(workOf(run));
    if (held === undefined || run.started_at_utc_ms >= held.started_at_utc_ms) last.set(workOf(run), run);
  }
  return records
    .filter((run) => run.kind !== 'consult' && (run.succeeded || (last.get(workOf(run)) === run && !asked.has(run.id))))
    .toSorted((a, b) => endOf(a) - endOf(b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/**
 * The words Talk shows of a run's closing text: trimmed; none when it is empty or is data (it
 * parses as JSON, bare or in one fenced block), which the Inspect drawer shows as it is. Pure.
 */
export function closingProse(text: string | null | undefined): string | null {
  const trimmed = (text ?? '').trim();
  if (trimmed.length === 0) return null;
  const body = (/^```[\w-]*[ \t]*\n([\s\S]*?)\n?```$/.exec(trimmed)?.[1] ?? trimmed).trim();
  if (body.length === 0) return null;
  try {
    JSON.parse(body);
    return null;
  } catch {
    return trimmed;
  }
}

/** Where a run that ended well handed its work: each agent an edge leads to that ran after it, same card. */
function handoffsOf(
  run: TalkRunRecord,
  runs: TalkRuns,
  running: readonly RunningInvocation[],
  turnId: SessionTurn['id'],
): { readonly to: NodeId; readonly handed: TalkHanded }[] {
  const end = endOf(run);
  const card = run.card_id ?? null;
  const sameWork = (other: string | null | undefined): boolean => card === null || other == null || other === card;
  const ranAfter = (node: NodeId): boolean =>
    runs.records.some((r) => r.node_id === node && r.kind !== 'consult' && sameWork(r.card_id) && r.started_at_utc_ms >= end - HANDOFF_SLACK_MS)
    || running.some((r) => r.nodeId === node && r.turnId === turnId && r.kind !== 'consult' && sameWork(r.cardId));
  const byTarget = new Map<NodeId, Set<'answer' | 'files'>>();
  for (const edge of runs.connections ?? []) {
    if (edge.from_node !== run.node_id || edge.to_node === run.node_id) continue;
    const what = byTarget.get(edge.to_node) ?? new Set<'answer' | 'files'>();
    what.add(edge.from_port === 'workspace' ? 'files' : 'answer');
    byTarget.set(edge.to_node, what);
  }
  return [...byTarget]
    .filter(([to]) => ranAfter(to))
    .map(([to, what]) => ({ to, handed: what.size > 1 ? 'both' : what.has('files') ? 'files' : 'answer' }));
}

/**
 * Each agent that ran, when a run of it ended (`closingRuns`): its closing words, or one muted
 * line that it finished, failed or was stopped; then, for a run that ended well, one muted line
 * per agent it handed its work to.
 */
function runLines(turn: SessionTurn, runs: TalkRuns, questions: readonly UserQuestion[], whoIs: WhoIs, running: readonly RunningInvocation[]): Draft[] {
  const lines: Draft[] = [];
  const closing = closingRuns(runs.records, questions);
  const rounds = new Set(closing.map((run) => run.iteration)).size > 1;
  for (const run of closing) {
    if (!runs.words.has(run.id)) continue;
    const who = whoIs(run.node_id);
    const at = endOf(run);
    const outcome = outcomeOf(run);
    const work: TalkWork = { cardId: run.card_id ?? null, round: rounds ? run.iteration : null };
    const words = closingProse(runs.words.get(run.id));
    const handoffs = outcome === 'succeeded' ? handoffsOf(run, runs, running, turn.id) : [];
    if (words !== null) {
      lines.push(say({ id: `run-${run.id}`, at, source: 'runs', speaker: { kind: 'agent', who }, verb: { kind: 'says' }, text: words, bubble: 'agent', outcome, work }));
    } else if (handoffs.length === 0) {
      lines.push(note(`run-${run.id}`, at, 'runs', { kind: 'ended', who, outcome, work }));
    }
    for (const h of handoffs) lines.push(note(`handoff-${run.id}-${h.to}`, at, 'runs', { kind: 'handoff', from: who, to: whoIs(h.to), handed: h.handed }));
  }
  return lines;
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

function workKey(work: TalkWork | undefined): string {
  return work === undefined ? '' : `${work.cardId ?? ''}|${String(work.round ?? '')}`;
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
 * they asked the person and how it was answered, the step's own notes, and (given its runs) each
 * agent's closing words and hand-offs. Each source keeps its own order; a question to an agent
 * whose answer is on its way ends the talk as a waiting row.
 */
export function buildTalk(
  turn: SessionTurn,
  conversations: ConversationsListing | null,
  questions: readonly UserQuestion[],
  whoIs: WhoIs,
  options: BuildTalkOptions = {},
): Talk {
  const consults = consultLines(conversations, whoIs, turn.status === 'Running', options);
  const runs = options.runs === undefined || options.closingWords === false ? [] : runLines(turn, options.runs, questions, whoIs, options.running ?? []);
  const merged = mergeByTime([
    raised(consults.lines),
    raised(questionLines(questions, whoIs)),
    raised(noteLines(turn.conversation, turn)),
    raised(runs),
  ]);
  return { lines: groupLines(merged, false), waiting: consults.waiting };
}

/** Whether `line` shares the face and name of `above`, the line drawn just before it. */
function sharesFace(above: TalkLine | undefined, line: Draft): boolean {
  return above?.type === 'say' && line.type === 'say'
    && speakerKey(above.speaker) === speakerKey(line.speaker)
    && verbKey(above.verb) === verbKey(line.verb)
    && above.outcome === line.outcome
    && workKey(above.work) === workKey(line.work)
    && Math.abs(line.at - above.at) <= TALK_GROUP_MS;
}

/**
 * The lines in the order given, each `say` line grouped under the one drawn above it when they
 * share a face; with `threadFaces` the first line of a consult thread keeps its own, where the
 * thread is named.
 */
function groupLines(drafts: readonly Draft[], threadFaces: boolean): TalkLine[] {
  const lines: TalkLine[] = [];
  for (const line of drafts) {
    const above = lines[lines.length - 1];
    lines.push(line.type === 'note' ? line : { ...line, grouped: !(threadFaces && line.thread?.first === true) && sharesFace(above, line) });
  }
  return lines;
}

/**
 * The talk newest first, as every timeline reads (the person's decision): the latest line on
 * top, the agents still answering above it, and the face and name on the top line of each run
 * of one speaker.
 */
export function newestFirstTalk(talk: Talk): Talk {
  return { lines: groupLines(talk.lines.toReversed(), true), waiting: talk.waiting };
}
