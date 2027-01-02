import { useEffect, useState } from 'react';
import type { HomeStripResponse } from '@prometheon/contracts';
import type { Spec002ApiClient } from '@prometheon/domain';

/**
 * The last 30 days as the daemon kept them: the numbers of the sessions that finished. `null` until
 * read, without a daemon, or when it cannot be read (nothing is shown rather than made up).
 */
export function useHomeStrip(client: Pick<Spec002ApiClient, 'getHomeStrip'> | undefined, changedAt = 0): HomeStripResponse | null {
  const load = client?.getHomeStrip;
  const [read, setRead] = useState<{ readonly changedAt: number; readonly strip: HomeStripResponse } | null>(null);
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load().then((strip) => { if (live) setRead({ changedAt, strip }); }, () => { /* Nothing is shown rather than made up. */ });
    return (): void => { live = false; };
  }, [load, changedAt]);
  // The latest read stays on screen while a newer one is on its way.
  return read?.strip ?? null;
}
