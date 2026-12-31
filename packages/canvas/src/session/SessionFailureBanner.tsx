import { useState } from 'react';
import type { ReactElement } from 'react';
import { describeFailure, sessionFailure } from '@prometheon/contracts';
import type { FailureInfo, InvocationRecord, Session } from '@prometheon/contracts';
import { useAttentionStore, useSessionStore } from '@prometheon/domain';
import type { ProblemView } from '@prometheon/inspectors';
import { Button, FailureNotice, FailureReasonLine, failureNextText, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

/** The failure the session recorded for the run `record` is part of: its agent's own, else its
 * step's when that step's failure names the same run and node. Pure. */
export function invocationFailure(session: Pick<Session, 'turns'>, record: Pick<InvocationRecord, 'run_id' | 'node_id' | 'turn_id'>): FailureInfo | null {
  const same = (f: FailureInfo | null | undefined): f is FailureInfo => f != null && f.run_id === record.run_id && f.node_id === record.node_id;
  for (const turn of session.turns) {
    if (turn.status !== 'Failed') continue;
    const own = turn.agents.map((a) => a.failure).find(same);
    if (own !== undefined) return own;
    if (same(turn.failure)) return turn.failure;
  }
  return null;
}

/** A failure in the inspect drawer's three parts, in the same words as the session's banner. */
export function failureProblem(failure: FailureInfo, t: (key: MessageKey, params?: MessageParams) => string, locale: string): ProblemView {
  const described = describeFailure(failure);
  return {
    summary: t(described.keys.title),
    why: described.said ?? t(described.keys.why),
    whatToDo: failureNextText(described, t, locale),
  };
}

export interface SessionFailureBannerProps {
  readonly session: Session;
  /** Shows the failed step (its Turn view). */
  readonly onOpenStep: (turnId: string) => void;
  /** Opens the log of the run and node that failed; absent where no log can be opened. */
  readonly onOpenLog?: ((runId: string, nodeId: string) => void) | undefined;
  /** The session's open view: its "Details" start closed in each view, so the banner stays short. */
  readonly view?: string | undefined;
}

/**
 * Right under the session header, for as long as a step of the session is failed: what failed,
 * why it usually happens, what to do next and the main actions (Retry step, Open the log, Open
 * the step), the raw words behind "Details", which close when another view opens. The first
 * failed step in step order speaks for the session; the others say so on the turn line.
 */
export function SessionFailureBanner(props: SessionFailureBannerProps): ReactElement | null {
  const { session, onOpenStep, onOpenLog, view } = props;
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
        if (!ok) {
          setRetryError(useSessionStore.getState().errorMessage ?? t('turn.retryFailed'));
          return;
        }
        // The same retry as Home's "Needs you" row: that row has done its work too.
        useAttentionStore.getState().dropItem(`att_turn_failed_${turn.id}`);
      });
  };
  return (
    <div className="mx-4 mt-1 flex flex-col gap-1">
      <FailureNotice
        key={view ?? ''}
        failure={failure}
        heading={t('failure.stepFailed', { step: turn.title })}
        testId="session-failure-banner"
        actions={
          <>
            <Button variant="primary" size="xs" testId="session-failure-retry" disabled={busy} ariaBusy={busy} title={failure.keeps_files === true ? t('turn.retryKeepsFiles') : undefined} onClick={retry}>
              {t('ui.error.tryAgain')}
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
