import { useState } from 'react';
import type { ReactElement } from 'react';
import { describeFailure, sessionFailure } from '@prometheon/contracts';
import type { Session } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { Button, FailureNotice, FailureReasonLine, useI18n } from '@prometheon/ui';

export interface SessionFailureBannerProps {
  readonly session: Session;
  /** Shows the failed step (its Turn view). */
  readonly onOpenStep: (turnId: string) => void;
  /** Opens the log of the run and node that failed; absent where no log can be opened. */
  readonly onOpenLog?: ((runId: string, nodeId: string) => void) | undefined;
}

/**
 * Right under the session header, for as long as a step of the session is failed: what failed,
 * why it usually happens, what to do next and the main actions (Retry step, Open the log, Open
 * the step), the raw words behind "Details". The first failed step in step order speaks for the
 * session; the others say so on the turn line.
 */
export function SessionFailureBanner(props: SessionFailureBannerProps): ReactElement | null {
  const { session, onOpenStep, onOpenLog } = props;
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [retryError, setRetryError] = useState<string | null>(null);
  const found = sessionFailure(session);
  if (found === null) return null;
  const { turn, failure } = found;
  const log = describeFailure(failure).log;
  const retry = (): void => {
    setBusy(true);
    setRetryError(null);
    void useSessionStore
      .getState()
      .retryTurn(session.id, turn.id)
      .then((ok) => {
        setBusy(false);
        if (!ok) setRetryError(useSessionStore.getState().errorMessage ?? t('turn.retryFailed'));
      });
  };
  return (
    <div className="mx-4 mt-1 flex flex-col gap-1">
      <FailureNotice
        failure={failure}
        heading={t('failure.stepFailed', { step: turn.title })}
        testId="session-failure-banner"
        actions={
          <>
            <Button variant="secondary" size="xs" testId="session-failure-retry" disabled={busy} ariaBusy={busy} onClick={retry}>
              {t('failure.retry')}
            </Button>
            {log !== null && onOpenLog !== undefined ? (
              <Button
                variant="ghost"
                size="xs"
                testId="session-failure-open-log"
                onClick={(): void => {
                  onOpenLog(log.runId, log.nodeId);
                }}
              >
                {t('failure.openLog')}
              </Button>
            ) : null}
            <Button
              variant="ghost"
              size="xs"
              testId="session-failure-open-step"
              onClick={(): void => {
                onOpenStep(turn.id);
              }}
            >
              {t('failure.openStep')}
            </Button>
          </>
        }
      />
      {retryError !== null ? (
        <p role="alert" data-testid="session-failure-retry-error" className="px-1 text-xs text-status-error">
          {retryError}
        </p>
      ) : null}
    </div>
  );
}

/** One quiet line for a session row of a list: which step failed and why, for a failed session. */
export function SessionFailureLine(props: { readonly session: Session; readonly testId: string }): ReactElement | null {
  const { session, testId } = props;
  const { t } = useI18n();
  if (session.status !== 'Failed') return null;
  const found = sessionFailure(session);
  if (found === null) return null;
  return (
    <span className="flex min-w-0 items-baseline gap-1 text-2xs">
      <span className="shrink-0 text-status-error">{t('failure.stepFailed', { step: found.turn.title })}:</span>
      <FailureReasonLine failure={found.failure} testId={testId} className="text-muted-foreground" />
    </span>
  );
}
