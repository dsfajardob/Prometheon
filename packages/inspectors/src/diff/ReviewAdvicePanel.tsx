import type { ReactElement } from 'react';
import type { CardAdvice } from '@prometheon/contracts';
import { useI18n } from '@prometheon/ui';

export interface ReviewAdvicePanelProps {
  readonly advice: readonly CardAdvice[];
}

/**
 * Quiet list of review adviser verdicts for a card. Props only, no actions:
 * the decision stays with the person's Merge and Send back controls.
 */
export function ReviewAdvicePanel(props: ReviewAdvicePanelProps): ReactElement | null {
  const { advice } = props;
  const { t } = useI18n();
  if (advice.length === 0) {
    return null;
  }

  return (
    <section
      aria-label={t('reviewAdvice.aria')}
      data-testid="review-advice-panel"
      className="space-y-1.5 text-xs"
    >
      <ul className="space-y-1.5">
        {advice.map((entry) => {
          const finding = entry.finding?.trim() ?? '';
          const verdictWord = t(entry.approved ? 'reviewAdvice.approved' : 'reviewAdvice.rejected');
          return (
            <li
              key={`${entry.step_id}:${entry.node_id}`}
              data-testid={`review-advice-item-${entry.node_id}`}
              className="space-y-0.5"
            >
              <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
                <span
                  aria-hidden="true"
                  className={`size-2 shrink-0 rounded-full ${entry.approved ? 'bg-status-success' : 'bg-status-error'}`}
                />
                <span className="font-medium text-foreground">{entry.agent_label}</span>
                <span className="text-muted-foreground">{verdictWord}</span>
                {!entry.stops_yolo ? (
                  <span className="text-muted-foreground">{t('reviewAdvice.noYolo')}</span>
                ) : null}
                <span className="ml-auto text-[11px] tabular-nums text-muted-foreground">
                  {t('reviewAdvice.attempt', { n: entry.attempt })}
                </span>
              </div>
              {finding.length > 0 ? (
                <p
                  data-testid={`review-advice-finding-${entry.node_id}`}
                  className="pl-4 whitespace-pre-wrap text-muted-foreground"
                >
                  {finding}
                </p>
              ) : null}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
