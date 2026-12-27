import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeletePreview, RecentlyDeletedEntry, RetentionApiClient } from '@prometheon/domain';
import { getLocale } from '@prometheon/ui';
import { countLines } from './DeleteImpactDialog';

/** Where a deleted project keeps its records. */
export const recordsFolder = (item: RecentlyDeletedEntry): string => `${item.folder ?? 'its folder'}/.prometheon`;

export interface RecordsChoiceProps {
  readonly item: RecentlyDeletedEntry;
  readonly checked: boolean;
  readonly onChange: (checked: boolean) => void;
}

/** The unticked choice of a project's purge: its records go too only when ticked. */
export function RecordsChoice({ item, checked, onChange }: RecordsChoiceProps): ReactElement {
  return (
    <label className="flex cursor-pointer items-start gap-2 text-xs text-foreground" title={recordsFolder(item)}>
      <input
        type="checkbox"
        className="mt-0.5 size-4 shrink-0 accent-primary"
        data-testid="settings-recently-deleted-purge-records"
        checked={checked}
        onChange={(e): void => { onChange(e.currentTarget.checked); }}
      />
      <span className="min-w-0 break-all">{`Also delete its records in ${recordsFolder(item)}`}</span>
    </label>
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

  useEffect((): (() => void) => {
    let live = true;
    client.previewDelete('project', item.id).then(
      (preview): void => { if (live) setRead({ id: item.id, preview, error: null }); },
      (err: unknown): void => { if (live) setRead({ id: item.id, preview: null, error: err instanceof Error ? err.message : String(err) }); },
    );
    return (): void => { live = false; };
  }, [client, item.id]);

  const current = read?.id === item.id ? read : null;
  const lines = current?.preview ? countLines(current.preview.removed, getLocale()) : [];
  const shown = current?.preview != null;
  // After the render that shows the counts.
  useEffect((): void => { if (shown) onListed(); }, [shown, onListed]);
  return (
    <section data-testid="settings-recently-deleted-records-gone" className="space-y-1 text-[13px]">
      <h3 className="text-xs font-medium text-muted-foreground">{`Deleted from ${recordsFolder(item)}`}</h3>
      {current === null ? <p className="text-xs text-muted-foreground">Checking what this removes…</p> : null}
      {current?.error != null ? <p role="alert" className="text-xs text-status-error">{`What this removes could not be read: ${current.error}`}</p> : null}
      <ul className="space-y-0.5 tabular-nums text-foreground">
        {lines.map((line) => <li key={line}>{line}</li>)}
        <li className="text-status-warning">Work left in run folders inside .prometheon is lost.</li>
      </ul>
      <p className="text-xs text-muted-foreground">Nothing else in the folder is touched.</p>
    </section>
  );
}
