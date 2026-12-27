import type { ReactElement } from 'react';
import type { PluginCopyFailure, PluginListEntry, PluginUpdatePreview } from '@prometheon/contracts';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, DialogDescription, DialogFooter, useI18n } from '@prometheon/ui';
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
}

/** The versions and only what widened; a widened review is approved with the update itself. */
export function PluginUpdateBody(props: PluginUpdateBodyProps): ReactElement {
  const { entry, preview, client, busy, act, onDone } = props;
  const id = entry.manifest.plugin_id;
  const { locale, t } = useI18n();
  const { widens, added, removed } = preview.diff;
  // A removed entry whose label is not added again lost its permission flag (that alone widens).
  const unprotected = (removed.permission_settings ?? []).filter((r) => !(added.permission_settings ?? []).some((a) => a.label === r.label)).map((r) => r.label);
  const versions = <p className="text-xs text-muted-foreground tabular-nums" data-testid="plugin-update-versions">{`${preview.from_version} → ${preview.to_version}`}</p>;
  if (updateIsCurrent(preview)) return versions;
  const apply = async (): Promise<void> => {
    const req = { apply: true, approved_review_hash: preview.review_hash ?? null, expected_pin: preview.to_pin };
    if (await act(async () => (await client.applyUpdate(id, req)).copy_failures ?? [])) onDone();
  };
  if (preview.compatibility.status === 'incompatible') {
    return <>{versions}<p className="text-xs text-muted-foreground" data-testid="plugin-update-incompatible">{incompatibleSentence(preview.compatibility.reason, locale)}</p></>;
  }
  return (
    <>
      {versions}
      {widens
        ? <><DialogDescription>{t('pluginUpdate.widens')}</DialogDescription><PluginTrustReview review={added} added unprotected={unprotected} /></>
        : <DialogDescription>{t('pluginUpdate.nothingNew')}</DialogDescription>}
      <DialogFooter>
        <Button variant="primary" size="sm" testId="plugin-update-confirm" disabled={busy} onClick={(): void => { void apply(); }}>{widens ? t('pluginUpdate.approveAndUpdate') : t('agentCard.update')}</Button>
      </DialogFooter>
    </>
  );
}
