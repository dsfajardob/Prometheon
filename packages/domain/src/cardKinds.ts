import type { CardKind, SessionCard } from '@prometheon/contracts';

/** Display word for a non-work card kind; work cards and absent kinds show nothing. */
export function cardKindLabel(kind: CardKind | null | undefined): string | null {
  if (kind === null || kind === undefined) return null;
  switch (kind) {
    case 'work':
      return null;
    case 'integration':
      return 'Integration';
    case 'regression':
      return 'Regression';
    case 'conflict_fix':
      return 'Conflict fix';
    case 'follow_up':
      return 'Follow-up';
    default:
      return kind satisfies never;
  }
}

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
