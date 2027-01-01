import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { formatNavigationAddress, useSessionStore } from '@prometheon/domain';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import { isSessionEnded } from './sessionFormatters';

/** The most cards a person may run at once in one session, as the daemon holds it (`MAX_CHOSEN_PARALLEL_CARDS`). */
export const MAX_CARDS_AT_ONCE = 8;
/** Past this many at once the quota note shows: the app's own default. */
const USUAL_CARDS_AT_ONCE = 2;
/** How many agents run at once on this computer when the settings do not say (`global_max_workers`). */
const DEFAULT_AGENTS_AT_ONCE = 4;

/** How many agents may run at once on this computer, as the app settings say; null while not known. */
function useAgentsAtOnce(): number | null {
  const client = useSessionStore((state) => state.client);
  const [count, setCount] = useState<number | null>(null);
  useEffect(() => {
    const read = client?.getConcurrencySettings;
    if (read === undefined) return undefined;
    let live = true;
    read.call(client).then(
      (settings) => { if (live) setCount(settings.global_max_workers ?? DEFAULT_AGENTS_AT_ONCE); },
      () => { /* Not known: no line about it. */ },
    );
    return (): void => { live = false; };
  }, [client]);
  return count;
}

export interface CardsAtOnceStepperProps {
  readonly session: Session;
  /** How many cards the plan runs at once now, as the daemon worked it out. */
  readonly count: number;
}

/**
 * How many cards the session runs at once, changed one at a time from 1 to 8, or left to each
 * step's own number. The number is kept with the session and a running session picks its next
 * cards under it. Past what this computer runs at once, a line says so.
 */
export function CardsAtOnceStepper(props: CardsAtOnceStepperProps): ReactElement {
  const { session, count } = props;
  const { t } = useI18n();
  const [sending, setSending] = useState<number | null | undefined>(undefined);
  const [refusal, setRefusal] = useState<string | null>(null);
  const agents = useAgentsAtOnce();
  const chosen = session.max_parallel_cards ?? null;
  // The session says the chosen number; without one the plan's (each step's own) shows.
  const shown = (sending === undefined ? chosen : sending) ?? count;
  const waiting = sending !== undefined;
  const locked = isSessionEnded(session.status);
  const change = (next: number | null): void => {
    if (waiting) return;
    setSending(next);
    setRefusal(null);
    void useSessionStore.getState().setCardsAtOnce(session.id, next).then((why) => {
      setRefusal(why);
      setSending(undefined);
    });
  };
  return (
    <span data-testid="plan-cards-at-once" className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
      <span id={`cards-at-once-${session.id}`}>{t('plan.cardsAtOnce')}</span>
      <span {...part('segments')} role="group" aria-labelledby={`cards-at-once-${session.id}`} className="inline-flex items-center rounded-md bg-secondary text-secondary-foreground">
        <Button variant="ghost" size="icon-sm" testId="plan-cards-at-once-fewer" ariaLabel={t('plan.cardsAtOnceFewer')} disabled={locked || waiting || shown <= 1}
          onClick={() => { change(Math.min(shown - 1, MAX_CARDS_AT_ONCE)); }}>
          <Icon name="minus" className="size-3.5" aria-hidden="true" />
        </Button>
        <output data-testid="plan-cards-at-once-value" aria-live="polite" className="min-w-5 text-center text-xs font-medium tabular-nums text-foreground">{String(shown)}</output>
        <Button variant="ghost" size="icon-sm" testId="plan-cards-at-once-more" ariaLabel={t('plan.cardsAtOnceMore')} disabled={locked || waiting || shown >= MAX_CARDS_AT_ONCE}
          onClick={() => { change(shown + 1); }}>
          <Icon name="plus" className="size-3.5" aria-hidden="true" />
        </Button>
      </span>
      {chosen !== null && !locked ? (
        <Button variant="link" size="xs" testId="plan-cards-at-once-flow" disabled={waiting} onClick={() => { change(null); }}>{t('plan.cardsAtOnceFlow')}</Button>
      ) : null}
      {shown > USUAL_CARDS_AT_ONCE && !locked ? <span data-testid="plan-cards-at-once-quota">{t('plan.cardsAtOnceQuota')}</span> : null}
      {agents !== null && shown > agents && !locked ? (
        <span data-testid="plan-cards-at-once-pool">
          {t('plan.cardsAtOncePool', { n: agents })}{' '}
          <a {...part('link')} href={formatNavigationAddress({ kind: 'settings', sectionId: 'general' })} className="text-foreground underline underline-offset-2">{t('plan.cardsAtOncePoolLink')}</a>
        </span>
      ) : null}
      {refusal !== null ? <span role="alert" data-testid="plan-cards-at-once-error" className="text-status-error">{refusal}</span> : null}
    </span>
  );
}
