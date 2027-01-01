import { useState } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import { isSessionEnded } from './sessionFormatters';

/** The most cards a person may run at once in one session, as the daemon holds it (`MAX_CHOSEN_PARALLEL_CARDS`). */
export const MAX_CARDS_AT_ONCE = 8;
/** Past this many at once the quota note shows: the app's own default. */
const USUAL_CARDS_AT_ONCE = 2;

export interface CardsAtOnceStepperProps {
  readonly session: Session;
  /** How many cards the plan runs at once now, as the daemon worked it out. */
  readonly count: number;
}

/**
 * How many cards the session runs at once, changed one at a time from 1 to 8. The number is
 * kept with the session and a running session picks its next cards under it.
 */
export function CardsAtOnceStepper(props: CardsAtOnceStepperProps): ReactElement {
  const { session, count } = props;
  const { t } = useI18n();
  const [sending, setSending] = useState<number | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  // The session says the chosen number at once; the plan follows on its next read.
  const shown = sending ?? session.max_parallel_cards ?? count;
  const locked = isSessionEnded(session.status);
  const change = (next: number): void => {
    if (sending !== null || next < 1 || next > MAX_CARDS_AT_ONCE) return;
    setSending(next);
    setRefusal(null);
    void useSessionStore.getState().setCardsAtOnce(session.id, next).then((why) => {
      setRefusal(why);
      setSending(null);
    });
  };
  return (
    <span data-testid="plan-cards-at-once" className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
      <span id={`cards-at-once-${session.id}`}>{t('plan.cardsAtOnce')}</span>
      <span {...part('segments')} role="group" aria-labelledby={`cards-at-once-${session.id}`} className="inline-flex items-center rounded-md bg-secondary text-secondary-foreground">
        <Button variant="ghost" size="icon-sm" testId="plan-cards-at-once-fewer" ariaLabel={t('plan.cardsAtOnceFewer')} disabled={locked || sending !== null || shown <= 1} onClick={() => { change(shown - 1); }}>
          <Icon name="minus" className="size-3.5" aria-hidden="true" />
        </Button>
        <output data-testid="plan-cards-at-once-value" aria-live="polite" className="min-w-5 text-center text-xs font-medium tabular-nums text-foreground">{String(shown)}</output>
        <Button variant="ghost" size="icon-sm" testId="plan-cards-at-once-more" ariaLabel={t('plan.cardsAtOnceMore')} disabled={locked || sending !== null || shown >= MAX_CARDS_AT_ONCE} onClick={() => { change(shown + 1); }}>
          <Icon name="plus" className="size-3.5" aria-hidden="true" />
        </Button>
      </span>
      {shown > USUAL_CARDS_AT_ONCE && !locked ? <span data-testid="plan-cards-at-once-quota">{t('plan.cardsAtOnceQuota')}</span> : null}
      {refusal !== null ? <span role="alert" data-testid="plan-cards-at-once-error" className="text-status-error">{refusal}</span> : null}
    </span>
  );
}
