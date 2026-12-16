import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, FlowGraph, RecentlyDeletedItem } from '@prometheon/contracts';
import { createVersionsApiClient, type VersionsApiClient } from '@prometheon/domain';
import { AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Badge, Button, DrawerShell, ErrorBanner } from '@prometheon/ui';
import { RotateCcw, Trash2 } from 'lucide-react';

export interface RecentlyDeletedDrawerProps {
  readonly apiBaseUrl: string;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly onClose: () => void;
  readonly onRestored?: ((item: RecentlyDeletedItem, restored: AgentProfile | FlowGraph) => void | Promise<void>) | undefined;
  readonly onPurged?: ((item: RecentlyDeletedItem) => void | Promise<void>) | undefined;
}
export function RecentlyDeletedDrawer({ apiBaseUrl, versionsClient, onClose, onRestored, onPurged }: RecentlyDeletedDrawerProps): ReactElement {
  const client = useMemo<VersionsApiClient>(() => versionsClient ?? createVersionsApiClient(apiBaseUrl), [apiBaseUrl, versionsClient]);
  const [items, setItems] = useState<readonly RecentlyDeletedItem[] | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [confirmPurgeItem, setConfirmPurgeItem] = useState<RecentlyDeletedItem | null>(null);

  useEffect(() => {
    let cancelled = false;
    void client.listDeletedItems().then((list) => {
      if (!cancelled) setItems([...list].sort((a, b) => b.deleted_at_utc_ms - a.deleted_at_utc_ms));
    }).catch((err: unknown) => {
      if (!cancelled) { setItems([]); setErrorMessage(err instanceof Error && err.message.trim() ? err.message : 'Failed to load recently deleted items.'); }
    });
    return (): void => { cancelled = true; };
  }, [client]);

  const runAction = async (item: RecentlyDeletedItem, action: 'restore' | 'purge'): Promise<void> => {
    setBusyKey(`${item.kind}:${item.id}`); setErrorMessage(null);
    try {
      if (action === 'restore') {
        const restored = await client.restoreDeletedItem(item.kind, item.id);
        setItems((prev) => (prev ?? []).filter((e) => !(e.kind === item.kind && e.id === item.id)));
        await onRestored?.(item, restored);
      } else {
        await client.purgeDeletedItem(item.kind, item.id);
        setItems((prev) => (prev ?? []).filter((e) => !(e.kind === item.kind && e.id === item.id)));
        setConfirmPurgeItem(null);
        await onPurged?.(item);
      }
    } catch (err: unknown) { setErrorMessage(err instanceof Error && err.message.trim() ? err.message : `Could not ${action} "${item.name}".`); }
    finally { setBusyKey(null); }
  };

  return (
    <>
      <DrawerShell title="Recently deleted" subtitle="Global agents & flows kept for recovery" onClose={onClose} testId="recently-deleted-drawer">
        <div className="space-y-3">
          {errorMessage !== null ? <ErrorBanner title="Recovery error" messages={[errorMessage]} onDismiss={(): void => { setErrorMessage(null); }} testId="recently-deleted-error" /> : null}
          {items === null ? <p className="text-xs text-muted-foreground">Loading recently deleted items…</p> : items.length === 0 ? (
            <div data-testid="recently-deleted-empty" className="rounded-lg border border-border bg-card px-4 py-6 text-center text-xs text-muted-foreground">Nothing in Recently deleted.</div>
          ) : (
            <ul data-testid="recently-deleted-list" className="space-y-2">
              {items.map((item) => {
                const key = `${item.kind}:${item.id}`, isBusy = busyKey === key;
                return (
                  <li key={key} data-testid={`deleted-item-${item.kind}-${item.id}`} className="flex flex-col gap-2 rounded-lg border border-border bg-card p-3 shadow-card">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 space-y-0.5">
                        <div className="flex items-center gap-1.5"><span className="truncate text-xs font-semibold text-card-foreground">{item.name}</span><Badge tone="neutral" variant="outline">{item.kind === 'agent' ? 'Agent' : 'Flow'}</Badge></div>
                        <p className="truncate font-mono text-[11px] text-muted-foreground">{item.id}</p>
                      </div>
                      <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">{new Date(item.deleted_at_utc_ms).toLocaleString()}</span>
                    </div>
                    <div className="flex items-center justify-end gap-1.5">
                      <Button variant="ghost" size="xs" disabled={isBusy} testId={`purge-deleted-${item.kind}-${item.id}`} onClick={(): void => { setConfirmPurgeItem(item); }}><Trash2 aria-hidden="true" /><span>Delete for good</span></Button>
                      <Button variant="secondary" size="xs" disabled={isBusy} testId={`restore-deleted-${item.kind}-${item.id}`} onClick={(): void => { void runAction(item, 'restore'); }}><RotateCcw aria-hidden="true" /><span>{isBusy ? 'Working…' : 'Restore'}</span></Button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </DrawerShell>
      <AlertDialog open={confirmPurgeItem !== null} onOpenChange={(open): void => { if (!open && busyKey === null) setConfirmPurgeItem(null); }}>
        <AlertDialogContent testId="purge-confirm-dialog">
          <AlertDialogHeader><AlertDialogTitle>Delete for good?</AlertDialogTitle><AlertDialogDescription>{confirmPurgeItem !== null ? `"${confirmPurgeItem.name}" and its saved history will be permanently removed and cannot be undone.` : ''}</AlertDialogDescription></AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" disabled={busyKey !== null} testId="purge-cancel-button" onClick={(): void => { setConfirmPurgeItem(null); }}>Cancel</Button>
            <Button variant="destructive" size="sm" disabled={busyKey !== null} testId="purge-confirm-button" onClick={(): void => { if (confirmPurgeItem !== null) void runAction(confirmPurgeItem, 'purge'); }}>{busyKey !== null ? 'Deleting…' : 'Delete for good'}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
