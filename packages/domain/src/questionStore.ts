import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { AnswerQuestionsRequest, AnswerQuestionsResponse, CardId, SessionId, TurnId, UserQuestion } from '@prometheon/contracts';
import { isQuestionPending, parseUserQuestion, type QuestionApiClient } from './questionApiClient';
import type { DurableEventFrame, EventStreamClient, SessionStreamHandle } from './eventStreamClient';
import { Spec002ApiError } from './wireHelpers';

/**
 * Why the daemon refused an answer, so a screen can tell the cases apart: `not_found` (404, a
 * question it does not know), `conflict` (409, answered meanwhile or the session has ended),
 * `invalid` (400, an answer that breaks its mode), `secret` (422, `field` names the answer) and
 * `failed` (anything else, the daemon not reached included).
 */
export type QuestionRefusalKind = 'not_found' | 'conflict' | 'invalid' | 'secret' | 'failed';

export interface QuestionRefusal {
  readonly kind: QuestionRefusalKind;
  /** The daemon's own sentence. */
  readonly detail: string;
  /** The request field the daemon named (`answers[0].answer`), if any. */
  readonly field: string | null;
  /** The card whose route refused; null for the session's own route. */
  readonly cardId: CardId | null;
}

/** The questions of one watched session. */
export interface QuestionSessionState {
  /** Pending and answered, each id once, oldest first. */
  readonly questions: readonly UserQuestion[];
  /** False until the session's stored questions were listed. */
  readonly loaded: boolean;
  /** Why the list failed, if it did. */
  readonly error: string | null;
  /** The last answer that was refused; cleared when the next one is sent. */
  readonly refusal: QuestionRefusal | null;
}

/** The part of a session stream frame the questions read. */
export type QuestionEventFrame = Pick<DurableEventFrame, 'stream' | 'eventType' | 'event'>;

export interface QuestionStoreState {
  readonly sessions: Readonly<Record<SessionId, QuestionSessionState>>;
  /**
   * Holds the session's questions while it is watched: the first watcher opens its stream and
   * lists them. Each watcher calls the release it got; after the last one the stream is closed
   * and nothing of the session is kept.
   */
  readonly watchSession: (client: QuestionApiClient, stream: Pick<EventStreamClient, 'openSessionStream'>, sessionId: SessionId) => () => void;
  /** Takes a frame: the question of a `question_asked` or `question_answered` of a watched session is merged; anything else is ignored. */
  readonly applyFrame: (frame: QuestionEventFrame) => void;
  /** Answers through the session's route; null when refused (see the session's `refusal`). */
  readonly answerQuestions: (client: QuestionApiClient, sessionId: SessionId, request: AnswerQuestionsRequest) => Promise<AnswerQuestionsResponse | null>;
  /** Answers through one card's route; null when refused (see the session's `refusal`). */
  readonly answerCardQuestions: (
    client: QuestionApiClient, sessionId: SessionId, cardId: CardId, request: AnswerQuestionsRequest,
  ) => Promise<AnswerQuestionsResponse | null>;
}

const EMPTY_QUESTIONS: readonly UserQuestion[] = Object.freeze([]);
const EMPTY_SESSION: QuestionSessionState = { questions: EMPTY_QUESTIONS, loaded: false, error: null, refusal: null };
const REFUSAL_KINDS: Readonly<Record<number, QuestionRefusalKind>> = { 400: 'invalid', 404: 'not_found', 409: 'conflict', 422: 'secret' };

const byAskedThenId = (a: UserQuestion, b: UserQuestion): number =>
  a.asked_at_utc_ms - b.asked_at_utc_ms || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

/**
 * `base` with `incoming` merged by id. A question is asked once and answered once, so the only
 * change it can go through is from pending to answered: whatever arrives later, an answered one
 * is never taken back to pending. `base` itself when nothing changed.
 */
export function mergeQuestions(base: readonly UserQuestion[], incoming: readonly UserQuestion[]): readonly UserQuestion[] {
  const byId = new Map(base.map((q) => [q.id, q]));
  let changed = false;
  for (const question of incoming) {
    const known = byId.get(question.id);
    if (known === undefined || (isQuestionPending(known) && !isQuestionPending(question))) {
      byId.set(question.id, question);
      changed = true;
    }
  }
  return changed ? [...byId.values()].sort(byAskedThenId) : base;
}

/** The question a live question event carries, or null: another event, an older daemon's event without it, or a refused record. */
function questionOfFrame(frame: QuestionEventFrame): UserQuestion | null {
  if (frame.stream !== 'session' || (frame.eventType !== 'question_asked' && frame.eventType !== 'question_answered')) return null;
  const raw = frame.event['question'];
  if (raw === undefined || raw === null) return null;
  try {
    return parseUserQuestion(raw, `${frame.eventType}.question`);
  } catch {
    return null;
  }
}

function refusalOf(err: unknown, cardId: CardId | null): QuestionRefusal {
  if (err instanceof Spec002ApiError) {
    return { kind: REFUSAL_KINDS[err.status] ?? 'failed', detail: err.detail, field: err.fields[0]?.field ?? null, cardId };
  }
  return { kind: 'failed', detail: err instanceof Error ? err.message : 'The answer could not be sent.', field: null, cardId };
}

export function createQuestionStore(): UseBoundStore<StoreApi<QuestionStoreState>> {
  return create<QuestionStoreState>((set, get) => {
    // Outside the state: one stream per watched session, closed with its last watcher.
    const watches = new Map<SessionId, { count: number; readonly handle: SessionStreamHandle }>();
    const update = (sessionId: SessionId, next: (session: QuestionSessionState) => QuestionSessionState): void => {
      set((state) => {
        const session = state.sessions[sessionId];
        if (session === undefined) return state;
        const changed = next(session);
        return changed === session ? state : { sessions: { ...state.sessions, [sessionId]: changed } };
      });
    };
    const merge = (sessionId: SessionId, incoming: readonly UserQuestion[]): void => {
      update(sessionId, (session) => {
        const questions = mergeQuestions(session.questions, incoming);
        return questions === session.questions ? session : { ...session, questions };
      });
    };
    const load = async (client: QuestionApiClient, sessionId: SessionId): Promise<void> => {
      try {
        const { questions } = await client.listQuestions(sessionId);
        update(sessionId, (session) => ({ ...session, questions: mergeQuestions(session.questions, questions), loaded: true, error: null }));
      } catch (err: unknown) {
        update(sessionId, (session) => ({ ...session, error: err instanceof Error ? err.message : 'The questions could not be listed.' }));
      }
    };
    const answer = async (
      sessionId: SessionId, cardId: CardId | null, post: () => Promise<AnswerQuestionsResponse>,
    ): Promise<AnswerQuestionsResponse | null> => {
      update(sessionId, (session) => (session.refusal === null ? session : { ...session, refusal: null }));
      try {
        const response = await post();
        merge(sessionId, response.answered);
        return response;
      } catch (err: unknown) {
        update(sessionId, (session) => ({ ...session, refusal: refusalOf(err, cardId) }));
        return null;
      }
    };

    return {
      sessions: {},

      watchSession: (client, stream, sessionId) => {
        const held = watches.get(sessionId);
        if (held === undefined) {
          set((state) => ({ sessions: { ...state.sessions, [sessionId]: EMPTY_SESSION } }));
          const handle = stream.openSessionStream(sessionId, {
            onEvent: (frame) => { get().applyFrame(frame); },
            // Events missed while the stream lagged are read back from the list.
            onLagged: () => { void load(client, sessionId); },
          });
          watches.set(sessionId, { count: 1, handle });
          void load(client, sessionId);
        } else {
          held.count += 1;
        }
        let released = false;
        return () => {
          const watch = watches.get(sessionId);
          if (released || watch === undefined) return;
          released = true;
          watch.count -= 1;
          if (watch.count > 0) return;
          watches.delete(sessionId);
          watch.handle.close();
          set((state) => ({ sessions: Object.fromEntries(Object.entries(state.sessions).filter(([id]) => id !== sessionId)) }));
        };
      },

      applyFrame: (frame) => {
        const question = questionOfFrame(frame);
        if (question !== null) merge(question.session_id, [question]);
      },

      answerQuestions: (client, sessionId, request) => answer(sessionId, null, () => client.answerQuestions(sessionId, request)),
      answerCardQuestions: (client, sessionId, cardId, request) =>
        answer(sessionId, cardId, () => client.answerCardQuestions(sessionId, cardId, request)),
    };
  });
}

export const useQuestionStore: UseBoundStore<StoreApi<QuestionStoreState>> = createQuestionStore();

/** What the screens read of a session's questions, computed once per list. */
export interface QuestionIndex {
  /** Every question of each card, oldest first. */
  readonly byCard: ReadonlyMap<CardId, readonly UserQuestion[]>;
  /** Every question of each turn that belongs to no card (the turn's own), oldest first. */
  readonly byTurn: ReadonlyMap<TurnId, readonly UserQuestion[]>;
  readonly pendingByCard: Readonly<Record<CardId, number>>;
  /** Pending questions of each turn that belong to no card. */
  readonly pendingByTurn: Readonly<Record<TurnId, number>>;
  readonly pendingTotal: number;
  /** The oldest pending question, for a "jump to it" action. */
  readonly firstPending: UserQuestion | null;
}

const INDEXES = new WeakMap<readonly UserQuestion[], QuestionIndex>();

/** Pure; the same list gives the same index object (and the same arrays in it). */
export function indexQuestions(questions: readonly UserQuestion[]): QuestionIndex {
  const cached = INDEXES.get(questions);
  if (cached !== undefined) return cached;
  const byCard = new Map<CardId, UserQuestion[]>();
  const byTurn = new Map<TurnId, UserQuestion[]>();
  const pendingByCard: Record<CardId, number> = {};
  const pendingByTurn: Record<TurnId, number> = {};
  let pendingTotal = 0;
  let firstPending: UserQuestion | null = null;
  for (const question of questions) {
    const cardId = question.card_id ?? null;
    const groups = cardId === null ? byTurn : byCard;
    const counts = cardId === null ? pendingByTurn : pendingByCard;
    const key = cardId ?? question.turn_id;
    const group = groups.get(key);
    if (group === undefined) groups.set(key, [question]);
    else group.push(question);
    if (isQuestionPending(question)) {
      counts[key] = (counts[key] ?? 0) + 1;
      pendingTotal += 1;
      firstPending ??= question;
    }
  }
  const index: QuestionIndex = { byCard, byTurn, pendingByCard, pendingByTurn, pendingTotal, firstPending };
  INDEXES.set(questions, index);
  return index;
}

const indexOf = (state: QuestionStoreState, sessionId: SessionId): QuestionIndex =>
  indexQuestions(state.sessions[sessionId]?.questions ?? EMPTY_QUESTIONS);

// Selectors: each returns the same object while the session's question list is unchanged.
export function selectQuestionSession(sessionId: SessionId): (state: QuestionStoreState) => QuestionSessionState | undefined {
  return (state: QuestionStoreState): QuestionSessionState | undefined => state.sessions[sessionId];
}
export function selectSessionQuestions(sessionId: SessionId): (state: QuestionStoreState) => readonly UserQuestion[] {
  return (state: QuestionStoreState): readonly UserQuestion[] => state.sessions[sessionId]?.questions ?? EMPTY_QUESTIONS;
}
export function selectCardQuestions(sessionId: SessionId, cardId: CardId): (state: QuestionStoreState) => readonly UserQuestion[] {
  return (state: QuestionStoreState): readonly UserQuestion[] => indexOf(state, sessionId).byCard.get(cardId) ?? EMPTY_QUESTIONS;
}
/** The questions of a turn that belong to no card. */
export function selectTurnQuestions(sessionId: SessionId, turnId: TurnId): (state: QuestionStoreState) => readonly UserQuestion[] {
  return (state: QuestionStoreState): readonly UserQuestion[] => indexOf(state, sessionId).byTurn.get(turnId) ?? EMPTY_QUESTIONS;
}
export function selectPendingByCard(sessionId: SessionId): (state: QuestionStoreState) => Readonly<Record<CardId, number>> {
  return (state: QuestionStoreState): Readonly<Record<CardId, number>> => indexOf(state, sessionId).pendingByCard;
}
/** Pending questions of each turn that belong to no card. */
export function selectPendingByTurn(sessionId: SessionId): (state: QuestionStoreState) => Readonly<Record<TurnId, number>> {
  return (state: QuestionStoreState): Readonly<Record<TurnId, number>> => indexOf(state, sessionId).pendingByTurn;
}
export function selectPendingTotal(sessionId: SessionId): (state: QuestionStoreState) => number {
  return (state: QuestionStoreState): number => indexOf(state, sessionId).pendingTotal;
}
export function selectFirstPendingQuestion(sessionId: SessionId): (state: QuestionStoreState) => UserQuestion | null {
  return (state: QuestionStoreState): UserQuestion | null => indexOf(state, sessionId).firstPending;
}
