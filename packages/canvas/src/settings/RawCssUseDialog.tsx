import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { InstalledThemePack, ThemeRawCssNotice } from '@prometheon/contracts';
import { ThemesApiError, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Protected,
  part,
  translate,
  useArmedConfirm,
  useI18n,
} from '@prometheon/ui';
import { PackNotice, RawCssNoticeBlock } from './PackNotice';
import { formatThemeRefusal } from './themeRuntimeHost';

export interface RawCssUseDialogProps {
  /** The installed pack whose raw CSS the user clicked "Use its raw CSS…" on, or `null` when closed. */
  readonly pack: InstalledThemePack | null;
  readonly client: ThemesApiClient;
  readonly onCancel: () => void;
  /** Called after `PUT /api/themes/{id}/raw-css` records consent for this pack version. */
  readonly onConfirmed: (updated: InstalledThemePack) => void;
}

/**
 * Locked per-pack raw CSS notice dialog (§4.3, §4.6, D-104).
 * Reads `GET /api/themes/{id}` on open so the notice always carries the full plain-text CSS and
 * the fresh `notice_hash`. Focus starts on Cancel, the checkbox and confirm button arm late
 * (800 ms, keyed by `raw_css.notice_hash`), and confirm stays disabled until the box is ticked.
 */
export function RawCssUseDialog(props: RawCssUseDialogProps): ReactElement {
  const { pack, client, onCancel, onConfirmed } = props;
  const { locale, t } = useI18n();
  const open = pack !== null;
  const packId = pack?.manifest.id ?? null;

  const [fetched, setFetched] = useState<{
    readonly forId: string;
    readonly notice: ThemeRawCssNotice | null;
    readonly error: string | null;
  } | null>(null);
  const [consentedFor, setConsentedFor] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [submitError, setSubmitError] = useState<string | null>(null);

  useEffect(() => {
    if (packId === null) return undefined;
    let live = true;
    client.get(packId).then(
      (detail): void => {
        if (!live) return;
        setFetched({ forId: packId, notice: detail.raw_css ?? null, error: null });
      },
      (err: unknown): void => {
        if (!live) return;
        const tr = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]): string =>
          translate(locale, key, params);
        const reason =
          err instanceof ThemesApiError && err.refusal !== null
            ? formatThemeRefusal(err.refusal, tr)
            : tr('themes.refusal.nothing_to_use');
        setFetched({ forId: packId, notice: null, error: reason });
      },
    );
    return (): void => {
      live = false;
    };
  }, [client, packId, locale]);

  const currentFetch = packId !== null && fetched?.forId === packId ? fetched : null;
  const fetchedNotice = currentFetch?.notice ?? null;
  const loadError = currentFetch?.error ?? null;
  const loading = packId !== null && currentFetch === null;
  const activeNotice = fetchedNotice ?? pack?.raw_css ?? null;
  const consented = activeNotice !== null && consentedFor === activeNotice.notice_hash;
  const armKey = open && fetchedNotice !== null ? fetchedNotice.notice_hash : null;
  const { guard } = useArmedConfirm(armKey);

  const handleClose = (): void => {
    setConsentedFor(null);
    setSubmitError(null);
    onCancel();
  };

  const handleConfirm = async (): Promise<void> => {
    if (pack === null || fetchedNotice === null || !consented || submitting) return;
    setSubmitting(true);
    setSubmitError(null);
    try {
      const updated = await useThemePackStore.getState().setRawCss(client, pack.manifest.id, {
        use: true,
        confirmed_notice_hash: fetchedNotice.notice_hash,
      });
      setConsentedFor(null);
      onConfirmed(updated);
    } catch (err: unknown) {
      const reason =
        err instanceof ThemesApiError && err.refusal !== null
          ? formatThemeRefusal(err.refusal, t)
          : t('themes.refusal.nothing_to_use');
      setSubmitError(reason);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen): void => {
        if (!nextOpen && !submitting) handleClose();
      }}
    >
      <Protected level="locked" as="div">
        <DialogContent testId="raw-css-use-dialog" className="max-w-xl">
          {pack !== null ? (
            <>
              <DialogHeader>
                <DialogTitle>{t('themes.rawCss.useTitle', { name: pack.manifest.name })}</DialogTitle>
              </DialogHeader>
              <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-5 py-4">
                <PackNotice
                  testId="raw-css-use-notice"
                  title={t('themes.rawCss.useTitle', { name: pack.manifest.name })}
                  authorLine={t('themes.notice.author', { author: pack.manifest.author })}
                >
                  {activeNotice !== null ? (
                    <RawCssNoticeBlock
                      switchOn
                      packName={pack.manifest.name}
                      bytes={activeNotice.bytes}
                      css={fetchedNotice?.css ?? null}
                      loadingCss={loading}
                      cssError={loadError}
                      consented={consented}
                      onConsentChange={(next): void => {
                        setConsentedFor(next ? activeNotice.notice_hash : null);
                      }}
                      armKey={armKey}
                      testId="raw-css-use-block"
                    />
                  ) : loading ? (
                    <p role="status" data-testid="raw-css-use-loading" className="text-xs text-muted-foreground">
                      {t('themes.install.reading')}
                    </p>
                  ) : null}
                </PackNotice>

                {loadError !== null && activeNotice === null ? (
                  <p
                    role="alert"
                    data-testid="raw-css-use-error"
                    {...part('alert', { tone: 'danger' })}
                    className="rounded-md border border-status-error/40 bg-status-error/10 px-3 py-2 text-xs text-status-error"
                  >
                    {loadError}
                  </p>
                ) : null}

                {submitError !== null ? (
                  <p
                    role="alert"
                    data-testid="raw-css-use-error"
                    {...part('alert', { tone: 'danger' })}
                    className="rounded-md border border-status-error/40 bg-status-error/10 px-3 py-2 text-xs text-status-error"
                  >
                    {submitError}
                  </p>
                ) : null}
              </div>
              <DialogFooter>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="raw-css-use-cancel"
                  autoFocus
                  disabled={submitting}
                  onClick={handleClose}
                >
                  {t('themes.notice.cancel')}
                </Button>
                <Button
                  type="button"
                  variant="danger"
                  size="sm"
                  testId="raw-css-use-confirm"
                  disabled={!consented || loading || fetchedNotice === null || submitting}
                  onClick={(event): void => {
                    guard((_e: typeof event): void => { void handleConfirm(); })(event);
                  }}
                >
                  {t('themes.rawCss.useConfirm')}
                </Button>
              </DialogFooter>
            </>
          ) : null}
        </DialogContent>
      </Protected>
    </Dialog>
  );
}
