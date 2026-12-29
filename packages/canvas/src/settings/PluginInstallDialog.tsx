import { useLayoutEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { BrowseDirectoryResponse, PluginCopyFailure, PluginPreview, PluginSourceRequest } from '@prometheon/contracts';
import { pluginErrorSentence } from './pluginErrorWords';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, DialogFooter, FolderPickerModal, Input, Protected, useArmedConfirm, useI18n } from '@prometheon/ui';
import { PluginNoticeSummary } from './PackNotice';
import { PluginTrustReview, incompatibleSentence } from './PluginTrustReview';

export interface PluginInstallBodyProps {
  readonly client: PluginsApiClient;
  readonly busy: boolean;
  readonly act: (name: string, change: () => Promise<readonly PluginCopyFailure[]>) => Promise<boolean>;
  readonly onDone: () => void;
  /** Closes the dialog without installing: Cancel, where the focus starts. */
  readonly onCancel: () => void;
  readonly onError: (message: string | null) => void;
  /** The host folder browser; without one only a typed location is offered. */
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
}

/**
 * Install: a folder from the host picker or a Git URL, then the preview with its trust review, then
 * one Install. A locked notice (§4.3): the focus starts on Cancel, and Install, which shows in
 * the place of "Look at it", ignores a press for its first moments on screen.
 */
export function PluginInstallBody(props: PluginInstallBodyProps): ReactElement {
  const { client, busy, act, onDone, onCancel, onError, onBrowseDirectory } = props;
  const [looking, setLooking] = useState<boolean>(false);
  const { locale, t } = useI18n();
  const [picking, setPicking] = useState<boolean>(false);
  const [location, setLocation] = useState<string>('');
  const [preview, setPreview] = useState<{ readonly source: PluginSourceRequest; readonly result: PluginPreview } | null>(null);
  // Only the latest request's answer is shown: a new location makes earlier answers stale.
  const latest = useRef<number>(0);
  const asked = useRef<string | null>(null);
  const forget = (): void => { latest.current += 1; asked.current = null; setPreview(null); setLooking(false); };
  const look = async (source: PluginSourceRequest): Promise<void> => {
    const key = JSON.stringify(source);
    if (asked.current === key) return; // the same request is already on its way
    forget();
    asked.current = key;
    const request = latest.current;
    onError(null); setLooking(true);
    try {
      const result = await client.preview(source);
      if (request === latest.current) setPreview({ source, result });
    } catch (err: unknown) {
      if (request === latest.current) onError(pluginErrorSentence(err));
    } finally {
      if (request === latest.current) { asked.current = null; setLooking(false); }
    }
  };
  const typed = (): PluginSourceRequest => {
    const loc = location.trim();
    return /^(https?:|ssh:|git@|file:)/.test(loc) ? { kind: 'git', url: loc } : { kind: 'local_folder', path: loc };
  };
  const rootRef = useRef<HTMLDivElement>(null);
  // "Look at it" is disabled while the review loads, which drops its focus, and Install takes its place
  // under any focus left on it: when a look ends, a focus lost that way goes to Cancel, where it started.
  useLayoutEffect(() => {
    if (looking) return;
    const root = rootRef.current;
    const active = document.activeElement;
    if (active === null || active === document.body || active === root?.querySelector('[data-testid="plugin-install-confirm"]')) {
      root?.querySelector<HTMLElement>('[data-testid="plugin-install-cancel"]')?.focus();
    }
  }, [looking]);
  const compat = preview?.result.compatibility;
  const notice = preview?.result.notice ?? null;
  // Install only what the shown notice and review are for: its source is the location in the field.
  const current = preview !== null && JSON.stringify(preview.source) === JSON.stringify(typed());
  const ok = current && compat?.status === 'compatible' && preview.result.pin != null && notice !== null;
  // Install counts its wait from when it shows, for the review it confirms. The guard is applied in
  // the handler, not during render, because `install` touches refs.
  const { guard } = useArmedConfirm(ok && preview !== null ? preview.result.review_hash : null);
  const install = async (): Promise<void> => {
    if (preview === null || !ok || notice === null) return;
    const { source, result } = preview;
    const sent = async (): Promise<readonly PluginCopyFailure[]> => {
      // A refused install (the plugin changed, a duplicate, notice not confirmed) goes back to "Look at it".
      try {
        await client.install({
          source,
          approved_review_hash: result.review_hash,
          expected_pin: result.pin ?? null,
          confirmed_notice_hash: notice.notice_hash,
        });
      } catch (err: unknown) { forget(); throw err; }
      return [];
    };
    if (await act(result.manifest.name, sent)) onDone();
  };
  return (
    <Protected level="locked">
    <div ref={rootRef} className="flex flex-col">
      <div className="space-y-3 px-5 py-4">
        <div className="flex items-center gap-2">
          <Input value={location} placeholder={t('pluginInstall.location')} ariaLabel={t('pluginInstall.location')} testId="plugin-install-location" onChange={(e): void => { setLocation(e.currentTarget.value); forget(); }} />
          {onBrowseDirectory !== undefined
            ? <Button variant="secondary" size="sm" testId="plugin-install-choose-folder" disabled={looking} onClick={(): void => { setPicking(true); }}>{t('pluginInstall.chooseFolder')}</Button> : null}
        </div>
        {preview !== null ? (
          <div className="space-y-3" data-testid="plugin-install-preview">
            <p className="text-sm text-foreground">{preview.result.manifest.name} <span className="text-xs text-muted-foreground tabular-nums">{preview.result.manifest.version}</span></p>
            {compat?.status === 'incompatible'
              ? <p className="text-xs text-muted-foreground" data-testid="plugin-install-incompatible">{incompatibleSentence(compat.reason, locale)}</p>
              : (
                <>
                  {notice !== null ? <PluginNoticeSummary notice={notice} testId="plugin-install-notice" /> : null}
                  <PluginTrustReview review={preview.result.trust_review} />
                </>
              )}
          </div>
        ) : null}
      </div>
      <DialogFooter>
        <Button variant="ghost" size="sm" testId="plugin-install-cancel" autoFocus onClick={onCancel}>{t('ui.common.cancel')}</Button>
        {preview === null
          ? <Button variant="primary" size="sm" testId="plugin-install-preview-button" disabled={looking || location.trim().length === 0} onClick={(): void => { void look(typed()); }}>{t('pluginInstall.look')}</Button>
          : ok ? <Button variant="primary" size="sm" testId="plugin-install-confirm" disabled={busy} onClick={(event): void => { guard((_press: typeof event): void => { void install(); })(event); }}>{t('pluginInstall.install')}</Button> : null}
      </DialogFooter>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={picking} title={t('pluginInstall.pickTitle')} onBrowse={onBrowseDirectory} onClose={(): void => { setPicking(false); }}
          onSelect={(path): void => { setPicking(false); setLocation(path); void look({ kind: 'local_folder', path }); }}
        />
      ) : null}
    </div>
    </Protected>
  );
}
