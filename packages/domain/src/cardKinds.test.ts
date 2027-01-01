import { describe, expect, it } from 'vitest';
import type { CardKind } from '@prometheon/contracts';
import { relatedCards } from './cardKinds';
import { parseSession } from './spec003ApiClient';
import { makeCard, makeSession, makeTurn } from './testing';

function wireWithCard(extra: Record<string, unknown>): unknown {
  return { ...makeSession({ id: 'ses_kind' }), cards: [{ ...makeCard({ id: 'crd_1', session_id: 'ses_kind', code: 'C-1' }), ...extra }] };
}

describe('parseSessionCard kind and related_card_ids', () => {
  it.each<CardKind>(['work', 'integration', 'regression', 'conflict_fix', 'follow_up'])(
    'reads CardKind %s and related_card_ids',
    (kind) => {
      const parsed = parseSession(wireWithCard({ kind, related_card_ids: ['crd_2', 'crd_3'] }));
      expect(parsed.cards[0]?.kind).toBe(kind);
      expect(parsed.cards[0]?.related_card_ids).toEqual(['crd_2', 'crd_3']);
    },
  );

  it('rejects an unknown kind word and names the field', () => {
    for (const bad of ['bug', 'Integration', '', 42]) {
      expect(() => parseSession(wireWithCard({ kind: bad }))).toThrow('Session.cards[0].kind');
    }
    expect(() => parseSession(wireWithCard({ related_card_ids: [123] }))).toThrow('Session.cards[0].related_card_ids');
  });

  it('leaves kind and related_card_ids absent when omitted or null', () => {
    const omitted = parseSession(wireWithCard({})).cards[0];
    const nulled = parseSession(wireWithCard({ kind: null, related_card_ids: null })).cards[0];
    expect(omitted !== undefined && 'kind' in omitted).toBe(false);
    expect(omitted !== undefined && 'related_card_ids' in omitted).toBe(false);
    expect(nulled !== undefined && 'kind' in nulled).toBe(false);
    expect(nulled !== undefined && 'related_card_ids' in nulled).toBe(false);
  });

  it('parses chat_draft and pending_chat_return when present and leaves them absent when omitted', () => {
    const withBoth = parseSession(wireWithCard({ chat_draft: true, pending_chat_return: 'Split card' })).cards[0];
    expect(withBoth?.chat_draft).toBe(true);
    expect(withBoth?.pending_chat_return).toBe('Split card');

    const cleared = parseSession(wireWithCard({ chat_draft: null, pending_chat_return: null })).cards[0];
    expect(cleared?.chat_draft).toBeNull();
    expect(cleared?.pending_chat_return).toBeNull();

    const omitted = parseSession(wireWithCard({})).cards[0];
    expect(omitted !== undefined && 'chat_draft' in omitted).toBe(false);
    expect(omitted !== undefined && 'pending_chat_return' in omitted).toBe(false);
  });
});

describe('parseSessionTurn step_id', () => {
  it('keeps the flow step a turn runs, so the Graph finds its handovers', () => {
    const wire = { ...makeSession({ id: 'ses_step' }), turns: [{ ...makeTurn({ id: 'trn_1', session_id: 'ses_step' }), step_id: 'turn_1_make' }, makeTurn({ id: 'trn_2', session_id: 'ses_step' })] };
    const parsed = parseSession(wire);
    expect(parsed.turns[0]?.step_id).toBe('turn_1_make');
    expect(parsed.turns[1] !== undefined && 'step_id' in parsed.turns[1]).toBe(false);
  });
});

describe('cardKinds domain rules', () => {
  it('resolves relatedCards in order named, skipping missing ids and duplicates', () => {
    const c1 = makeCard({ id: 'crd_1', code: 'C-1' });
    const c2 = makeCard({ id: 'crd_2', code: 'C-2' });
    const intCard = makeCard({ id: 'crd_9', code: 'C-9', kind: 'integration', related_card_ids: ['crd_2', 'crd_gone', 'crd_1', 'crd_2'] });
    expect(relatedCards(intCard, [c1, c2, intCard]).map((c) => c.code)).toEqual(['C-2', 'C-1']);
    expect(relatedCards(makeCard({ id: 'crd_none', code: 'C-0' }), [c1, c2])).toEqual([]);
    expect(relatedCards(makeCard({ id: 'crd_empty', code: 'C-0', related_card_ids: [] }), [c1, c2])).toEqual([]);
  });
});

describe('parseSessionCard asks_changed', () => {
  it('keeps whether what the card asks changed after its last run read it', () => {
    expect(parseSession(wireWithCard({ asks_changed: true })).cards[0]?.asks_changed).toBe(true);
    const omitted = parseSession(wireWithCard({})).cards[0];
    expect(omitted !== undefined && 'asks_changed' in omitted).toBe(false);
    expect(() => parseSession(wireWithCard({ asks_changed: 'yes' }))).toThrow('Session.cards[0].asks_changed');
  });
});

describe('parseSession max_parallel_cards', () => {
  it('keeps the number of cards at once the person chose, and nothing when not chosen', () => {
    expect(parseSession({ ...makeSession({ id: 'ses_cap' }), max_parallel_cards: 5 }).max_parallel_cards).toBe(5);
    const omitted = parseSession(makeSession({ id: 'ses_cap' }));
    const nulled = parseSession({ ...makeSession({ id: 'ses_cap' }), max_parallel_cards: null });
    expect('max_parallel_cards' in omitted).toBe(false);
    expect('max_parallel_cards' in nulled).toBe(false);
    for (const bad of [0, 2.5, '3']) {
      expect(() => parseSession({ ...makeSession({ id: 'ses_cap' }), max_parallel_cards: bad })).toThrow('Session.max_parallel_cards');
    }
  });
});
