import type {
  CardDiffResponse, ChangeSetCommit, ChangeSetDiffState, ChangeSetEntry, ChangeSetId, ChangeSetRecord, DiffLinesResponse, NewReviewComment,
  ReviewComment, ReviewCommentId, ReviewCommentPatch, SessionId, TurnId,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  expectStringArray, fetchJson, fetchVoid, normalizeBaseUrl,
} from './wireHelpers';
import { parseCardDiffResponse, parseDiffLinesResponse, parseDiffSummary, parseReviewComment } from './spec003ApiClient';

/** What a step without a card put on the session branch: read only, the daemon starts no Git for it. */
export interface ChangeSetsApiClient {
  /** `GET /api/sessions/{id}/change-sets?turn_id=&round=`: the turn's change sets of that round, oldest first. */
  readonly listChangeSets: (sessionId: SessionId, turnId: TurnId, round: number) => Promise<readonly ChangeSetEntry[]>;
  /** `GET /api/sessions/{id}/change-sets/{change_set_id}/diff`: the stored, masked diff; a 404 says it is no longer kept. */
  readonly getChangeSetDiff: (sessionId: SessionId, changeSetId: ChangeSetId) => Promise<CardDiffResponse>;
  /**
   * `POST …/change-sets/{change_set_id}/diff/lines?path=&commit=&start=&count=`: a window of one of its files at the
   * commit its diff starts or ends at, read from Git (so a POST; it writes nothing). A binary file, a link or a file
   * over the cap answers 409 with one sentence.
   */
  readonly getChangeSetDiffLines?: (
    sessionId: SessionId, changeSetId: ChangeSetId, query: { readonly path: string; readonly commit: string }, start: number, count: number,
  ) => Promise<DiffLinesResponse>;
  /** `GET /api/sessions/{id}/turns/{turn_id}/comments?round=`: the review comments on the step's change in that round. */
  readonly listStepComments: (sessionId: SessionId, turnId: TurnId, round: number) => Promise<readonly ReviewComment[]>;
  /** `POST …/comments?round=`: a new Draft on a commit one of the step's change sets of that round ends at. */
  readonly createStepComment: (sessionId: SessionId, turnId: TurnId, round: number, comment: NewReviewComment) => Promise<ReviewComment>;
  /** `PATCH …/comments/{comment_id}?round=`: its text, or Open and Resolved. */
  readonly updateStepComment: (
    sessionId: SessionId, turnId: TurnId, round: number, commentId: ReviewCommentId, patch: ReviewCommentPatch,
  ) => Promise<ReviewComment>;
  /** `DELETE …/comments/{comment_id}?round=`. */
  readonly deleteStepComment: (sessionId: SessionId, turnId: TurnId, round: number, commentId: ReviewCommentId) => Promise<void>;
}

const DIFF_STATES: readonly ChangeSetDiffState[] = ['stored', 'cut', 'unavailable'];

function parseCommit(value: unknown, field: string): ChangeSetCommit {
  const rec = expectRecord(value, field);
  return {
    sha: expectString(rec['sha'], `${field}.sha`),
    subject: expectString(rec['subject'], `${field}.subject`),
    author: expectString(rec['author'], `${field}.author`),
    committed_at_utc_ms: expectNumber(rec['committed_at_utc_ms'], `${field}.committed_at_utc_ms`),
  };
}

export function parseChangeSetRecord(value: unknown, field: string = 'ChangeSetRecord'): ChangeSetRecord {
  const rec = expectRecord(value, field);
  const diff = DIFF_STATES.find((s) => s === rec['diff']);
  if (diff === undefined) throw new Error(`${field}.diff is not a known diff state`);
  const text = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    id: text('id'), session_id: text('session_id'), turn_id: text('turn_id'),
    round: expectNumber(rec['round'], `${field}.round`), attempt: expectNumber(rec['attempt'], `${field}.attempt`),
    run_scope: expectNullableString(rec['run_scope'], `${field}.run_scope`), run_id: text('run_id'),
    folder_id: text('folder_id'), branch: text('branch'), base_sha: text('base_sha'), head_sha: text('head_sha'),
    review_base_sha: text('review_base_sha'),
    node_ids: expectStringArray(rec['node_ids'], `${field}.node_ids`),
    last_node_id: expectNullableString(rec['last_node_id'], `${field}.last_node_id`),
    commits: expectArray(rec['commits'], `${field}.commits`).map((c, i) => parseCommit(c, `${field}.commits[${String(i)}]`)),
    commit_count: expectNumber(rec['commit_count'], `${field}.commit_count`),
    summary: parseDiffSummary(rec['summary'], `${field}.summary`),
    files_left_out: expectNullableNumber(rec['files_left_out'], `${field}.files_left_out`),
    diff,
    diff_note: expectNullableString(rec['diff_note'], `${field}.diff_note`),
    secrets_removed: expectNullableNumber(rec['secrets_removed'], `${field}.secrets_removed`),
    recorded_at_utc_ms: expectNumber(rec['recorded_at_utc_ms'], `${field}.recorded_at_utc_ms`),
  };
}

export function parseChangeSetsResponse(value: unknown): readonly ChangeSetEntry[] {
  const list = expectArray(expectRecord(value, 'ChangeSetsResponse')['change_sets'], 'ChangeSetsResponse.change_sets');
  return list.map((v, i): ChangeSetEntry => {
    const at = `ChangeSetsResponse.change_sets[${String(i)}]`;
    const rec = expectRecord(v, at);
    const back = rec['taken_back'];
    return {
      record: parseChangeSetRecord(rec['record'], `${at}.record`),
      delivery_id: expectNullableString(rec['delivery_id'], `${at}.delivery_id`),
      taken_back: back == null ? null : expectBoolean(back, `${at}.taken_back`),
    };
  });
}

export function createChangeSetsApiClient(baseUrl: string): ChangeSetsApiClient {
  const sessions = `${normalizeBaseUrl(baseUrl)}/api/sessions`;
  const comments = (sessionId: SessionId, turnId: TurnId, round: number, commentId?: ReviewCommentId): string =>
    `${sessions}/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}/comments`
    + `${commentId === undefined ? '' : `/${encodeURIComponent(commentId)}`}?round=${String(round)}`;
  const send = (method: 'POST' | 'PATCH', body: unknown): RequestInit =>
    ({ method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const one = (raw: unknown): ReviewComment => parseReviewComment(raw, 'ReviewComment');
  return {
    listChangeSets(sessionId, turnId, round) {
      const qs = new URLSearchParams({ turn_id: turnId, round: String(round) });
      return fetchJson(`${sessions}/${encodeURIComponent(sessionId)}/change-sets?${qs.toString()}`, { method: 'GET' }, parseChangeSetsResponse);
    },
    getChangeSetDiff(sessionId, changeSetId) {
      const url = `${sessions}/${encodeURIComponent(sessionId)}/change-sets/${encodeURIComponent(changeSetId)}/diff`;
      return fetchJson(url, { method: 'GET' }, (raw) => parseCardDiffResponse(raw));
    },
    getChangeSetDiffLines(sessionId, changeSetId, query, start, count) {
      const qs = new URLSearchParams({ path: query.path, commit: query.commit, start: String(start), count: String(count) });
      const url = `${sessions}/${encodeURIComponent(sessionId)}/change-sets/${encodeURIComponent(changeSetId)}/diff/lines?${qs.toString()}`;
      return fetchJson(url, { method: 'POST' }, (raw) => parseDiffLinesResponse(raw, 'DiffLinesResponse'));
    },
    listStepComments(sessionId, turnId, round) {
      return fetchJson(comments(sessionId, turnId, round), { method: 'GET' }, (raw) =>
        expectArray(raw, 'ReviewComment[]').map((c, i) => parseReviewComment(c, `ReviewComment[${String(i)}]`)));
    },
    createStepComment(sessionId, turnId, round, comment) {
      return fetchJson(comments(sessionId, turnId, round), send('POST', comment), one);
    },
    updateStepComment(sessionId, turnId, round, commentId, patch) {
      return fetchJson(comments(sessionId, turnId, round, commentId), send('PATCH', patch), one);
    },
    deleteStepComment(sessionId, turnId, round, commentId) {
      return fetchVoid(comments(sessionId, turnId, round, commentId), { method: 'DELETE' });
    },
  };
}
