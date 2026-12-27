import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { RetentionDeletedItem, RetentionItemKind } from '@prometheon/contracts';
import type { RetentionApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, FieldErrorText, SectionHeading,
} from '@prometheon/ui';

const DAY_MS = 86_400_000;

const KIND_LABEL: Readonly<Record<RetentionItemKind, string>> = {
  project: 'Project', session: 'Session', flow: 'Flow', agent: 'Agent',
};

/** "in 3 days", "within a day", or "today" once its time is up. */
export function goesForGoodIn(restorableUntil: number, now: number): string {
  const days = Math.ceil((restorableUntil - now) / DAY_MS);
  return days > 1 ? `in ${String(days)} days` : days === 1 ? 'within a day' : 'today';
}

export interface RecentlyDeletedPanelProps {
  readonly client: RetentionApiClient | null;
  /** Called after a thing is restored, so the lists that show it can read it again. */
  readonly onRestored?: ((item: RetentionDeletedItem) => void) | undefined;
}

const key = (i: RetentionDeletedItem): string => `${i.kind}:${i.id}`;

/** What waits in the bin for 7 days, each with Restore and a confirmed Delete now. */
export function RecentlyDeletedPanel(props: RecentlyDeletedPanelProps): ReactElement {
  const { client, onRestored } = props;
  const [items, setItems] = useState<readonly RetentionDeletedItem[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** When the list was read: the days left count from then. */
  const [readAt, setReadAt] = useState<number>(0);
  const [purging, setPurging] = useState<RetentionDeletedItem | null>(null);

  useEffect((): (() => void) => {
    let live = true;
    void client?.listRecentlyDeleted()
      .then((list): void => { if (live) { setReadAt(Date.now()); setItems(list); } })
      .catch((): void => { if (live) { setItems([]); setError('Recently deleted could not be read.'); } });
    return (): void => { live = false; };
  }, [client]);

  const act = async (item: RetentionDeletedItem, purge: boolean): Promise<void> => {
    if (client === null) return;
    setBusy(key(item));
    setError(null);
    try {
      await (purge ? client.purge(item.kind, item.id) : client.restore(item.kind, item.id));
      setItems((list) => (list ?? []).filter((i) => key(i) !== key(item)));
      if (!purge) onRestored?.(item);
    } catch (err: unknown) {
      const verb = purge ? 'deleted' : 'restored';
      setError(err instanceof Error && err.message.trim() ? err.message : `${item.name} could not be ${verb}.`);
    } finally {
      setBusy(null);
      setPurging(null);
    }
  };

  return (
    <div className="flex flex-col gap-2" data-testid="settings-recently-deleted">
      <SectionHeading title="Recently deleted" count={items?.length} testId="settings-recently-deleted-heading" />
      <p className="text-xs text-muted-foreground">
        Deleted projects, sessions, flows and agents wait here for 7 days, then go for good. Project agents are deleted for good at once and never appear here.
      </p>
      {items === null ? null : items.length === 0 ? (
        <p className="py-2 text-sm text-muted-foreground" data-testid="settings-recently-deleted-empty">Nothing deleted in the last 7 days.</p>
      ) : (
        <ul className="flex flex-col" data-testid="settings-recently-deleted-list">
          {items.map((item) => (
            <li key={key(item)} className="flex items-center gap-3 py-2 text-sm" data-testid={`settings-recently-deleted-${item.kind}-${item.id}`}>
              <span className="w-16 text-xs text-muted-foreground">{KIND_LABEL[item.kind]}</span>
              <span className="min-w-0 flex-1 truncate text-foreground" title={item.name}>{item.name}</span>
              <span className="text-xs text-muted-foreground tabular-nums">Goes for good {goesForGoodIn(item.restorable_until_utc_ms, readAt)}</span>
              <Button variant="secondary" size="xs" disabled={busy !== null} testId={`settings-recently-deleted-restore-${item.id}`} onClick={(): void => { void act(item, false); }}>Restore</Button>
              <Button variant="ghost" size="xs" disabled={busy !== null} testId={`settings-recently-deleted-purge-${item.id}`} onClick={(): void => { setPurging(item); }}>Delete now</Button>
            </li>
          ))}
        </ul>
      )}
      <FieldErrorText message={error} testId="settings-recently-deleted-error" />

      <AlertDialog open={purging !== null} onOpenChange={(open): void => { if (!open && busy === null) setPurging(null); }}>
        <AlertDialogContent testId="settings-recently-deleted-purge-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete {purging?.name ?? ''} for good?</AlertDialogTitle>
            <AlertDialogDescription>It cannot be restored afterwards. Your own folders and files are not touched.</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus disabled={busy !== null} testId="settings-recently-deleted-purge-cancel" onClick={(): void => { setPurging(null); }}>Cancel</Button>
            <Button variant="danger" size="sm" disabled={busy !== null} testId="settings-recently-deleted-purge-confirm" onClick={(): void => { if (purging !== null) void act(purging, true); }}>Delete for good</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
