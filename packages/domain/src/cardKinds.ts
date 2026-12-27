import type { SessionCard } from '@prometheon/contracts';

/** Session cards named by `card.related_card_ids`, in the order named, skipping ids no longer present. */
export function relatedCards(
  card: Pick<SessionCard, 'related_card_ids'>,
  cards: readonly SessionCard[],
): readonly SessionCard[] {
  const ids = card.related_card_ids;
  if (ids === null || ids === undefined || ids.length === 0) return [];
  const byId = new Map<string, SessionCard>();
  for (const candidate of cards) {
    byId.set(candidate.id, candidate);
  }
  const seen = new Set<string>();
  const result: SessionCard[] = [];
  for (const id of ids) {
    if (seen.has(id)) continue;
    const found = byId.get(id);
    if (found !== undefined) {
      seen.add(id);
      result.push(found);
    }
  }
  return result;
}
