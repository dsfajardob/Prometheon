import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { HomeStripResponse } from '@prometheon/contracts';
import type { Spec002ApiClient } from '@prometheon/domain';
import { StatTile, formatCurrency, formatNumber, useI18n } from '@prometheon/ui';
import { formatCompactTokens } from './homeFormat';

/** The last 30 days as the daemon kept them: the numbers of the sessions that finished. */
export function HomeStrip(props: { readonly client: Pick<Spec002ApiClient, 'getHomeStrip'> }): ReactElement | null {
  const load = props.client.getHomeStrip;
  const [strip, setStrip] = useState<HomeStripResponse | null>(null);
  const { locale, t } = useI18n();
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load().then((next) => { if (live) setStrip(next); }, () => { /* Nothing is shown rather than made up. */ });
    return (): void => { live = false; };
  }, [load]);
  if (strip === null) return null;
  const minutes = Math.round(strip.duration_ms / 60_000);
  return (
    <div data-testid="home-strip" className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
      <StatTile label={t('home.strip.succeeded')} valueTestId="home-strip-sessions" value={`${formatNumber(strip.succeeded, locale)} / ${formatNumber(strip.sessions, locale)}`} hint={t('home.strip.didNot', { count: formatNumber(strip.failed, locale) })} />
      <StatTile label={t('home.cardsDone')} valueTestId="home-strip-cards" value={formatNumber(strip.cards_done, locale)} />
      <StatTile label={t('home.tokens')} valueTestId="home-strip-tokens" value={formatCompactTokens(strip.tokens, locale)} />
      <StatTile label={t('home.strip.time')} valueTestId="home-strip-time" value={t('home.strip.minutes', { count: formatNumber(minutes, locale) })} />
      <StatTile label={t('home.strip.cost')} valueTestId="home-strip-cost" value={strip.reported_cost_usd == null ? t('home.strip.notReported') : formatCurrency(strip.reported_cost_usd, locale)} hint={t('home.strip.costHint')} />
    </div>
  );
}
