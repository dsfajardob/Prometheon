import type {
  AgentAttribution, AgentDecisionRecord, AnswerQuestionsRequest, AnswerQuestionsResponse, CardId, QuestionAnswerInput,
  QuestionAnswerMode, QuestionAnsweredBy, SessionDecisionsResponse, SessionId, SessionQuestionsResponse, UserQuestion,
} from '@prometheon/contracts';
import { findSecretPatternMatches } from './secretScan';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNumber, expectRecord, expectString, expectStringArray, fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';

/** The question routes of a session: its questions, one card's, the agents' own decisions, and the two answer routes. */
export interface QuestionApiClient {
  readonly listQuestions: (sessionId: SessionId) => Promise<SessionQuestionsResponse>;
  readonly listCardQuestions: (sessionId: SessionId, cardId: CardId) => Promise<SessionQuestionsResponse>;
  readonly listDecisions: (sessionId: SessionId) => Promise<SessionDecisionsResponse>;
  readonly answerQuestions: (sessionId: SessionId, request: AnswerQuestionsRequest) => Promise<AnswerQuestionsResponse>;
  readonly answerCardQuestions: (sessionId: SessionId, cardId: CardId, request: AnswerQuestionsRequest) => Promise<AnswerQuestionsResponse>;
}

const ANSWER_MODES: readonly QuestionAnswerMode[] = ['choice', 'free_text', 'default', 'you_decide'];
const ANSWERED_BY: readonly QuestionAnsweredBy[] = ['human', 'orchestrator', 'default_fallback'];

function parseOneOf<T extends string>(values: readonly T[], value: unknown, field: string): T {
  const found = values.find((known) => known === value);
  if (found === undefined) throw new Error(`${field} must be one of ${values.join(', ')}`);
  return found;
}

/** Absent stays absent (undefined), null stays null, anything else must parse. */
function optional<T>(rec: Record<string, unknown>, key: string, field: string, parse: (value: unknown, at: string) => T): T | null | undefined {
  const value = rec[key];
  return value === undefined || value === null ? value : parse(value, `${field}.${key}`);
}

function parseAttribution(value: unknown, field: string): AgentAttribution {
  const rec = expectRecord(value, field);
  const attribution: AgentAttribution = {
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    agent_name: expectString(rec['agent_name'], `${field}.agent_name`),
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    harness_display_name: expectString(rec['harness_display_name'], `${field}.harness_display_name`),
  };
  const modelId = optional(rec, 'model_id', field, expectString); if (modelId !== undefined) attribution.model_id = modelId;
  return attribution;
}

/** One stored question: an answer of the question routes or the `question` of a live question event. */
export function parseUserQuestion(value: unknown, field: string = 'UserQuestion'): UserQuestion {
  const rec = expectRecord(value, field);
  const question: UserQuestion = {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    invocation_id: expectString(rec['invocation_id'], `${field}.invocation_id`),
    round_number: expectNumber(rec['round_number'], `${field}.round_number`),
    dedup_key: expectString(rec['dedup_key'], `${field}.dedup_key`),
    prompt_text: expectString(rec['prompt_text'], `${field}.prompt_text`),
    rationale: expectString(rec['rationale'], `${field}.rationale`),
    choices: expectStringArray(rec['choices'], `${field}.choices`),
    default_answer: expectString(rec['default_answer'], `${field}.default_answer`),
    asked_at_utc_ms: expectNumber(rec['asked_at_utc_ms'], `${field}.asked_at_utc_ms`),
  };
  const cardId = optional(rec, 'card_id', field, expectString); if (cardId !== undefined) question.card_id = cardId;
  const answer = optional(rec, 'answer', field, expectString); if (answer !== undefined) question.answer = answer;
  const mode = optional(rec, 'answer_mode', field, (v, at) => parseOneOf(ANSWER_MODES, v, at)); if (mode !== undefined) question.answer_mode = mode;
  const by = optional(rec, 'answered_by', field, (v, at) => parseOneOf(ANSWERED_BY, v, at)); if (by !== undefined) question.answered_by = by;
  const reason = optional(rec, 'answer_reason', field, expectString); if (reason !== undefined) question.answer_reason = reason;
  const attribution = optional(rec, 'attribution', field, parseAttribution); if (attribution !== undefined) question.attribution = attribution;
  const answeredAt = optional(rec, 'answered_at_utc_ms', field, expectNumber); if (answeredAt !== undefined) question.answered_at_utc_ms = answeredAt;
  const askMore = optional(rec, 'ask_more', field, expectBoolean); if (askMore !== undefined) question.ask_more = askMore;
  return question;
}

/** Pending means nobody answered it yet: `answered_by` is absent. */
export function isQuestionPending(question: UserQuestion): boolean {
  return question.answered_by === undefined || question.answered_by === null;
}

export function parseAgentDecisionRecord(value: unknown, field: string = 'AgentDecisionRecord'): AgentDecisionRecord {
  const rec = expectRecord(value, field);
  const decision: AgentDecisionRecord = {
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    invocation_id: expectString(rec['invocation_id'], `${field}.invocation_id`),
    summary: expectString(rec['summary'], `${field}.summary`),
    decided_at_utc_ms: expectNumber(rec['decided_at_utc_ms'], `${field}.decided_at_utc_ms`),
  };
  const cardId = optional(rec, 'card_id', field, expectString); if (cardId !== undefined) decision.card_id = cardId;
  const rationale = optional(rec, 'rationale', field, expectString); if (rationale !== undefined) decision.rationale = rationale;
  return decision;
}

function parseQuestionList(value: unknown, field: string): UserQuestion[] {
  return expectArray(value, field).map((item, index) => parseUserQuestion(item, `${field}[${String(index)}]`));
}

export function parseSessionQuestionsResponse(value: unknown, field: string = 'SessionQuestionsResponse'): SessionQuestionsResponse {
  return { questions: parseQuestionList(expectRecord(value, field)['questions'], `${field}.questions`) };
}

export function parseSessionDecisionsResponse(value: unknown, field: string = 'SessionDecisionsResponse'): SessionDecisionsResponse {
  const decisions = expectArray(expectRecord(value, field)['decisions'], `${field}.decisions`);
  return { decisions: decisions.map((item, index) => parseAgentDecisionRecord(item, `${field}.decisions[${String(index)}]`)) };
}

export function parseAnswerQuestionsResponse(value: unknown, field: string = 'AnswerQuestionsResponse'): AnswerQuestionsResponse {
  const rec = expectRecord(value, field);
  return { answered: parseQuestionList(rec['answered'], `${field}.answered`), pending: expectNumber(rec['pending'], `${field}.pending`) };
}

const JSON_HEADERS: Record<string, string> = { 'Content-Type': 'application/json' };

export function createQuestionApiClient(baseUrl: string): QuestionApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const sessionUrl = (sessionId: SessionId): string => `${base}/api/sessions/${encodeURIComponent(sessionId)}`;
  const cardUrl = (sessionId: SessionId, cardId: CardId): string => `${sessionUrl(sessionId)}/cards/${encodeURIComponent(cardId)}`;
  const post = (url: string, request: AnswerQuestionsRequest): Promise<AnswerQuestionsResponse> =>
    fetchJson(url, { method: 'POST', headers: JSON_HEADERS, body: JSON.stringify(request) }, (raw) => parseAnswerQuestionsResponse(raw));
  return {
    listQuestions: (sessionId) => fetchJson(`${sessionUrl(sessionId)}/questions`, { method: 'GET' }, (raw) => parseSessionQuestionsResponse(raw)),
    listCardQuestions: (sessionId, cardId) =>
      fetchJson(`${cardUrl(sessionId, cardId)}/questions`, { method: 'GET' }, (raw) => parseSessionQuestionsResponse(raw)),
    listDecisions: (sessionId) => fetchJson(`${sessionUrl(sessionId)}/decisions`, { method: 'GET' }, (raw) => parseSessionDecisionsResponse(raw)),
    answerQuestions: (sessionId, request) => post(`${sessionUrl(sessionId)}/questions/answer`, request),
    answerCardQuestions: (sessionId, cardId, request) => post(`${cardUrl(sessionId, cardId)}/questions/answer`, request),
  };
}

/** `QUESTION_TEXT_MAX_CHARS` of the contract (counted in code points, as Rust's `str::chars`). */
const ANSWER_MAX_CHARS = 2_000;

export interface FakeQuestionSeed {
  readonly questions?: readonly UserQuestion[];
  readonly decisions?: readonly AgentDecisionRecord[];
  /** Sessions that have ended: their answer routes answer 409. */
  readonly endedSessions?: readonly SessionId[];
  readonly now?: () => number;
}

/** A refusal as the real client throws it from the daemon's error body. */
function refuse(status: number, sentence: string, field?: string, code: string = 'invalid_answer'): never {
  throw new Spec002ApiError(status, sentence, field === undefined ? [] : [{ field, code, message: sentence }]);
}

/** The stored text of a person's answer, or the 400 the daemon gives an answer that breaks its mode. */
function answerText(question: UserQuestion, input: QuestionAnswerInput, field: string): string | null {
  const text = input.answer ?? null;
  switch (input.mode) {
    case 'choice':
      return text !== null && question.choices.includes(text) ? text : refuse(400, `The answer to '${question.id}' must be one of its choices, word for word`, field);
    case 'free_text':
      return text !== null && text.trim() !== '' && Array.from(text).length <= ANSWER_MAX_CHARS
        ? text : refuse(400, `The answer to '${question.id}' must not be empty and at most ${String(ANSWER_MAX_CHARS)} characters long`, field);
    case 'default':
      return text === null ? question.default_answer : refuse(400, `An answer that takes the default of '${question.id}' carries no text`, field);
    case 'you_decide':
      return text === null ? null : refuse(400, `An answer that leaves '${question.id}' to the agent carries no text`, field);
    default:
      return input.mode satisfies never;
  }
}

/**
 * A client that answers as the daemon does, from questions held in memory: all of a request or
 * none of it is written; 404 an unknown question (or one of another card on the card route), 409
 * one already answered or an ended session, 400 an answer that breaks its mode or `ask_more` on
 * the card route, 422 a secret, with the field named.
 */
export function createFakeQuestionApiClient(seed: FakeQuestionSeed = {}): QuestionApiClient {
  let questions: readonly UserQuestion[] = [...(seed.questions ?? [])];
  const now = seed.now ?? Date.now;
  const ofSession = (sessionId: SessionId): UserQuestion[] => questions.filter((q) => q.session_id === sessionId);
  const answer =(sessionId: SessionId, cardId: CardId | null, request: AnswerQuestionsRequest): AnswerQuestionsResponse => {
    if (seed.endedSessions?.includes(sessionId) === true) refuse(409, `Session '${sessionId}' has ended and takes no more answers`);
    if (cardId !== null && request.ask_more === true) refuse(400, 'Only the questions of a turn itself can ask for more', 'ask_more');
    const covered = ofSession(sessionId).filter((q) => cardId === null || q.card_id === cardId);
    const written = new Map<string, UserQuestion>();
    const write = (question: UserQuestion, mode: QuestionAnswerMode, text: string | null): void => {
      const askMore = request.ask_more === true && (question.card_id ?? null) === null;
      written.set(question.id, {
        ...question, ...(text !== null ? { answer: text } : {}), answer_mode: mode, answered_by: 'human', answered_at_utc_ms: now(),
        ...(askMore ? { ask_more: true } : {}),
      });
    };
    (request.answers ?? []).forEach((input, index) => {
      const at = `answers[${String(index)}].answer`;
      const question = covered.find((q) => q.id === input.question_id) ?? refuse(404, `Question '${input.question_id}' not found`);
      if (!isQuestionPending(question) || written.has(question.id)) refuse(409, `Question '${question.id}' is already answered`);
      const text = answerText(question, input, at);
      if (text !== null && findSecretPatternMatches(text).length > 0) {
        refuse(422, `Field '${at}' contains forbidden secret/API-key pattern; Prometheon enforces a zero-credential policy`, at, 'forbidden_secret');
      }
      write(question, input.mode, text);
    });
    if (request.you_decide_rest === true) {
      for (const question of covered) if (isQuestionPending(question) && !written.has(question.id)) write(question, 'you_decide', null);
    }
    questions = questions.map((q) => written.get(q.id) ?? q);
    return { answered: [...written.values()], pending: ofSession(sessionId).filter(isQuestionPending).length };
  };
  // The promise is refused with whatever `answer` throws, as a refused POST is.
  const attempt = <T>(run: () => T): Promise<T> => new Promise((resolve) => { resolve(run()); });
  return {
    listQuestions: (sessionId) => Promise.resolve({ questions: ofSession(sessionId) }),
    listCardQuestions: (sessionId, cardId) => Promise.resolve({ questions: ofSession(sessionId).filter((q) => q.card_id === cardId) }),
    listDecisions: (sessionId) => Promise.resolve({ decisions: (seed.decisions ?? []).filter((d) => d.session_id === sessionId) }),
    answerQuestions: (sessionId, request) => attempt(() => answer(sessionId, null, request)),
    answerCardQuestions: (sessionId, cardId, request) => attempt(() => answer(sessionId, cardId, request)),
  };
}
