import type { ReactElement } from 'react';
import type { CardEstimate, SessionEstimate } from '@prometheon/contracts';
import { PARTIAL_LABEL, formatMinutesRange, isPartial, provenanceLabel, tokensText, usdText } from './estimateFormat';

export interface EstimateRangesProps {
  readonly estimate: CardEstimate | SessionEstimate;
  readonly className?: string | undefined;
}

/**
 * One quiet line: time, tokens and USD as ranges, then the provenance of a card estimate or
 * "partial" on a session total that leaves cards out. Never a single made-up number.
 */
export function EstimateRanges(props: EstimateRangesProps): ReactElement {
  const { estimate, className } = props;
  const note = 'provenance' in estimate
    ? provenanceLabel(estimate.provenance)
    : isPartial(estimate) ? PARTIAL_LABEL : null;
  return (
    <span data-testid="estimate-ranges" className={`text-xs text-muted-foreground ${className ?? ''}`}>
      <span className="tabular-nums text-foreground">{formatMinutesRange(estimate.duration_secs)}</span>
      <span aria-hidden="true"> · </span>
      <span className="tabular-nums">{tokensText(estimate)}</span>
      <span aria-hidden="true"> · </span>
      <span className="tabular-nums">{usdText(estimate)}</span>
      {note !== null ? (
        <>
          <span aria-hidden="true"> · </span>
          <span data-testid="estimate-note">{note}</span>
        </>
      ) : null}
    </span>
  );
}
