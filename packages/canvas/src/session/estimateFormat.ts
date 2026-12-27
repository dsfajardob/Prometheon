import type {
  AppetiteChoice, CardActual, CardEstimate, EstimateProvenance, EstimateRange, FlowAppetitePolicy, SessionEstimate, UsdMissing, UsdRange,
} from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatTokensCompact, formatUsd } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** "min to max", or one value when both ends read the same. */
function formatSpan(range: EstimateRange | UsdRange, format: (n: number) => string): string {
  const min = format(range.min);
  const max = format(range.max);
  return min === max ? min : tr('estimate.span', { min, max });
}

const minutes = (secs: number): string => String(Math.round(secs / 60));

/**
 * Active work or time left, in whole minutes: "4 to 12 min". Never "0 min": "under 1 min" when
 * both ends are below a minute, "up to 3 min" when only the low end is.
 */
export function formatMinutesRange(secs: EstimateRange): string {
  if (secs.max < 60) return tr('estimate.underMinute');
  if (secs.min < 60) return tr('estimate.upTo', { n: minutes(secs.max) });
  return `${formatSpan(secs, minutes)} min`;
}

/** One span of time worded like the ranges: "7 min", or "under 1 min". */
export function formatMinutes(secs: number): string {
  return formatMinutesRange({ min: secs, max: secs });
}

/**
 * An appetite's minutes as the daemon's sentences say them (`duration` in
 * `crates/flow-daemon/src/appetite_overrun.rs`): "15 min", "4 h", "1 h 30 min".
 */
export function formatAppetiteMinutes(mins: number): string {
  const whole = Math.round(mins);
  const h = Math.floor(whole / 60);
  const m = whole % 60;
  if (h === 0) return `${String(m)} min`;
  return m === 0 ? `${String(h)} h` : `${String(h)} h ${String(m)} min`;
}

/** "20k to 80k tokens". */
export function formatTokenRange(tokens: EstimateRange): string {
  return tr('output.tokens', { n: formatSpan(tokens, formatTokensCompact) });
}

/** API-equivalent cost: "$0.40 to $1.20". */
export function formatUsdRange(usd: UsdRange): string {
  return formatSpan(usd, formatUsd);
}

/** Where the numbers came from, shown beside them. */
export function provenanceLabel(provenance: EstimateProvenance): string {
  switch (provenance.source) {
    case 'harness_defaults':
      return tr('estimate.fromDefaults');
    case 'history': {
      const n = provenance.sample_count;
      const cards = tr(n === 1 ? 'estimate.fromCards.one' : 'estimate.fromCards.other', { n });
      return provenance.model != null ? tr('estimate.onModel', { cards, model: provenance.model }) : cards;
    }
    default:
      return provenance satisfies never;
  }
}

/** Why a USD is missing when only the price is: the one-line card form keeps it in a title. */
export const noPriceLabel = (): string => tr('estimate.noPrice');
const usdUsageMissingLabel = (): string => tr('estimate.noUsdUsage');

/** Why there is no USD range. */
export function usdMissingLabel(missing: UsdMissing): string {
  switch (missing.reason) {
    case 'usage_missing': {
      const n = missing.run_ids.length;
      return tr('estimate.noUsdRuns', { runs: tr(n === 1 ? 'estimate.runsNoUsage.one' : 'estimate.runsNoUsage.other', { n }) });
    }
    case 'no_price':
      return noPriceLabel();
    default:
      return missing satisfies never;
  }
}

/** Shown in place of a missing token range: tokens are only ever missing because usage is. */
export const tokensMissingLabel = (): string => tr('estimate.noTokens');

/** Shown beside a session total that leaves out cards with no estimate at all. */
/** "partial", in the language in force. */
export const partialLabel = (): string => tr('estimate.partial');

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
  return estimate.tokens == null ? usdUsageMissingLabel() : noPriceLabel();
}

/** The token text of a card or session estimate: the range, or why it is missing. */
export function tokensText(estimate: CardEstimate | SessionEstimate): string {
  return estimate.tokens != null ? formatTokenRange(estimate.tokens) : tokensMissingLabel();
}

/** Said once wherever actuals are shown: active work leaves out Human Review and gate waits. */
export const gateWaitsNote = (): string => tr('estimate.gateWaits');

/** Said once beside the gate note (and as a title on card lines): Usage and Home count input + output only. */
export const cacheReadsNote = (): string => tr('estimate.cacheReads');

/** The three parts of what a card took. */
export interface ActualParts { readonly time: string; readonly tokens: string; readonly usd: string }

/**
 * What a card took, in parts. Never 0 tokens when no run reported usage, and "at least 42k
 * tokens" when only some did.
 */
export function actualParts(actual: CardActual): ActualParts {
  const tokens = actual.input_tokens + actual.output_tokens + actual.cache_read_tokens;
  const someMissing = (actual.runs_missing_usage ?? []).length > 0;
  return {
    time: formatMinutes(actual.active_secs),
    tokens: !someMissing ? tr('output.tokens', { n: formatTokensCompact(tokens) })
      : tokens === 0 ? tokensMissingLabel() : tr('estimate.atLeastTokens', { n: formatTokensCompact(tokens) }),
    usd: actual.usd != null ? formatUsd(actual.usd)
      : actual.usd_missing != null ? usdMissingLabel(actual.usd_missing) : noPriceLabel(),
  };
}

/** What a card took: "7 min · 42k tokens · $0.80". */
export function actualText(actual: CardActual): string {
  const { time, tokens, usd } = actualParts(actual);
  return `${time} · ${tokens} · ${usd}`;
}

/** "2 runs reported no usage", or null when every run did. */
export function missingUsageText(runIds: readonly string[]): string | null {
  const n = runIds.length;
  return n === 0 ? null : tr(n === 1 ? 'estimate.runsNoUsage.one' : 'estimate.runsNoUsage.other', { n });
}

/** The selection gate's total over the chosen cards' estimates (undefined: a card with none). */
export interface SelectedTotal { readonly text: string; readonly partial: boolean }

/**
 * Tokens and USD are the sums of the cards' ranges, or say why they are missing (for the whole
 * total, not one card's runs). Time is not a sum, as cards run side by side: `durationSecs` is
 * the session's own, given only when it covers exactly the chosen cards. The source is named when
 * all cards share it, else "mixed sources". Null when no chosen card has an estimate.
 */
export function selectedTotal(
  estimates: readonly (CardEstimate | undefined)[], durationSecs: EstimateRange | null, unestimated: boolean,
): SelectedTotal | null {
  const known = estimates.filter((e) => e !== undefined);
  if (known.length === 0) return null;
  const sum = (ranges: readonly EstimateRange[]): EstimateRange =>
    ranges.reduce((a, r) => ({ min: a.min + r.min, max: a.max + r.max }), { min: 0, max: 0 });
  const noTokens = known.find((e) => e.tokens == null);
  const noUsd = known.filter((e) => e.usd == null);
  const usageMissing = noUsd.some((e) => e.tokens == null || e.usd_missing?.reason === 'usage_missing');
  const sources = new Set(known.map((e) => provenanceLabel(e.provenance)));
  const [source] = sources;
  const parts = [
    ...(durationSecs !== null ? [formatMinutesRange(durationSecs)] : []),
    noTokens !== undefined ? tokensMissingLabel() : formatTokenRange(sum(known.flatMap((e) => e.tokens ?? []))),
    noUsd.length === 0 ? formatUsdRange(sum(known.flatMap((e) => e.usd ?? [])))
      : usageMissing ? usdUsageMissingLabel() : noPriceLabel(),
    sources.size === 1 && source !== undefined ? source : tr('estimate.mixed'),
  ];
  return { text: parts.join(' · '), partial: unestimated || known.length < estimates.length };
}

/** A size a session can be held to: every appetite but Auto. */
export type AppetiteSize = Exclude<AppetiteChoice, 'auto'>;

export const APPETITE_SIZES: readonly AppetiteSize[] = ['small', 'medium', 'large'];

/** The size a session is held to, or null while the team still sizes it. */
export function heldSize(choice: AppetiteChoice | null | undefined): AppetiteSize | null {
  return choice === 'small' || choice === 'medium' || choice === 'large' ? choice : null;
}

export function appetiteLabel(size: AppetiteSize): string {
  switch (size) {
    case 'small': return tr('estimate.size.small');
    case 'medium': return tr('estimate.size.medium');
    case 'large': return tr('estimate.size.large');
    default: return size satisfies never;
  }
}

/** The minutes `size` allows under `policy`, which comes only from the daemon's estimate answers. */
export function appetiteMinutes(policy: FlowAppetitePolicy, size: AppetiteSize): number {
  switch (size) {
    case 'small': return policy.small_minutes;
    case 'medium': return policy.medium_minutes;
    case 'large': return policy.large_minutes;
    default: return size satisfies never;
  }
}
