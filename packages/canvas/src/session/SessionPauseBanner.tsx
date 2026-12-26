import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { LimitKind, PauseReason, Session, SessionCostLimitView } from '@prometheon/contracts';
import { Spec002ApiError, formatDollars, useDisclaimerStore } from '@prometheon/domain';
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
} from '@prometheon/ui';
import { Pause, Play } from 'lucide-react';
import { formatDateTimeStamp } from './sessionFormatters';

/** The controls that cut work, so they ask first. */
export type ConfirmedSessionControl = 'stop-now' | 'cancel' | 'finish';

const LIMIT_TEXT: Readonly<Record<LimitKind, string>> = {
  rounds: 'it reached its round limit',
  wall_clock: 'it reached its time limit',
  token_budget: 'it used up its token budget',
  quota: 'a CLI reached its usage quota',
  conversation: 'a conversation ran out of messages',
  billed_cost: 'its billed runs reached the session cost limit',
};

/** The one sentence the UI shows for a session held back by the disclaimer. */
const DISCLAIMER_REFUSAL = 'Accept the disclaimer to continue.';

function describePauseReason(reason: Exclude<PauseReason, { reason: 'disclaimer_required' }>): string {
  switch (reason.reason) {
    case 'user':
      return 'you paused it';
    case 'restart':
      return 'the app restarted';
    case 'emergency_stop':
      return 'you stopped everything';
    case 'quota':
      return 'a CLI reached its usage quota';
    case 'limit':
      return LIMIT_TEXT[reason.kind];
    case 'failure':
      return `something failed: ${reason.message}`;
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
    if (!Number.isFinite(max) || max <= 0) { setError('Enter an amount in dollars above 0.'); return; }
    if (view !== null && max <= view.billed_usd) { setError(`Enter more than the ${formatDollars(view.billed_usd)} billed so far.`); return; }
    if (client === null) return;
    setSaving(true);
    setError(null);
    try {
      await client.saveSessionCostLimit(session.id, max);
      onResume();
    } catch (err: unknown) {
      setError(err instanceof Spec002ApiError ? (err.fields[0]?.message ?? err.detail) : 'The limit could not be saved.');
    } finally {
      setSaving(false);
    }
  };
  return (
    <span className="flex flex-wrap items-center gap-1.5">
      {view !== null ? (
        <span data-testid="session-cost-limit-billed" className="text-xs text-muted-foreground">
          Billed so far <span className="tabular-nums text-foreground">{formatDollars(view.billed_usd)}</span>
          {view.max_billed_usd == null ? null : <>{' of a '}<span className="tabular-nums text-foreground">{formatDollars(view.max_billed_usd)}</span>{' limit'}</>}
          {view.billed_unpriced_runs > 0 ? <span className="tabular-nums">{` · ${String(view.billed_unpriced_runs)} billed ${view.billed_unpriced_runs === 1 ? 'run has' : 'runs have'} no price and ${view.billed_unpriced_runs === 1 ? 'is' : 'are'} not counted`}</span> : null}
        </span>
      ) : null}
      <Input
        type="number" min={0} step={0.5} value={draft} ariaLabel="New cost limit in dollars" ariaInvalid={error !== null}
        testId="session-cost-limit-input" className="h-7 w-24 text-xs tabular-nums" placeholder="New limit $"
        onChange={(event): void => { setDraft(event.target.value); setError(null); }}
      />
      <Button variant="primary" size="sm" testId="session-cost-limit-raise" disabled={busy || saving || draft.trim() === '' || controls.plansClient === null} onClick={(): void => { void raise(); }}>
        Raise the limit for this session
      </Button>
      <Button variant="ghost" size="sm" testId="session-cost-limit-stop" disabled={busy} onClick={controls.onStop}>
        Stop
      </Button>
      {error !== null ? <span role="alert" className="text-xs text-status-error">{error}</span> : null}
    </span>
  );
}

/** Session-wide notice above every view while the session is pausing or paused. */
export function SessionPauseBanner(props: SessionPauseBannerProps): ReactElement | null {
  const { session, busy, onStopNow, onResume, costLimit } = props;
  const reason = session.pause_reason;
  // A Paused status with no reason is only a session waiting between turns: nothing paused it.
  if (session.status !== 'Pausing' && (session.status !== 'Paused' || reason == null)) return null;
  const runs = session.finishing_runs_count ?? 0;
  const forDisclaimer = reason?.reason === 'disclaimer_required';
  const because = reason == null ? '' : reason.reason === 'disclaimer_required' ? DISCLAIMER_REFUSAL : `because ${describePauseReason(reason)}.`;
  return (
    <Alert testId="session-pause-banner" className="mx-4 mt-1">
      <div className="flex items-center justify-between gap-3">
        <AlertDescription className="flex min-w-0 items-center gap-2">
          <Pause className="size-3.5 shrink-0 text-status-idle" aria-hidden="true" />
          {session.status === 'Pausing' ? (
            <span>
              <span className="font-medium">Pausing: </span>
              <span className="tabular-nums">{`${String(runs)} ${runs === 1 ? 'run' : 'runs'} finishing`}</span>
              {', then the session waits for you.'}
            </span>
          ) : (
            <span className="truncate" title={because}>
              <span className="font-medium">Paused since </span>
              <span className="tabular-nums">{formatDateTimeStamp(session.paused_at_utc_ms)}</span>
              {forDisclaimer ? `. ${because}` : ` ${because}`}
            </span>
          )}
        </AlertDescription>
        {session.status === 'Pausing' ? (
          <Button variant="ghost" size="sm" testId="session-pause-stop-now" disabled={busy} onClick={onStopNow}>
            Stop now
          </Button>
        ) : costLimit !== undefined && isPausedAtCostLimit(session) ? (
          <RaiseCostLimit session={session} busy={busy} controls={costLimit} onResume={onResume} />
        ) : (
          <span className="flex items-center gap-1.5">
            {forDisclaimer ? (
              <Button variant="ghost" size="sm" testId="session-pause-disclaimer" onClick={(): void => { useDisclaimerStore.getState().openPrompt(); }}>
                Read the disclaimer
              </Button>
            ) : null}
            <Button variant="primary" size="sm" testId="session-pause-resume" disabled={busy} onClick={onResume}>
              <Play />
              Resume
            </Button>
          </span>
        )}
      </div>
    </Alert>
  );
}

const CONFIRM_TEXT: Readonly<Record<ConfirmedSessionControl, { readonly title: string; readonly body: string; readonly keep: string; readonly go: string }>> = {
  'stop-now': {
    title: 'Stop the runs now?',
    body: 'The runs still going stop now. They start again from the beginning when you resume.',
    keep: 'Keep going',
    go: 'Stop now',
  },
  cancel: {
    title: 'Cancel this session?',
    body: 'The runs still going are cut and the session ends. You cannot resume it.',
    keep: 'Keep going',
    go: 'Cancel session',
  },
  finish: {
    title: 'Finish this session?',
    body: 'Steps not done yet are skipped and the session ends.',
    keep: 'Keep going',
    go: 'Finish session',
  },
};

export interface SessionControlConfirmProps {
  readonly action: ConfirmedSessionControl | null;
  readonly onConfirm: (action: ConfirmedSessionControl) => void;
  readonly onClose: () => void;
}

/** Asks before a control that cuts work; the safe choice has the focus. */
export function SessionControlConfirm(props: SessionControlConfirmProps): ReactElement {
  const { action, onConfirm, onClose } = props;
  const text = action === null ? null : CONFIRM_TEXT[action];
  return (
    <AlertDialog open={action !== null} onOpenChange={(open): void => { if (!open) onClose(); }}>
      <AlertDialogContent testId="session-control-confirm">
        <AlertDialogHeader>
          <AlertDialogTitle>{text?.title ?? ''}</AlertDialogTitle>
          <AlertDialogDescription>{text?.body ?? ''}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button variant="ghost" size="sm" autoFocus testId="session-control-confirm-keep" onClick={onClose}>
            {text?.keep ?? 'Keep going'}
          </Button>
          <Button variant="destructive" size="sm" testId="session-control-confirm-go" onClick={(): void => { if (action !== null) onConfirm(action); }}>
            {text?.go ?? ''}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
