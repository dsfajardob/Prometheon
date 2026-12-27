import { createContext, useContext, useEffect, useState } from 'react';
import type { Context, ReactElement } from 'react';
import type { CardActual, CardEstimate, CardId, FlowAppetitePolicy, Session, SessionCard, SessionEstimate } from '@prometheon/contracts';
import type { EstimateApiClient } from '@prometheon/domain';
import { cn, getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import {
  cacheReadsNote, gateWaitsNote, noPriceLabel, partialLabel, actualParts, actualText, formatMinutesRange, isPartial,
  missingUsageText, provenanceLabel, tokensText, usdText,
} from './estimateFormat';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface EstimateRangesProps {
  readonly estimate: CardEstimate | SessionEstimate;
  readonly className?: string | undefined;
  /**
   * The one-line card form: carry the provenance (or "partial") and a "No price" in a title
   * instead of inline, so a narrow line stays one line, and say in the tokens' title what they count.
   */
  readonly noteInTitle?: boolean | undefined;
  /** With `noteInTitle`, also move a "No price" into the title (Plan cards, which have a drawer that says it). */
  readonly priceInTitle?: boolean | undefined;
}

/** The parts that a title carries, or no title. */
const titleOf = (parts: readonly (string | null)[]): string | undefined => parts.filter((p) => p !== null).join(' · ') || undefined;

/**
 * One quiet line: time, tokens and USD as ranges, then the provenance of a card estimate or
 * "partial" on a session total that leaves cards out. Never a single made-up number.
 */
export function EstimateRanges(props: EstimateRangesProps): ReactElement {
  const { estimate, className, noteInTitle = false, priceInTitle = false } = props;
  const note = 'provenance' in estimate
    ? provenanceLabel(estimate.provenance)
    : isPartial(estimate) ? partialLabel() : null;
  const usd = usdText(estimate);
  const usdInTitle = noteInTitle && priceInTitle && usd === noPriceLabel();
  return (
    <span data-testid="estimate-ranges" title={noteInTitle ? titleOf([note, usdInTitle ? usd : null]) : undefined} className={cn('text-xs text-muted-foreground', className)}>
      <span className="tabular-nums text-foreground">{formatMinutesRange(estimate.duration_secs)}</span>
      <span aria-hidden="true"> · </span>
      <span className="tabular-nums" title={noteInTitle ? cacheReadsNote() : undefined}>{tokensText(estimate)}</span>
      {!usdInTitle ? (
        <>
          <span aria-hidden="true"> · </span>
          <span className="tabular-nums">{usd}</span>
        </>
      ) : null}
      {note !== null && !noteInTitle ? (
        <>
          <span aria-hidden="true"> · </span>
          <span data-testid="estimate-note">{note}</span>
        </>
      ) : null}
    </span>
  );
}

/** The client for `GET /api/sessions/{id}/estimate`, provided where the session views mount. Without one no actuals are read. */
export const EstimateClientContext: Context<EstimateApiClient | null> = createContext<EstimateApiClient | null>(null);

export type CardActuals = Readonly<Record<CardId, CardActual>>;

/** What the session estimate route answered that the views show: actuals and the appetite minutes. */
export interface SessionEstimateRead { readonly actuals: CardActuals | null; readonly appetitePolicy: FlowAppetitePolicy | null }

const NOTHING_READ: SessionEstimateRead = { actuals: null, appetitePolicy: null };

/**
 * What the session's cards took and the minutes each appetite allows, read once per session view
 * and again when the forecast is recomputed or another card is Done. Empty without a client and
 * after a failed read.
 */
export function useSessionEstimateRead(session: Session): SessionEstimateRead {
  const client = useContext(EstimateClientContext);
  const done = session.cards.filter((c) => c.column === 'Done').length;
  const key = `${String(session.current_estimate?.computed_at_utc_ms ?? '')}|${String(done)}`;
  const [loaded, setLoaded] = useState<{ readonly sessionId: string; readonly read: SessionEstimateRead } | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let cancelled = false;
    client.session(session.id).then(
      (answer) => { if (!cancelled) setLoaded({ sessionId: session.id, read: { actuals: answer.actuals, appetitePolicy: answer.appetite_policy ?? null } }); },
      () => { if (!cancelled) setLoaded({ sessionId: session.id, read: NOTHING_READ }); },
    );
    return () => { cancelled = true; };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- read again when the estimate is computed anew or a card goes Done
  }, [client, session.id, key]);
  return client !== null && loaded?.sessionId === session.id ? loaded.read : NOTHING_READ;
}

/** What the session's cards took (see `useSessionEstimateRead`). Null without a client and after a failed read. */
export function useSessionActuals(session: Session): CardActuals | null {
  return useSessionEstimateRead(session).actuals;
}

/** A card's forecast, first estimate and actual, each only as the backend gave it. */
export interface CardNumbers {
  readonly estimate: CardEstimate | undefined;
  readonly first: CardEstimate | undefined;
  readonly actual: CardActual | undefined;
}

export function cardNumbers(session: Session, cardId: CardId, actuals: CardActuals | null): CardNumbers {
  return { estimate: session.current_estimate?.cards[cardId], first: session.first_estimate?.cards[cardId], actual: actuals?.[cardId] };
}

export interface CardEstimateLineProps {
  readonly card: SessionCard;
  readonly numbers: CardNumbers;
  /** Whether the session's forecast estimates at least one card: only then does a card without one say so. */
  readonly hasForecast: boolean;
  /** Move a "No price" into the line's title: only on Plan cards, whose drawer says it in full. */
  readonly priceInTitle?: boolean | undefined;
  readonly className?: string | undefined;
}

/**
 * A card's one line: its forecast while still to do; once Done, what it took beside what was first
 * said. With `priceInTitle`, a USD missing only for want of a price moves to the line's title.
 */
export function CardEstimateLine(props: CardEstimateLineProps): ReactElement | null {
  const { card, numbers: { estimate, first, actual }, hasForecast, priceInTitle, className } = props;
  const lineClass = cn('block text-[11px] text-muted-foreground', className);
  if (card.column === 'Done') {
    if (actual === undefined) return null;
    const { time, tokens, usd } = actualParts(actual);
    const noPrice = priceInTitle === true && usd === noPriceLabel();
    return (
      <span data-testid={`card-actual-${card.code}`} title={noPrice ? usd : undefined} className={lineClass}>
        Took <span className="tabular-nums text-foreground">
          {`${time} · `}<span title={cacheReadsNote()}>{tokens}</span>{noPrice ? null : ` · ${usd}`}
        </span>
        {first !== undefined ? <span className="tabular-nums">{` · first said ${formatMinutesRange(first.duration_secs)}`}</span> : null}
      </span>
    );
  }
  if (estimate !== undefined) return <EstimateRanges estimate={estimate} className={lineClass} noteInTitle priceInTitle={priceInTitle} />;
  return hasForecast ? <span data-testid={`card-no-estimate-${card.code}`} className={lineClass}>No estimate</span> : null;
}

function Labelled(props: { readonly label: string; readonly testId: string; readonly children: ReactElement | string }): ReactElement {
  return <p data-testid={props.testId}>{props.label} {props.children}</p>;
}

/** Runs that reported no usage, counted, with their ids in the title. */
function MissingUsage(props: { readonly runIds: readonly string[]; readonly testId: string }): ReactElement | null {
  const text = missingUsageText(props.runIds);
  return text === null ? null : <p data-testid={props.testId} title={props.runIds.join(', ')} className="tabular-nums">{text}</p>;
}

/** The Plan drawer's comparison: the forecast now, what was first said and, once Done, what it took. */
export function CardEstimateCompare(props: Omit<CardEstimateLineProps, 'className' | 'priceInTitle'>): ReactElement | null {
  const { card, numbers: { estimate, first, actual }, hasForecast } = props;
  const done = card.column === 'Done';
  const now = done ? null : estimate !== undefined ? <EstimateRanges estimate={estimate} /> : hasForecast ? tr('estimate.none') : null;
  const took = done && actual !== undefined ? actual : null;
  if (now === null && first === undefined && took === null) return null;
  return (
    <div data-testid="card-estimate-compare" className="space-y-1 text-xs text-muted-foreground">
      {now !== null ? <Labelled label="Now" testId="card-estimate-now">{now}</Labelled> : null}
      {first !== undefined ? <Labelled label={tr('estimate.firstSaid')} testId="card-estimate-first"><EstimateRanges estimate={first} /></Labelled> : null}
      {took !== null ? <Labelled label="Took" testId="card-estimate-took"><span className="tabular-nums text-foreground">{actualText(took)}</span></Labelled> : null}
      <MissingUsage runIds={actual?.runs_missing_usage ?? []} testId="card-estimate-missing-usage" />
      <p>{`${gateWaitsNote()}. ${cacheReadsNote()}.`}</p>
    </div>
  );
}

/** The Summary's comparison: the first estimate, the forecast for what is left and the runs with no usage. */
export function SessionEstimateCompare(props: { readonly session: Session; readonly actuals: CardActuals | null }): ReactElement | null {
  const { session, actuals } = props;
  // An estimate of nothing (no card with an estimate) is a total of 0: it is not shown.
  const said = (e: SessionEstimate | null | undefined): SessionEstimate | null => (e != null && e.duration_secs.max > 0 ? e : null);
  const first = said(session.first_estimate);
  const current = said(session.current_estimate);
  const missingRuns = Object.values(actuals ?? {}).flatMap((a) => a.runs_missing_usage ?? []);
  if (first === null && current === null && missingRuns.length === 0) return null;
  return (
    <div data-testid="summary-estimate" className="space-y-1">
      {first !== null ? <Labelled label={tr('estimate.firstSaid')} testId="summary-estimate-first"><EstimateRanges estimate={first} /></Labelled> : null}
      {current !== null ? <Labelled label={tr('estimate.leftNow')} testId="summary-estimate-now"><EstimateRanges estimate={current} /></Labelled> : null}
      <MissingUsage runIds={missingRuns} testId="summary-estimate-missing-usage" />
      <p>{`${gateWaitsNote()}. ${cacheReadsNote()}.`}</p>
    </div>
  );
}
