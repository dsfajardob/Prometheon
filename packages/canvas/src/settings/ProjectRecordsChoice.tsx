import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeletePreview, RecentlyDeletedEntry, RetentionApiClient } from '@prometheon/domain';
import { Protected, part, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { countLines } from './DeleteImpactDialog';

/** Where a deleted project keeps its records. */
export const recordsFolder = (item: RecentlyDeletedEntry, locale: Locale): string =>
  `${item.folder ?? translate(locale, 'projectRecords.itsFolder')}/.prometheon`;

export interface RecordsChoiceProps {
  readonly item: RecentlyDeletedEntry;
  readonly checked: boolean;
  readonly onChange: (checked: boolean) => void;
}

/** The unticked choice of a project's purge: its records go too only when ticked. */
export function RecordsChoice({ item, checked, onChange }: RecordsChoiceProps): ReactElement {
  const { locale, t } = useI18n();
  const folder = recordsFolder(item, locale);
  return (
    <Protected level="guarded">
    <label className="flex cursor-pointer items-start gap-2 text-xs text-foreground" title={folder}>
      <input
        {...part('checkbox', { state: { checked } })}
        type="checkbox"
        className="mt-0.5 size-4 shrink-0 accent-primary"
        data-testid="settings-recently-deleted-purge-records"
        checked={checked}
        onChange={(e): void => { onChange(e.currentTarget.checked); }}
      />
      <span className="min-w-0 break-all">{t('projectRecords.alsoDelete', { folder })}</span>
    </label>
    </Protected>
  );
}

export interface RecordsGoneListProps {
  readonly item: RecentlyDeletedEntry;
  readonly client: RetentionApiClient;
  /** Called once the counts of what goes are shown. */
  readonly onListed: () => void;
}

type Read = { readonly id: string; readonly preview: DeletePreview | null; readonly error: string | null };

/** What deleting a project's records takes away, from the delete preview's counts. */
export function RecordsGoneList({ item, client, onListed }: RecordsGoneListProps): ReactElement {
  const [read, setRead] = useState<Read | null>(null);
  const { locale, t } = useI18n();

  useEffect((): (() => void) => {
    let live = true;
    client.previewDelete('project', item.id).then(
      (preview): void => { if (live) setRead({ id: item.id, preview, error: null }); },
      (err: unknown): void => { if (live) setRead({ id: item.id, preview: null, error: err instanceof Error ? err.message : String(err) }); },
    );
    return (): void => { live = false; };
  }, [client, item.id]);

  const current = read?.id === item.id ? read : null;
  const lines = current?.preview ? countLines(current.preview.removed, locale) : [];
  const shown = current?.preview != null;
  // After the render that shows the counts.
  useEffect((): void => { if (shown) onListed(); }, [shown, onListed]);
  return (
    <Protected level="guarded">
    <section data-testid="settings-recently-deleted-records-gone" className="space-y-1 text-mid">
      <h3 className="text-xs font-medium text-muted-foreground">{t('projectRecords.deletedFrom', { folder: recordsFolder(item, locale) })}</h3>
      {current === null ? <p className="text-xs text-muted-foreground">{t('deleteImpact.checking')}</p> : null}
      {current?.error != null ? <p role="alert" className="text-xs text-status-error">{t('deleteImpact.readFailed', { error: current.error })}</p> : null}
      <ul className="space-y-0.5 tabular-nums text-foreground">
        {lines.map((line) => <li key={line}>{line}</li>)}
        <li className="text-status-warning">{t('projectRecords.runWorkLost')}</li>
      </ul>
      <p className="text-xs text-muted-foreground">{t('projectRecords.nothingElse')}</p>
    </section>
    </Protected>
  );
}
