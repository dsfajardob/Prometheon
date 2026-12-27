import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { LimitKind, PauseReason, Session, SessionCostLimitView } from '@prometheon/contracts';
import { Spec002ApiError, useDisclaimerStore } from '@prometheon/domain';
import type { PlansApiClient } from '@prometheon/domain';
import {
  Alert,
  AlertDescription,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Input,
  formatNumber,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, UseI18nResult } from '@prometheon/ui';
import { dollarsIn } from '../dashboard/consumptionWords';
import { Pause, Play } from 'lucide-react';
import { formatDateTimeStamp } from './sessionFormatters';

/** The controls that cut work, so they ask first. */
export type ConfirmedSessionControl = 'stop-now' | 'cancel' | 'finish';

const limitKey = (kind: LimitKind): MessageKey => `pause.limit.${kind}`;

function describePauseReason(reason: Exclude<PauseReason, { reason: 'disclaimer_required' }>, t: UseI18nResult['t']): string {
  switch (reason.reason) {
    case 'user':
      return t('pause.reason.user');
    case 'restart':
      return t('pause.reason.restart');
    case 'emergency_stop':
      return t('pause.reason.emergencyStop');
    case 'quota':
      return t('pause.limit.quota');
    case 'limit':
      return t(limitKey(reason.kind));
    case 'failure':
      // The daemon's message stays as sent.
      return t('pause.reason.failure', { message: reason.message });
    default: {
      const unreachable: never = reason;
      return unreachable;
    }
  }
}

/** What a session paused at its cost limit offers: its billed money and limit, a higher limit, or Stop. */
export interface CostLimitControls {
  readonly plansClient: Pick<PlansApiClient, 'saveSessionCostLimit' | 'sessionCostLimit'> | null;
  /** Ends the session (asks first). */
  readonly onStop: () => void;
}

export interface SessionPauseBannerProps {
  readonly session: Session;
  readonly busy: boolean;
  readonly onStopNow: () => void;
  readonly onResume: () => void;
  readonly costLimit?: CostLimitControls | undefined;
}

export function isPausedAtCostLimit(session: Session): boolean {
  const reason = session.pause_reason;
  return session.status === 'Paused' && reason?.reason === 'limit' && reason.kind === 'billed_cost';
}

/** The billed money so far and a higher limit for this session only, then Resume; or Stop. */
function RaiseCostLimit(props: { readonly session: Session; readonly busy: boolean; readonly controls: CostLimitControls; readonly onResume: () => void }): ReactElement {
  const { session, busy, controls, onResume } = props;
  const [view, setView] = useState<SessionCostLimitView | null>(null);
  const [draft, setDraft] = useState<string>('');
  const [saving, setSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const { locale, t } = useI18n();
  useEffect((): (() => void) | undefined => {
    const client = controls.plansClient;
    if (client === null) return undefined;
    let live = true;
    client.sessionCostLimit(session.id).then((found) => { if (live) setView(found); }, (): void => undefined);
    return (): void => { live = false; };
  }, [controls.plansClient, session.id]);
  const raise = async (): Promise<void> => {
    const max = Number(draft.trim());
    const client = controls.plansClient;
    if (!Number.isFinite(max) || max <= 0) { setError(t('pause.cost.badAmount')); return; }
    if (view !== null && max <= view.billed_usd) { setError(t('pause.cost.moreThan', { value: dollarsIn(view.billed_usd, locale) })); return; }
    if (client === null) return;
    setSaving(true);
    setError(null);
    try {
      await client.saveSessionCostLimit(session.id, max);
      onResume();
    } catch (err: unknown) {
      setError(err instanceof Spec002ApiError ? (err.fields[0]?.message ?? err.detail) : t('pause.cost.saveFailed'));
    } finally {
      setSaving(false);
    }
  };
  return (
    <span className="flex flex-wrap items-center gap-1.5">
      {view !== null ? (
        <span data-testid="session-cost-limit-billed" className="text-xs text-muted-foreground">
          <span className="tabular-nums">{view.max_billed_usd == null
            ? t('pause.cost.billed', { value: dollarsIn(view.billed_usd, locale) })
            : t('pause.cost.billedOfLimit', { value: dollarsIn(view.billed_usd, locale), limit: dollarsIn(view.max_billed_usd, locale) })}</span>
          {view.billed_unpriced_runs > 0 ? <span className="tabular-nums">{` · ${t(view.billed_unpriced_runs === 1 ? 'pause.cost.unpriced.one' : 'pause.cost.unpriced.other', { n: formatNumber(view.billed_unpriced_runs, locale) })}`}</span> : null}
        </span>
      ) : null}
      <Input
        type="number" min={0} step={0.5} value={draft} ariaLabel={t('pause.cost.newLimitLabel')} ariaInvalid={error !== null}
        testId="session-cost-limit-input" className="h-7 w-24 text-xs tabular-nums" placeholder={t('pause.cost.newLimitPlaceholder')}
        onChange={(event): void => { setDraft(event.target.value); setError(null); }}
      />
      <Button variant="primary" size="sm" testId="session-cost-limit-raise" disabled={busy || saving || draft.trim() === '' || controls.plansClient === null} onClick={(): void => { void raise(); }}>
        {t('pause.cost.raise')}
      </Button>
      <Button variant="ghost" size="sm" testId="session-cost-limit-stop" disabled={busy} onClick={controls.onStop}>
        {t('pause.cost.stop')}
      </Button>
      {error !== null ? <span role="alert" className="text-xs text-status-error">{error}</span> : null}
    </span>
  );
}

/** Session-wide notice above every view while the session is pausing or paused. */
export function SessionPauseBanner(props: SessionPauseBannerProps): ReactElement | null {
  const { session, busy, onStopNow, onResume, costLimit } = props;
  const { locale, t } = useI18n();
  const reason = session.pause_reason;
  // A Paused status with no reason is only a session waiting between turns: nothing paused it.
  if (session.status !== 'Pausing' && (session.status !== 'Paused' || reason == null)) return null;
  const runs = session.finishing_runs_count ?? 0;
  const forDisclaimer = reason?.reason === 'disclaimer_required';
  const because = reason == null ? '' : reason.reason === 'disclaimer_required' ? t('pause.disclaimer') : t('pause.because', { reason: describePauseReason(reason, t) });
  return (
    <Alert testId="session-pause-banner" className="mx-4 mt-1">
      <div className="flex items-center justify-between gap-3">
        <AlertDescription className="flex min-w-0 items-center gap-2">
          <Pause className="size-3.5 shrink-0 text-status-idle" aria-hidden="true" />
          {session.status === 'Pausing' ? (
            <span>
              <span className="font-medium">{t('pause.pausing')} </span>
              <span className="tabular-nums">{t(runs === 1 ? 'pause.finishing.one' : 'pause.finishing.other', { n: formatNumber(runs, locale) })}</span>
              {t('pause.thenWaits')}
            </span>
          ) : (
            <span className="truncate" title={because}>
              <span className="font-medium">{t('pause.pausedSince')} </span>
              <span className="tabular-nums">{formatDateTimeStamp(session.paused_at_utc_ms)}</span>
              {forDisclaimer ? `. ${because}` : ` ${because}`}
            </span>
          )}
        </AlertDescription>
        {session.status === 'Pausing' ? (
          <Button variant="ghost" size="sm" testId="session-pause-stop-now" disabled={busy} onClick={onStopNow}>
            {t('pause.stopNow')}
          </Button>
        ) : costLimit !== undefined && isPausedAtCostLimit(session) ? (
          <RaiseCostLimit session={session} busy={busy} controls={costLimit} onResume={onResume} />
        ) : (
          <span className="flex items-center gap-1.5">
            {forDisclaimer ? (
              <Button variant="ghost" size="sm" testId="session-pause-disclaimer" onClick={(): void => { useDisclaimerStore.getState().openPrompt(); }}>
                {t('pause.readDisclaimer')}
              </Button>
            ) : null}
            <Button variant="primary" size="sm" testId="session-pause-resume" disabled={busy} onClick={onResume}>
              <Play />
              {t('pause.resume')}
            </Button>
          </span>
        )}
      </div>
    </Alert>
  );
}

const CONFIRM_TEXT: Readonly<Record<ConfirmedSessionControl, { readonly title: MessageKey; readonly body: MessageKey; readonly go: MessageKey }>> = {
  'stop-now': { title: 'pause.confirm.stopNow.title', body: 'pause.confirm.stopNow.body', go: 'pause.stopNow' },
  cancel: { title: 'pause.confirm.cancel.title', body: 'pause.confirm.cancel.body', go: 'pause.confirm.cancel.go' },
  finish: { title: 'pause.confirm.finish.title', body: 'pause.confirm.finish.body', go: 'pause.confirm.finish.go' },
};

export interface SessionControlConfirmProps {
  readonly action: ConfirmedSessionControl | null;
  readonly onConfirm: (action: ConfirmedSessionControl) => void;
  readonly onClose: () => void;
}

/** Asks before a control that cuts work; the safe choice has the focus. */
export function SessionControlConfirm(props: SessionControlConfirmProps): ReactElement {
  const { action, onConfirm, onClose } = props;
  const { t } = useI18n();
  const text = action === null ? null : CONFIRM_TEXT[action];
  return (
    <AlertDialog open={action !== null} onOpenChange={(open): void => { if (!open) onClose(); }}>
      <AlertDialogContent testId="session-control-confirm">
        <AlertDialogHeader>
          <AlertDialogTitle>{text === null ? '' : t(text.title)}</AlertDialogTitle>
          <AlertDialogDescription>{text === null ? '' : t(text.body)}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button variant="ghost" size="sm" autoFocus testId="session-control-confirm-keep" onClick={onClose}>
            {t('pause.confirm.keep')}
          </Button>
          <Button variant="destructive" size="sm" testId="session-control-confirm-go" onClick={(): void => { if (action !== null) onConfirm(action); }}>
            {text === null ? '' : t(text.go)}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
