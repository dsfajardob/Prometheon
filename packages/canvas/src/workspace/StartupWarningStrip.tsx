import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { StartupWarning } from '@prometheon/contracts';
import { createEnvironmentApiClient } from '@prometheon/domain';
import type { EnvironmentApiClient } from '@prometheon/domain';
import { Button, getLocale, part, translate } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

/** The warnings dismissed in this browser, by kind and path: a UI preference, like the theme. */
export const DISMISSED_STARTUP_WARNINGS_KEY = 'prometheon.startupWarnings.dismissed.v1';
const MAX_REMEMBERED = 50;

/** One warning's identity: its kind and path. A new kind or another path is a new warning. */
export function startupWarningKey(warning: StartupWarning): string {
  return `${warning.kind}:${warning.path ?? ''}`;
}

function readDismissed(): ReadonlySet<string> {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(DISMISSED_STARTUP_WARNINGS_KEY) ?? '[]');
    return new Set(Array.isArray(parsed) ? parsed.filter((k): k is string => typeof k === 'string') : []);
  } catch {
    return new Set();
  }
}

function writeDismissed(keys: ReadonlySet<string>): void {
  try {
    window.localStorage.setItem(DISMISSED_STARTUP_WARNINGS_KEY, JSON.stringify([...keys].slice(-MAX_REMEMBERED)));
  } catch {
    // A full or blocked storage only means the strip comes back after a reload.
  }
}

/**
 * One dismissible line over every page while the daemon reports a start warning; nothing when it
 * reports none or cannot be read. A dismissed warning stays dismissed across reloads.
 */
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
  const [dismissed, setDismissed] = useState<ReadonlySet<string>>(readDismissed);
  useEffect(() => {
    let live = true;
    client.getHealth().then(
      (h) => { if (live) setWarnings(h.startup_warnings ?? []); },
      () => undefined,
    );
    return (): void => { live = false; };
  }, [client]);
  const shown = warnings.filter((w) => !dismissed.has(startupWarningKey(w)));
  if (shown.length === 0) return null;
  const dismiss = (): void => {
    const next = new Set([...dismissed, ...shown.map(startupWarningKey)]);
    writeDismissed(next);
    setDismissed(next);
  };
  return (
    <div role="status" {...part('alert', { tone: 'warning' })} data-testid="startup-warning-strip" className="flex items-center gap-3 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground">
      <span className="min-w-0 flex-1 truncate">
        {shown.map((w) => (
          <span key={startupWarningKey(w)} className="mr-2">
            {w.message}
            {w.path != null ? <span className="ml-1.5 font-mono text-muted-foreground">{w.path}</span> : null}
          </span>
        ))}
      </span>
      <Button variant="ghost" size="sm" testId="startup-warning-dismiss" onClick={dismiss}>{translate(getLocale(), 'ui.common.dismiss')}</Button>
    </div>
  );
}
