import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { DeliveryWaitInfo, FolderDeliveryStatus, Session, SessionViewProps } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { cardLanding, cardRetestLine, cardStatusWords, deliveredToWords } from './cardLanding';

const SID = 'ses_land';
const done = makeCard({ id: 'crd_a', session_id: SID, code: 'A-1', column: 'Done', folder_id: 'fld_app' });
const doing = makeCard({ id: 'crd_b', session_id: SID, code: 'A-2', column: 'InProgress', folder_id: 'fld_app' });
const session: Session = makeSession({
  id: SID, delivery_policy: 'AfterEachRoundIntegration', cards: [done, doing],
  folder_bindings: [{ folder_id: 'fld_app', target_branch: 'main', session_branch: 'prometheon/session-1a2b3c4d' }],
});
const SHA = '8c228198089651d8f401fbdce66164981a231a07';
const waiting = (wait: DeliveryWaitInfo): FolderDeliveryStatus => ({ folder_id: 'fld_app', delivered: [], undelivered: ['crd_a'], waiting: wait, unverified_by_integration: false });
const delivered: FolderDeliveryStatus = {
  folder_id: 'fld_app', delivered: ['crd_a'], undelivered: [], unverified_by_integration: false,
  last_delivery: { target_branch: 'main', delivered_head: SHA, delivered_at_utc_ms: 9 },
};

describe('where a Done card lands', () => {
  it.each([
    [waiting({ wait: 'round_integration' }), 'waits', 'Done · lands on main after Integration'],
    [waiting({ wait: 'you' }), 'waits', 'Done · lands on main when you deliver'],
    [waiting({ wait: 'final_turn' }), 'waits', 'Done · lands on main after the last step'],
    [waiting({ wait: 'review', turn_id: 'trn_1' }), 'waits', 'Done · lands on main after your review'],
    [waiting({ wait: 'conflict', files: ['a.txt'] }), 'held', 'Done · not on main: it conflicts there; bring main in to fix it'],
    [waiting({ wait: 'due' }), 'waits', 'Done · ready to land on main'],
    [waiting({ wait: 'refused', reason: 'protected', files: [] }), 'held', 'Done · not on main: the delivery was refused'],
    [delivered, 'on', 'Done · delivered to main · 8c22819'],
  ] as const)('%j', (status, state, words) => {
    expect(cardLanding(session, done, [status])?.state).toBe(state);
    expect(cardStatusWords(session, done, [status])).toBe(words);
  });

  it('names the commit each card landed in, one per card', () => {
    const second = makeCard({ id: 'crd_c', session_id: SID, code: 'A-3', column: 'Done', folder_id: 'fld_app' });
    const both: FolderDeliveryStatus = {
      ...delivered, delivered: ['crd_a', 'crd_c'],
      card_heads: [{ card_id: 'crd_a', delivered_head: 'aaaaaaa1111' }, { card_id: 'crd_c', delivered_head: SHA }],
    };
    expect(cardLanding(session, done, [both])?.text).toBe('delivered to main · aaaaaaa');
    expect(cardLanding(session, second, [both])?.text).toBe('delivered to main · 8c22819');
  });

  it('an ended session lands nothing on its own: only a delivery asked for does, unless it is held', () => {
    const ended: Session = { ...session, status: 'Completed' };
    for (const wait of [{ wait: 'round_integration' }, { wait: 'due' }, { wait: 'final_turn' }] as const) {
      expect(cardStatusWords(ended, done, [waiting(wait)])).toBe('Done · lands on main when you deliver');
    }
    expect(cardLanding(ended, done, [waiting({ wait: 'conflict', files: ['a.txt'] })])?.state).toBe('held');
    expect(cardStatusWords(ended, done, [delivered])).toBe('Done · delivered to main · 8c22819');
  });

  it('a Done card that changed nothing has nothing to land, and is read in the folder that counts it', () => {
    const none: FolderDeliveryStatus = { folder_id: 'fld_app', delivered: [], undelivered: [], unverified_by_integration: false };
    expect(cardLanding(session, done, [none])).toEqual({ state: 'nothing', text: 'nothing to land: no change of its own' });
    const anyFolder = { ...done, folder_id: null };
    const other: FolderDeliveryStatus = { ...delivered, folder_id: 'fld_api' };
    expect(cardLanding(session, anyFolder, [none, other])?.state).toBe('on');
  });

  it('a Done card with work of its own the status does not list yet says nothing until it does', () => {
    const none: FolderDeliveryStatus = { folder_id: 'fld_app', delivered: [], undelivered: [], unverified_by_integration: false };
    const merged = { ...done, folder_commits: [{ folder_id: 'fld_app', merged_base_sha: 'b', merged_head_sha: SHA }] };
    expect(cardLanding(session, merged, [none])).toBeNull();
    expect(cardLanding(session, merged, [waiting({ wait: 'due' })])?.text).toBe('ready to land on main');
  });

  it('a card merged in two folders shows the one where it has not landed yet', () => {
    const api: FolderDeliveryStatus = { ...waiting({ wait: 'conflict', files: ['a.txt'] }), folder_id: 'fld_api' };
    expect(cardLanding(session, done, [delivered, api])?.state).toBe('held');
    expect(cardLanding(session, done, [api, delivered])?.state).toBe('held');
  });

  it('says nothing more for a card not Done, taken back, or before the status is read', () => {
    expect(cardStatusWords(session, doing, [delivered])).toBe('In progress');
    expect(cardLanding(session, { ...done, taken_back_delivery_id: 'dlv_1' }, [delivered])).toBeNull();
    expect(cardLanding(session, done, null)).toBeNull();
  });

  it('the header names the target and the commit, or counts folders', () => {
    expect(deliveredToWords([delivered])).toBe('Delivered to main · 8c22819');
    expect(deliveredToWords([delivered, { ...delivered, folder_id: 'fld_api' }])).toBe('Delivered to 2 folders');
    expect(deliveredToWords([waiting({ wait: 'you' })])).toBeNull();
  });
});

describe('the Board shows where Done work lands', () => {
  const props: SessionViewProps = {
    session, agents: [], flows: [], selectedTurnId: null,
    onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['board'], onAddTurn: () => {},
  };
  const serve = (folders: readonly FolderDeliveryStatus[]): void => {
    useSessionStore.setState({ deliveries: { [SID]: { folders, error: null, notice: null, busy: false } } });
  };
  beforeEach(() => { useSessionStore.setState({ sessions: [session], gates: [] }); });
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

  it('a Done card waiting for the round\'s Integration says so, then names the commit once delivered', () => {
    serve([waiting({ wait: 'round_integration' })]);
    const { rerender } = render(<BoardView {...props} />);
    expect(screen.getByTestId('board-card-landing-A-1').textContent).toBe('lands on main after Integration');
    expect(screen.queryByTestId('board-card-landing-A-2')).toBeNull();
    serve([delivered]);
    rerender(<BoardView {...props} />);
    expect(screen.getByTestId('board-card-landing-A-1').textContent).toBe('delivered to main · 8c22819');
  });
});

describe('the Board says when a card is re-tested with what landed', () => {
  const retesting = makeCard({
    id: 'crd_r', session_id: SID, code: 'A-4', column: 'InProgress', folder_id: 'fld_app',
    retest: { state: 'Running', with_cards: ['A-1', 'A-3'], folder_id: 'fld_app', at_utc_ms: 1 },
  });
  const failed = makeCard({
    id: 'crd_f', session_id: SID, code: 'A-5', column: 'HumanReview', folder_id: 'fld_app',
    retest: { state: 'Failed', with_cards: ['A-1'], folder_id: 'fld_app', summary: '`npm test` exited with 1', at_utc_ms: 2 },
  });
  const quiet = makeCard({ id: 'crd_q', session_id: SID, code: 'A-6', column: 'InProgress', folder_id: 'fld_app' });
  const board = makeSession({ ...session, cards: [retesting, failed, quiet] });
  const props: SessionViewProps = {
    session: board, agents: [], flows: [], selectedTurnId: null,
    onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['board'], onAddTurn: () => {},
  };
  beforeEach(() => { useSessionStore.setState({ sessions: [board], gates: [] }); });
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

  it('names the cards while it runs, says why it failed as a warning, and says nothing otherwise', () => {
    render(<BoardView {...props} />);
    const running = screen.getByTestId('board-card-retest-A-4');
    expect(running.textContent).toBe('Re-testing with A-1, A-3…');
    expect(running.dataset['retest']).toBe('running');
    expect(running.className).toContain('text-muted-foreground');
    const warned = screen.getByTestId('board-card-retest-A-5');
    expect(warned.textContent).toBe('Re-test failed: `npm test` exited with 1');
    expect(warned.className).toContain('text-status-warning');
    expect(warned.getAttribute('title')).toBe('Re-test failed: `npm test` exited with 1');
    expect(screen.queryByTestId('board-card-retest-A-6')).toBeNull();
  });

  it('says "the latest changes" when no card is named', () => {
    const other = makeCard({ ...retesting, retest: { state: 'Running', with_cards: [], folder_id: 'fld_app', at_utc_ms: 3 } });
    expect(cardRetestLine(other)?.text).toBe('Re-testing with the latest changes…');
    expect(cardRetestLine(quiet)).toBeNull();
  });
});
