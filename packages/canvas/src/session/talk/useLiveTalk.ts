import { useEffect, useState } from 'react';
import type { SessionId, TurnId } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { DurableEventFrame } from '@prometheon/domain';
import type { LiveAsking, LiveTalkMessage, TalkLive } from './talkModel';

/** A live message or asking with the step its frame named (`null`: the frame named none). */
interface Scoped<T> {
  readonly turnId: TurnId | null;
  readonly item: T;
}

export interface LiveTalkState {
  readonly sessionId: SessionId;
  readonly messages: readonly Scoped<LiveTalkMessage>[];
  readonly asking: readonly Scoped<LiveAsking & { readonly consultInvocationId: string | null }>[];
  /** Counts the consult frames, so the stored talk is read again at once. */
  readonly tick: number;
}

/** How many live messages a view keeps: the stored ones replace them within seconds. */
const KEPT = 50;

export const emptyLiveTalk = (sessionId: SessionId): LiveTalkState => ({ sessionId, messages: [], asking: [], tick: 0 });

function text(event: Readonly<Record<string, unknown>>, key: string): string | null {
  const value = event[key];
  return typeof value === 'string' && value.length > 0 ? value : null;
}

/** One frame of the session stream applied to what Talk saw go by; any other frame changes nothing. */
export function applyLiveTalkFrame(prev: LiveTalkState, frame: DurableEventFrame): LiveTalkState {
  if (frame.stream !== 'session') return prev;
  const kind = frame.eventType;
  const ev = frame.event;
  if (kind === 'invocation_finished') {
    const id = text(ev, 'invocation_id') ?? frame.invocation_id;
    const asking = prev.asking.filter((a) => id === null || a.item.consultInvocationId !== id);
    return asking.length === prev.asking.length ? prev : { ...prev, asking };
  }
  const asked = kind === 'consult_asked' || kind === 'consult.asked';
  if (!asked && kind !== 'consult_answered' && kind !== 'consult.answered') return prev;
  const from = text(ev, 'from_node');
  const to = text(ev, 'to_node');
  const conversationId = text(ev, 'conversation_id') ?? '';
  const threadId = text(ev, 'thread_id') ?? '';
  if (from === null || to === null) return prev;
  const message: LiveTalkMessage = {
    seq: frame.seq, at: frame.ts_utc_ms, kind: asked ? 'question' : 'answer', conversationId, threadId, from, to,
    preview: typeof ev['preview'] === 'string' ? ev['preview'] : '',
  };
  const sameThread = (a: { readonly item: LiveAsking }): boolean => a.item.conversationId === conversationId && a.item.threadId === threadId;
  const messages = prev.messages.some((m) => m.item.seq === frame.seq) ? prev.messages : [...prev.messages, { turnId: frame.turn_id, item: message }].slice(-KEPT);
  const asking = asked
    ? [...prev.asking.filter((a) => !sameThread(a)), { turnId: frame.turn_id, item: { conversationId, threadId, to, consultInvocationId: text(ev, 'consult_invocation_id') } }]
    : prev.asking.filter((a) => !sameThread(a));
  return { ...prev, messages, asking, tick: prev.tick + 1 };
}

/** What a step's view takes of the live state: frames naming the step, and frames naming none whose conversation is the step's. */
export function liveTalkOf(state: LiveTalkState, turnId: TurnId, conversationIds: ReadonlySet<string>): TalkLive {
  const ours = (scoped: { readonly turnId: TurnId | null; readonly item: { readonly conversationId: string } }): boolean =>
    scoped.turnId === turnId || (scoped.turnId === null && conversationIds.has(scoped.item.conversationId));
  return {
    messages: state.messages.filter(ours).map((m) => m.item),
    asking: state.asking.filter(ours).map((a) => a.item),
  };
}

/**
 * What the session stream says about consults while the view is open: each question and answer
 * the moment it is written (from the frame's preview), and which questions are still being
 * answered. `tick` moves with every consult frame, so the stored talk is read again at once.
 */
export function useLiveTalk(sessionId: SessionId): LiveTalkState {
  const stream = useSessionStore((state) => state.eventStreamClient);
  const [state, setState] = useState<LiveTalkState>(() => emptyLiveTalk(sessionId));
  useEffect(() => {
    if (stream === null) return undefined;
    const handle = stream.openSessionStream(sessionId, {
      onEvent: (frame): void => {
        setState((prev) => applyLiveTalkFrame(prev.sessionId === sessionId ? prev : emptyLiveTalk(sessionId), frame));
      },
    });
    return (): void => { handle.close(); };
  }, [stream, sessionId]);
  return state.sessionId === sessionId ? state : emptyLiveTalk(sessionId);
}
