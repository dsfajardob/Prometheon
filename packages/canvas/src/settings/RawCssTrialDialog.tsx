import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import {
  Button,
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Icon,
  Protected,
  part,
  useArmedConfirm,
  useI18n,
} from '@prometheon/ui';

/** Duration the locked trial-end dialog waits before auto-reverting (§4.6). */
export const RAW_CSS_TRIAL_DECISION_SECONDS: number = 30;

export interface RawCssTrialDialogProps {
  readonly open: boolean;
  readonly packName: string;
  /** Unique key per trial subject so "Keep it" arms late (800 ms) on every dialog opening. */
  readonly armKey: string | null;
  readonly busy?: boolean | undefined;
  readonly error?: string | null | undefined;
  readonly onKeep: () => void;
  readonly onWithoutRawCss: () => void;
  readonly onGoBack: () => void;
}

/**
 * Locked dialog shown after the 15-second raw CSS trial finishes (§4.3, §4.6, D-104).
 * Mounting inside `<Protected level="locked">` synchronously suspends raw CSS before the dialog
 * enters the DOM. Focus starts on "Go back", "Keep it" arms late (800 ms), and no answer within
 * 30 seconds (or dismissing the dialog) reverts via "Go back".
 */
export function RawCssTrialDialog(props: RawCssTrialDialogProps): ReactElement {
  const {
    open,
    packName,
    armKey,
    busy = false,
    error = null,
    onKeep,
    onWithoutRawCss,
    onGoBack,
  } = props;
  const { t } = useI18n();
  const countdownKey = open ? (armKey ?? '__open__') : null;
  const [tick, setTick] = useState<{ readonly key: string; readonly value: number } | null>(null);
  const remaining = countdownKey !== null && tick?.key === countdownKey
    ? tick.value
    : RAW_CSS_TRIAL_DECISION_SECONDS;
  const { guard } = useArmedConfirm(open ? armKey : null);
  const onGoBackRef = useRef(onGoBack);
  useEffect(() => {
    onGoBackRef.current = onGoBack;
  }, [onGoBack]);

  useEffect(() => {
    if (countdownKey === null) return undefined;
    let left = RAW_CSS_TRIAL_DECISION_SECONDS;
    const interval = window.setInterval(() => {
      left -= 1;
      if (left <= 0) {
        window.clearInterval(interval);
        setTick({ key: countdownKey, value: 0 });
        onGoBackRef.current();
        return;
      }
      setTick({ key: countdownKey, value: left });
    }, 1000);
    return (): void => {
      window.clearInterval(interval);
    };
  }, [countdownKey]);

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen): void => {
        if (!nextOpen && !busy) onGoBack();
      }}
    >
      <Protected level="locked" as="div">
        <DialogContent testId="raw-css-trial-dialog" className="max-w-lg">
          <DialogHeader>
            <DialogTitle>{t('themes.trial.title', { name: packName })}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 px-5 py-4 text-xs text-foreground">
            <div
              {...part('alert', { tone: 'warning' })}
              className="flex items-start gap-2.5 rounded-md border border-status-warning/40 bg-status-warning/10 p-3"
            >
              <Icon name="shield-alert" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-status-warning" />
              <div className="min-w-0 flex-1 space-y-1">
                <p>{t('themes.trial.body')}</p>
                <p className="tabular-nums text-muted-foreground" data-testid="raw-css-trial-countdown">
                  {t(remaining === 1 ? 'themes.trial.countdown.one' : 'themes.trial.countdown.other', { n: remaining })}
                </p>
              </div>
            </div>
            {error !== null ? (
              <p
                role="alert"
                data-testid="raw-css-trial-error"
                {...part('alert', { tone: 'danger' })}
                className="rounded-md border border-status-error/40 bg-status-error/10 px-3 py-2 text-xs text-status-error"
              >
                {error}
              </p>
            ) : null}
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              testId="raw-css-trial-back"
              autoFocus
              disabled={busy}
              onClick={onGoBack}
            >
              {t('themes.trial.back')}
            </Button>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              testId="raw-css-trial-without-raw"
              disabled={busy}
              onClick={onWithoutRawCss}
            >
              {t('themes.trial.withoutRawCss')}
            </Button>
            <Button
              type="button"
              variant="primary"
              size="sm"
              testId="raw-css-trial-keep"
              disabled={busy}
              onClick={(event): void => {
                guard((_e: typeof event): void => { onKeep(); })(event);
              }}
            >
              {t('themes.trial.keep')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Protected>
    </Dialog>
  );
}
