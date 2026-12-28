import type { ReactElement } from 'react';
import type { PluginCopyFailure, PluginHostGrant, PluginListEntry, PluginUpdatePreview, UpdatePluginRequest } from '@prometheon/contracts';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, DialogDescription, DialogFooter, useI18n } from '@prometheon/ui';
import { PluginNoticeSummary } from './PackNotice';
import type { PreviousPluginNoticeFacts } from './PackNotice';
import { PluginTrustReview, incompatibleSentence } from './PluginTrustReview';

const HOST_GRANTS: readonly PluginHostGrant[] = ['runs.start', 'records.read', 'definitions.propose'];

/** Whether the update preview stays on the exact same version and pin. */
export function updateIsSameVersionAndPin(p: PluginUpdatePreview): boolean {
  return p.from_version === p.to_version && JSON.stringify(p.from_pin) === JSON.stringify(p.to_pin);
}

/** Whether the update preview brings nothing new: same version and pin, confirmed notice and no widened review. */
export function updateIsCurrent(p: PluginUpdatePreview): boolean {
  return updateIsSameVersionAndPin(p) && p.notice == null && !p.diff.widens;
}

function previousNoticeFacts(entry: PluginListEntry): PreviousPluginNoticeFacts | null {
  const rec = entry.record;
  if (rec == null || rec.confirmed_notice_hash == null) return null;
  const rawAuthor = rec.manifest?.author ?? null;
  const author = rawAuthor !== null && rawAuthor.trim().length > 0 ? rawAuthor : null;
  const runsPrograms = rec.approval.status === 'approved' ? rec.approval.review.runs : [];
  const rawGrants = rec.approval.status === 'approved' ? rec.approval.review.uses_grants : [];
  const requestedGrants = HOST_GRANTS.filter((g) => rawGrants.includes(g));
  return { author, runsPrograms, requestedGrants };
}

export interface PluginUpdateBodyProps {
  readonly entry: PluginListEntry;
  readonly preview: PluginUpdatePreview;
  readonly client: PluginsApiClient;
  readonly busy: boolean;
  readonly act: (change: () => Promise<readonly PluginCopyFailure[]>) => Promise<boolean>;
  readonly onDone: () => void;
}

/**
 * The versions, any third-party notice that needs confirmation (shown before the trust review),
 * and only what widened; confirming and approving happen together with the update itself.
 */
export function PluginUpdateBody(props: PluginUpdateBodyProps): ReactElement {
  const { entry, preview, client, busy, act, onDone } = props;
  const id = entry.manifest.plugin_id;
  const { locale, t } = useI18n();
  const { widens, added, removed } = preview.diff;
  const notice = preview.notice ?? null;
  const samePin = updateIsSameVersionAndPin(preview);
  // A removed entry whose label is not added again lost its permission flag (that alone widens).
  const unprotected = (removed.permission_settings ?? []).filter((r) => !(added.permission_settings ?? []).some((a) => a.label === r.label)).map((r) => r.label);
  const versions = (
    <p className="text-xs text-muted-foreground tabular-nums" data-testid="plugin-update-versions">
      {samePin ? preview.to_version : `${preview.from_version} → ${preview.to_version}`}
    </p>
  );
  if (updateIsCurrent(preview)) return versions;
  const apply = async (): Promise<void> => {
    const req: UpdatePluginRequest = {
      apply: true,
      approved_review_hash: preview.review_hash ?? null,
      expected_pin: preview.to_pin,
      ...(notice !== null ? { confirmed_notice_hash: notice.notice_hash } : {}),
    };
    if (await act(async () => (await client.applyUpdate(id, req)).copy_failures ?? [])) onDone();
  };
  if (preview.compatibility.status === 'incompatible') {
    return <>{versions}<p className="text-xs text-muted-foreground" data-testid="plugin-update-incompatible">{incompatibleSentence(preview.compatibility.reason, locale)}</p></>;
  }
  const confirmLabel = widens
    ? t('pluginUpdate.approveAndUpdate')
    : samePin && notice !== null
      ? t('pluginUpdate.confirmNotice')
      : notice !== null
        ? t('pluginUpdate.confirmAndUpdate')
        : t('agentCard.update');
  return (
    <>
      {versions}
      {notice !== null ? (
        <PluginNoticeSummary notice={notice} previous={previousNoticeFacts(entry)} isUpdate={!samePin} testId="plugin-update-notice" />
      ) : null}
      {widens
        ? <><DialogDescription>{t('pluginUpdate.widens')}</DialogDescription><PluginTrustReview review={added} added unprotected={unprotected} /></>
        : samePin && notice !== null
          ? <DialogDescription>{t('pluginUpdate.confirmNoticeBody')}</DialogDescription>
          : <DialogDescription>{t('pluginUpdate.nothingNew')}</DialogDescription>}
      <DialogFooter>
        <Button variant="primary" size="sm" testId="plugin-update-confirm" disabled={busy} onClick={(): void => { void apply(); }}>{confirmLabel}</Button>
      </DialogFooter>
    </>
  );
}
