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
import { formatSafeThemeKeys } from './themeRuntimeHost';

export interface RawCssWarningDialogProps {
  readonly open: boolean;
  readonly busy?: boolean | undefined;
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}

/**
 * Locked warning dialog shown before turning on Settings → Appearance → Raw theme CSS (developer)
 * (§4.3, §4.6, D-104). Always wears the built-in theme (`<Protected level="locked">`), starts focus
 * on Cancel, and arms "Allow raw CSS" late (800 ms).
 */
export function RawCssWarningDialog(props: RawCssWarningDialogProps): ReactElement {
  const { open, busy = false, onCancel, onConfirm } = props;
  const { t } = useI18n();
  const { guard } = useArmedConfirm(open ? 'raw-css-warning' : null);

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen): void => {
        if (!nextOpen && !busy) onCancel();
      }}
    >
      <Protected level="locked" as="div">
        <DialogContent testId="raw-css-warning-dialog" className="max-w-lg">
          <DialogHeader>
            <DialogTitle>{t('themes.rawCss.warning.title')}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 px-5 py-4 text-xs text-foreground">
            <div
              {...part('alert', { tone: 'warning' })}
              className="flex items-start gap-2.5 rounded-md border border-status-warning/40 bg-status-warning/10 p-3"
            >
              <Icon name="shield-alert" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-status-warning" />
              <div className="min-w-0 flex-1 space-y-2">
                <p>{t('themes.rawCss.warning.anything')}</p>
                <p>{t('themes.rawCss.warning.risks')}</p>
                <p>{t('themes.rawCss.warning.limits')}</p>
                <p className="font-medium">
                  {t('themes.rawCss.warning.advice', { keys: formatSafeThemeKeys() })}
                </p>
              </div>
            </div>
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              testId="raw-css-warning-cancel"
              autoFocus
              disabled={busy}
              onClick={onCancel}
            >
              {t('themes.rawCss.warning.cancel')}
            </Button>
            <Button
              type="button"
              variant="danger"
              size="sm"
              testId="raw-css-warning-confirm"
              disabled={busy}
              onClick={(event): void => {
                guard((_e: typeof event): void => { onConfirm(); })(event);
              }}
            >
              {t('themes.rawCss.warning.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Protected>
    </Dialog>
  );
}
