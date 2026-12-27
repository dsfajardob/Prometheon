import { useMemo, useState } from 'react';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { useI18n } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../../origin';

export interface StopEverything {
  readonly stopping: boolean;
  /** Why the last stop failed; null when it did not. */
  readonly error: string | null;
  /** What the button and its alert say: the failure, or what Stop everything does. */
  readonly hint: string;
  /** No confirmation: one call stops every session, cuts its runs and holds triggers back. */
  readonly stop: () => void;
}

/**
 * Stop everything's state, kept here so any navigation can draw its button. Where it goes:
 * `recoveryClient`, else the session store's client, else the daemon here.
 */
export function useStopEverything(recoveryClient: RecoveryClient | undefined): StopEverything {
  const { t } = useI18n();
  const sessionClient = useSessionStore((state) => state.client);
  const stopClient = useMemo<RecoveryClient>(
    () => recoveryClient ?? sessionClient ?? createSpec003ApiClient(resolveApiBaseUrl()),
    [recoveryClient, sessionClient],
  );
  const [stopping, setStopping] = useState<boolean>(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const stop = (): void => {
    setStopping(true);
    setStopError(null);
    void useSessionStore.getState().recoveryAction('emergency-stop', stopClient).then((error): void => {
      setStopping(false);
      setStopError(error);
    });
  };
  const hint = stopError !== null ? t('shell.sidebar.stopFailed', { error: stopError }) : t('shell.sidebar.stopHint');
  return { stopping, error: stopError, hint, stop };
}
