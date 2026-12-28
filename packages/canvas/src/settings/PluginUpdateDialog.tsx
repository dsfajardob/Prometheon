import type { ReactElement } from 'react';
import type { PluginCopyFailure, PluginListEntry, PluginUpdatePreview } from '@prometheon/contracts';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, DialogDescription, DialogFooter, Protected, useArmedConfirm, useI18n } from '@prometheon/ui';
import { PluginTrustReview, incompatibleSentence } from './PluginTrustReview';

/** Whether the update preview brings nothing new: same version at the same pin. */
export function updateIsCurrent(p: PluginUpdatePreview): boolean {
  return p.from_version === p.to_version && JSON.stringify(p.from_pin) === JSON.stringify(p.to_pin);
}

export interface PluginUpdateBodyProps {
  readonly entry: PluginListEntry;
  readonly preview: PluginUpdatePreview;
  readonly client: PluginsApiClient;
  readonly busy: boolean;
  readonly act: (change: () => Promise<readonly PluginCopyFailure[]>) => Promise<boolean>;
  readonly onDone: () => void;
  /** Closes the dialog without updating: Cancel, where the focus starts. */
  readonly onCancel: () => void;
}

/**
 * The versions and only what widened; a widened review is approved with the update itself. A
 * locked notice (§4.3): the focus starts on Cancel, and the update button ignores a press for its
 * first moments on screen.
 */
export function PluginUpdateBody(props: PluginUpdateBodyProps): ReactElement {
  const { entry, preview, client, busy, act, onDone, onCancel } = props;
  const id = entry.manifest.plugin_id;
  const { locale, t } = useI18n();
  const { widens, added, removed } = preview.diff;
  const current = updateIsCurrent(preview);
  const refused = preview.compatibility.status === 'incompatible' ? incompatibleSentence(preview.compatibility.reason, locale) : null;
  // The update button is on screen only when there is a version to take; it waits for that one.
  const { guard } = useArmedConfirm(current || refused !== null ? null : JSON.stringify([preview.review_hash, preview.to_pin]));
  // A removed entry whose label is not added again lost its permission flag (that alone widens).
  const unprotected = (removed.permission_settings ?? []).filter((r) => !(added.permission_settings ?? []).some((a) => a.label === r.label)).map((r) => r.label);
  const versions = <p className="text-xs text-muted-foreground tabular-nums" data-testid="plugin-update-versions">{`${preview.from_version} → ${preview.to_version}`}</p>;
  const apply = async (): Promise<void> => {
    const req = { apply: true, approved_review_hash: preview.review_hash ?? null, expected_pin: preview.to_pin };
    if (await act(async () => (await client.applyUpdate(id, req)).copy_failures ?? [])) onDone();
  };
  // One element of its own (spaced as the dialog spaces its rows), so every answer is the notice.
  return (
    <Protected level="locked" as="div" className="flex flex-col">
      <div className="space-y-3 px-5 py-4">
        {versions}
        {current ? null : refused !== null ? (
          <p className="text-xs text-muted-foreground" data-testid="plugin-update-incompatible">{refused}</p>
        ) : (
          <>
            {widens
              ? <><DialogDescription>{t('pluginUpdate.widens')}</DialogDescription><PluginTrustReview review={added} added unprotected={unprotected} /></>
              : <DialogDescription>{t('pluginUpdate.nothingNew')}</DialogDescription>}
          </>
        )}
      </div>
      {current || refused !== null ? null : (
        <DialogFooter>
          <Button variant="ghost" size="sm" testId="plugin-update-cancel" autoFocus onClick={onCancel}>{t('ui.common.cancel')}</Button>
          <Button variant="primary" size="sm" testId="plugin-update-confirm" disabled={busy} onClick={guard((): void => { void apply(); })}>{widens ? t('pluginUpdate.approveAndUpdate') : t('agentCard.update')}</Button>
        </DialogFooter>
      )}
    </Protected>
  );
}
