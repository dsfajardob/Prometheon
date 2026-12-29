import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { StartupWarning } from '@prometheon/contracts';
import { createEnvironmentApiClient } from '@prometheon/domain';
import type { EnvironmentApiClient } from '@prometheon/domain';
import { Button, getLocale, part, translate } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

/** One dismissible line over every page while the daemon reports a start warning; nothing when it reports none or cannot be read. */
export function StartupWarningStrip(props: {
  readonly apiBaseUrl?: string | undefined;
  readonly client?: Pick<EnvironmentApiClient, 'getHealth'> | undefined;
}): ReactElement | null {
  const { apiBaseUrl } = props;
  const client = useMemo(
    () => props.client ?? createEnvironmentApiClient(apiBaseUrl ?? resolveApiBaseUrl()),
    [props.client, apiBaseUrl],
  );
  const [warnings, setWarnings] = useState<readonly StartupWarning[]>([]);
  const [dismissed, setDismissed] = useState<boolean>(false);
  useEffect(() => {
    let live = true;
    client.getHealth().then(
      (h) => { if (live) setWarnings(h.startup_warnings ?? []); },
      () => undefined,
    );
    return (): void => { live = false; };
  }, [client]);
  if (dismissed || warnings.length === 0) return null;
  return (
    <div role="status" {...part('alert', { tone: 'warning' })} data-testid="startup-warning-strip" className="flex items-center gap-3 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground">
      <span className="min-w-0 flex-1 truncate">
        {warnings.map((w) => (
          <span key={`${w.kind}:${w.path ?? ''}`} className="mr-2">
            {w.message}
            {w.path != null ? <span className="ml-1.5 font-mono text-muted-foreground">{w.path}</span> : null}
          </span>
        ))}
      </span>
      <Button variant="ghost" size="sm" testId="startup-warning-dismiss" onClick={(): void => { setDismissed(true); }}>{translate(getLocale(), 'ui.common.dismiss')}</Button>
    </div>
  );
}
