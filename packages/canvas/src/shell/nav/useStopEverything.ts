import { useMemo, useState } from 'react';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { formatNumber, toast, useI18n } from '@prometheon/ui';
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
  const { locale, t } = useI18n();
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
      if (error !== null) {
        toast.error(t('shell.sidebar.stopFailed', { error }));
        return;
      }
      const { emergencyStopReport: report, recoveryBanner: banner } = useSessionStore.getState();
      const stoppedSessions = report?.stopped_session_ids.length ?? 0;
      const cutRuns = report?.cut_run_count ?? 0;
      if (stoppedSessions > 0 || cutRuns > 0) {
        const sessionsText = t(
          stoppedSessions === 1 ? 'projectsPage.sessionCount.one' : 'projectsPage.sessionCount.other',
          { n: formatNumber(stoppedSessions, locale) },
        );
        const runsText = t(
          cutRuns === 1 ? 'projectsPage.overview.runsCount.one' : 'projectsPage.overview.runsCount.other',
          { n: formatNumber(cutRuns, locale) },
        );
        toast.info(t('shell.sidebar.stopDone', { sessions: sessionsText, runs: runsText }));
        return;
      }
      if (banner?.triggers_suspended === true) {
        toast.info(t('shell.sidebar.stopDoneTriggers'));
        return;
      }
      toast.info(t('shell.sidebar.stopIdle'));
    });
  };
  const hint = stopError !== null ? t('shell.sidebar.stopFailed', { error: stopError }) : t('shell.sidebar.stopHint');
  return { stopping, error: stopError, hint, stop };
}
