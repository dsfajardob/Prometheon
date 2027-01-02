import { describe, expect, it } from 'vitest';
import type { BoardColumn, CardId, OpenGate, SessionCard, SessionStatus } from '@prometheon/contracts';
import { cardChecksFailed, cardIsRunning, cardLight, cardNeedsYou, cardTakenBack } from './cardFacts';
import type { BoardFactsContext } from './types';

function makeCard(overrides: Partial<SessionCard> = {}): SessionCard {
  return {
    id: 'crd_1',
    session_id: 'ses_facts',
    code: 'K-1',
    title: 'A card',
    brief: '',
    column: 'Backlog',
    tags: [],
    depends_on_codes: [],
    author_name: 'You',
    round: 1,
    iteration: 1,
    max_iterations: 3,
    size: 'M',
    commits_count: 0,
    passed_qa_first_try: false,
    sent_back_count: 0,
    total_tokens: 0,
    updated_at_utc_ms: 1,
    ...overrides,
  };
}

function ctx(overrides: Partial<BoardFactsContext> = {}): BoardFactsContext {
  return { sessionStatus: 'Running', workedNow: null, pendingQuestions: {}, gateByCardId: new Map(), ...overrides };
}

const WORKED: ReadonlySet<CardId> = new Set(['crd_1']);
const OTHERS_WORKED: ReadonlySet<CardId> = new Set(['crd_other']);

type Row = readonly [
  column: BoardColumn,
  status: SessionStatus,
  worked: ReadonlySet<CardId> | null,
  stopped: boolean,
  qa: boolean,
  tone: string,
  label: string,
];

/** What the light says today, one row per branch (stage × session status × worked × stopped × QA). */
const LIGHTS: readonly Row[] = [
  ['Backlog', 'Running', null, false, false, 'idle', 'board.light.waiting'],
  ['Backlog', 'Paused', null, false, false, 'idle', 'board.light.waiting'],
  ['Backlog', 'Running', null, false, true, 'warning', 'board.light.qaNotPassed'],
  ['Backlog', 'Running', WORKED, false, false, 'running', 'board.light.working'],
  ['InProgress', 'Running', null, false, false, 'running', 'board.light.working'],
  ['InProgress', 'NeedsYou', null, false, false, 'running', 'board.light.working'],
  ['InProgress', 'Pausing', null, false, false, 'running', 'board.light.working'],
  ['InProgress', 'Running', WORKED, false, false, 'running', 'board.light.working'],
  ['InProgress', 'Running', OTHERS_WORKED, false, false, 'idle', 'board.light.idle'],
  ['InProgress', 'Paused', null, false, false, 'idle', 'board.light.notRunning'],
  ['InProgress', 'Completed', WORKED, false, false, 'idle', 'board.light.notRunning'],
  ['InProgress', 'Running', null, true, false, 'idle', 'board.light.stoppedPartWay'],
  ['InProgress', 'Running', WORKED, true, false, 'idle', 'board.light.stoppedPartWay'],
  ['InProgress', 'Running', null, false, true, 'warning', 'board.light.qaNotPassed'],
  ['InProgress', 'Running', WORKED, false, true, 'running', 'board.light.working'],
  ['ToTest', 'Running', null, false, false, 'running', 'board.light.checked'],
  ['ToTest', 'Running', WORKED, false, false, 'running', 'board.light.checked'],
  ['ToTest', 'Running', OTHERS_WORKED, false, false, 'idle', 'board.light.idle'],
  ['ToTest', 'Stopped', null, false, false, 'idle', 'board.light.notRunning'],
  ['ToTest', 'Running', null, true, false, 'idle', 'board.light.stoppedPartWay'],
  ['HumanReview', 'Running', null, false, false, 'warning', 'board.light.waitsForReview'],
  ['HumanReview', 'Paused', null, false, true, 'warning', 'board.light.qaNotPassed'],
  ['HumanReview', 'Running', WORKED, false, false, 'running', 'board.light.working'],
  ['Done', 'Running', null, false, false, 'success', 'session.done'],
  ['Done', 'Completed', null, false, true, 'success', 'session.done'],
  ['Done', 'Running', WORKED, false, false, 'running', 'board.light.working'],
  ['Blocked', 'Running', null, false, false, 'error', 'board.column.blocked'],
  ['Blocked', 'Failed', null, true, false, 'error', 'board.column.blocked'],
  ['Blocked', 'Running', null, false, true, 'warning', 'board.light.qaNotPassed'],
];

describe('cardLight (moved from BoardView, unchanged)', () => {
  it.each(LIGHTS)('%s · %s · worked %o · stopped %s · QA flag %s → %s %s', (column, status, worked, stopped, qa, tone, label) => {
    const card = makeCard({ column, ...(stopped ? { stopped_by: 'stop_now' } : {}), ...(qa ? { qa_not_passed_flag: true } : {}) });
    expect(cardLight(card, status, worked)).toEqual({ tone, label });
  });
});

describe('the State facts', () => {
  const gate: OpenGate = { gate_id: 'gat_1', session_id: 'ses_facts', kind: 'approve_card', version: 1, prompt: 'Review K-1', card_id: 'crd_1', opened_at_utc_ms: 1 };

  it('a card needs the person exactly for a pending question, an open gate, being Blocked, a chat return request or a Backlog chat draft', () => {
    expect(cardNeedsYou(makeCard({ column: 'InProgress' }), ctx())).toBe(false);
    expect(cardNeedsYou(makeCard({ column: 'InProgress' }), ctx({ pendingQuestions: { crd_1: 2 } }))).toBe(true);
    expect(cardNeedsYou(makeCard({ column: 'InProgress' }), ctx({ pendingQuestions: { crd_1: 0, crd_other: 1 } }))).toBe(false);
    expect(cardNeedsYou(makeCard({ column: 'HumanReview' }), ctx({ gateByCardId: new Map([['crd_1', gate]]) }))).toBe(true);
    expect(cardNeedsYou(makeCard({ column: 'HumanReview' }), ctx({ gateByCardId: new Map([['crd_other', gate]]) }))).toBe(false);
    expect(cardNeedsYou(makeCard({ column: 'InProgress', pending_chat_return: 'Wrong folder' }), ctx())).toBe(true);
    expect(cardNeedsYou(makeCard({ column: 'Blocked', pending_chat_return: '' }), ctx())).toBe(true);
    // A chat return request is only open while the card is out of the Backlog and not Done.
    expect(cardNeedsYou(makeCard({ column: 'Backlog', pending_chat_return: 'x' }), ctx())).toBe(false);
    expect(cardNeedsYou(makeCard({ column: 'Done', pending_chat_return: 'x' }), ctx())).toBe(false);
    expect(cardNeedsYou(makeCard({ column: 'Backlog', chat_draft: true }), ctx())).toBe(true);
    expect(cardNeedsYou(makeCard({ column: 'InProgress', chat_draft: true }), ctx())).toBe(false);
    // Human review with no gate open for the card is not a need by itself.
    expect(cardNeedsYou(makeCard({ column: 'HumanReview' }), ctx())).toBe(false);
    // A Blocked card (a failed one lands there) waits for the person, as the header counts it.
    expect(cardNeedsYou(makeCard({ column: 'Blocked', qa_not_passed_flag: true }), ctx())).toBe(true);
    expect(cardNeedsYou(makeCard({ column: 'Blocked' }), ctx())).toBe(true);
  });

  it('running follows the live light', () => {
    expect(cardIsRunning(makeCard({ column: 'InProgress' }), ctx())).toBe(true);
    expect(cardIsRunning(makeCard({ column: 'InProgress' }), ctx({ workedNow: OTHERS_WORKED }))).toBe(false);
    expect(cardIsRunning(makeCard({ column: 'Backlog' }), ctx({ workedNow: WORKED }))).toBe(true);
    expect(cardIsRunning(makeCard({ column: 'InProgress' }), ctx({ sessionStatus: 'Paused' }))).toBe(false);
    expect(cardIsRunning(makeCard({ column: 'Done' }), ctx())).toBe(false);
  });

  it('checks failed reads the QA flag and a failed re-test; taken back is a Done card whose delivery was taken back', () => {
    expect(cardChecksFailed(makeCard({ qa_not_passed_flag: true }))).toBe(true);
    expect(cardChecksFailed(makeCard({ qa_not_passed_flag: null }))).toBe(false);
    expect(cardChecksFailed(makeCard())).toBe(false);
    // A failed re-test with what landed meanwhile is a failed check; one that still runs is not.
    expect(cardChecksFailed(makeCard({ column: 'InProgress', retest: { state: 'Failed', with_cards: ['K-2'], folder_id: 'fld_1', summary: '2 tests failed', at_utc_ms: 1 } }))).toBe(true);
    expect(cardChecksFailed(makeCard({ column: 'ToTest', retest: { state: 'Running', with_cards: ['K-2'], folder_id: 'fld_1', at_utc_ms: 1 } }))).toBe(false);
    expect(cardTakenBack(makeCard({ column: 'Done', taken_back_delivery_id: 'dlv_1' }))).toBe(true);
    expect(cardTakenBack(makeCard({ column: 'Done' }))).toBe(false);
    expect(cardTakenBack(makeCard({ column: 'Backlog', taken_back_delivery_id: 'dlv_1' }))).toBe(false);
  });
});
