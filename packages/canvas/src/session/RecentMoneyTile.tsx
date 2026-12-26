import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { UsageTotals } from '@prometheon/contracts';
import { createUsageApiClient, moneyShown, useSessionStore } from '@prometheon/domain';
import type { UsageApiClient } from '@prometheon/domain';
import { StatTile } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

const THIRTY_DAYS_MS = 30 * 24 * 60 * 60 * 1000;

/** The daemon's totals of the last 30 days, read again when `changedAt` moves; `null` until read or with no daemon. */
export function useRecentUsageTotals(changedAt: number, client?: UsageApiClient | null): UsageTotals | null {
  const sessionClient = useSessionStore((state) => state.client);
  const usageClient = useMemo(
    () => client ?? (sessionClient == null ? null : createUsageApiClient(resolveApiBaseUrl())),
    [client, sessionClient],
  );
  const [read, setRead] = useState<{ readonly changedAt: number; readonly totals: UsageTotals } | null>(null);
  useEffect((): (() => void) | undefined => {
    const readTotals = usageClient?.usageTotals;
    if (readTotals === undefined) return undefined;
    let live = true;
    readTotals(Date.now() - THIRTY_DAYS_MS)
      .then((found) => { if (live) setRead({ changedAt, totals: found }); })
      .catch((): void => undefined);
    return (): void => { live = false; };
  }, [usageClient, changedAt]);
  // The latest read is kept on screen while a newer one is on its way.
  return read?.totals ?? null;
}

/** "Cost" over the last 30 days: what billed runs cost, and what plan runs would cost on the API. */
export function RecentMoneyTile(props: { readonly totals: UsageTotals | null }): ReactElement {
  const shown = moneyShown(props.totals);
  const hint = [`${shown.apiEquivalent} API-equivalent`, ...shown.notes].join(' · ');
  return <StatTile label="Billed" value={shown.billed} hint={hint} valueTestId="recent-billed" />;
}
