import type { CardEstimate, EstimateProvenance, EstimateRange, SessionEstimate, UsdMissing, UsdRange } from '@prometheon/contracts';
import { formatTokensCompact, formatUsd } from './sessionFormatters';

/** "min to max", or one value when both ends read the same. */
function formatSpan(range: EstimateRange | UsdRange, format: (n: number) => string): string {
  const min = format(range.min);
  const max = format(range.max);
  return min === max ? min : `${min} to ${max}`;
}

/** Active work or time left, in whole minutes: "4 to 12 min". */
export function formatMinutesRange(secs: EstimateRange): string {
  return `${formatSpan(secs, (s) => String(Math.round(s / 60)))} min`;
}

/** "20k to 80k tokens". */
export function formatTokenRange(tokens: EstimateRange): string {
  return `${formatSpan(tokens, formatTokensCompact)} tokens`;
}

/** API-equivalent cost: "$0.40 to $1.20". */
export function formatUsdRange(usd: UsdRange): string {
  return formatSpan(usd, formatUsd);
}

/** Where the numbers came from, shown beside them. */
export function provenanceLabel(provenance: EstimateProvenance): string {
  switch (provenance.source) {
    case 'harness_defaults':
      return 'Rough, from the harness defaults';
    case 'history': {
      const n = provenance.sample_count;
      const cards = `From ${String(n)} finished card${n === 1 ? '' : 's'}`;
      return provenance.model != null ? `${cards} on ${provenance.model}` : cards;
    }
    default:
      return provenance satisfies never;
  }
}

const NO_PRICE_LABEL = 'No price';

/** Why there is no USD range. */
export function usdMissingLabel(missing: UsdMissing): string {
  switch (missing.reason) {
    case 'usage_missing': {
      const n = missing.run_ids.length;
      return `No USD: ${String(n)} run${n === 1 ? '' : 's'} reported no usage`;
    }
    case 'no_price':
      return NO_PRICE_LABEL;
    default:
      return missing satisfies never;
  }
}

/** Shown in place of a missing token range: tokens are only ever missing because usage is. */
export const TOKENS_MISSING_LABEL = 'No tokens: usage missing';

/** Shown beside a session total that leaves out cards with no estimate at all. */
export const PARTIAL_LABEL = 'partial';

export function isPartial(estimate: SessionEstimate): boolean {
  return (estimate.unestimated_card_ids ?? []).length > 0;
}

/**
 * The USD text of a card or session estimate: the range, or why it is missing. A session
 * carries no reason of its own: its USD is missing because tokens are, or for want of a price.
 */
export function usdText(estimate: CardEstimate | SessionEstimate): string {
  if (estimate.usd != null) return formatUsdRange(estimate.usd);
  if ('provenance' in estimate && estimate.usd_missing != null) return usdMissingLabel(estimate.usd_missing);
  return estimate.tokens == null ? 'No USD: usage missing' : NO_PRICE_LABEL;
}

/** The token text of a card or session estimate: the range, or why it is missing. */
export function tokensText(estimate: CardEstimate | SessionEstimate): string {
  return estimate.tokens != null ? formatTokenRange(estimate.tokens) : TOKENS_MISSING_LABEL;
}
