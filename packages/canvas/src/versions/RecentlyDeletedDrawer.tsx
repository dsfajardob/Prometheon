import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, FlowGraph, RecentlyDeletedItem } from '@prometheon/contracts';
import { createVersionsApiClient, useAppSettingsStore, type VersionsApiClient } from '@prometheon/domain';
import { AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Badge, Button, DrawerShell, ErrorBanner, Icon, formatDateTime, part, translate, useI18n } from '@prometheon/ui';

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
  const { locale, t } = useI18n();
  const prefs = useAppSettingsStore((s) => s.settings.locale);

  useEffect(() => {
    let cancelled = false;
    void client.listDeletedItems().then((list) => {
      if (!cancelled) setItems([...list].sort((a, b) => b.deleted_at_utc_ms - a.deleted_at_utc_ms));
    }).catch((err: unknown) => {
      if (!cancelled) { setItems([]); setErrorMessage(err instanceof Error && err.message.trim() ? err.message : translate(locale, 'flows.deleted.loadFailed')); }
    });
    return (): void => { cancelled = true; };
  }, [client, locale]);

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
    } catch (err: unknown) { setErrorMessage(err instanceof Error && err.message.trim() ? err.message : t(action === 'restore' ? 'flows.deleted.restoreFailed' : 'flows.deleted.purgeFailed', { name: item.name })); }
    finally { setBusyKey(null); }
  };

  return (
    <>
      <DrawerShell title={t('flows.recentlyDeleted')} subtitle={t('flows.deleted.subtitle')} onClose={onClose} testId="recently-deleted-drawer">
        <div className="space-y-3">
          {errorMessage !== null ? <ErrorBanner title={t('flows.deleted.errorTitle')} messages={[errorMessage]} onDismiss={(): void => { setErrorMessage(null); }} testId="recently-deleted-error" /> : null}
          {items === null ? <p className="text-xs text-muted-foreground">{t('flows.deleted.loading')}</p> : items.length === 0 ? (
            <div {...part('empty')} data-testid="recently-deleted-empty" className="rounded-lg border border-border bg-card px-4 py-6 text-center text-xs text-muted-foreground">{t('flows.deleted.empty')}</div>
          ) : (
            <ul data-testid="recently-deleted-list" className="space-y-2">
              {items.map((item) => {
                const key = `${item.kind}:${item.id}`, isBusy = busyKey === key;
                return (
                  <li {...part('card')} key={key} data-testid={`deleted-item-${item.kind}-${item.id}`} className="flex flex-col gap-2 rounded-lg border border-border bg-card p-3 shadow-card">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 space-y-0.5">
                        <div className="flex items-center gap-1.5"><span className="truncate text-xs font-semibold text-card-foreground">{item.name}</span><Badge tone="neutral" variant="outline">{t(item.kind === 'agent' ? 'flowGraph.toolbar.agent' : 'glossary.flow.label')}</Badge></div>
                        <p className="truncate font-mono text-2xs text-muted-foreground">{item.id}</p>
                      </div>
                      <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">{formatDateTime(item.deleted_at_utc_ms, locale, { hourCycle: prefs?.hour_cycle, dateStyle: prefs?.date_style })}</span>
                    </div>
                    <div className="flex items-center justify-end gap-1.5">
                      <Button variant="ghost" size="xs" disabled={isBusy} testId={`purge-deleted-${item.kind}-${item.id}`} onClick={(): void => { setConfirmPurgeItem(item); }}><Icon name="trash-2" aria-hidden="true" /><span>{t('flows.deleted.purge')}</span></Button>
                      <Button variant="secondary" size="xs" disabled={isBusy} testId={`restore-deleted-${item.kind}-${item.id}`} onClick={(): void => { void runAction(item, 'restore'); }}><Icon name="rotate-ccw" aria-hidden="true" /><span>{isBusy ? t('flows.deleted.working') : t('flows.deleted.restore')}</span></Button>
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
          <AlertDialogHeader><AlertDialogTitle>{t('flows.deleted.purgeTitle')}</AlertDialogTitle><AlertDialogDescription>{confirmPurgeItem !== null ? t('flows.deleted.purgeBody', { name: confirmPurgeItem.name }) : ''}</AlertDialogDescription></AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" disabled={busyKey !== null} testId="purge-cancel-button" onClick={(): void => { setConfirmPurgeItem(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="destructive" size="sm" disabled={busyKey !== null} testId="purge-confirm-button" onClick={(): void => { if (confirmPurgeItem !== null) void runAction(confirmPurgeItem, 'purge'); }}>{busyKey !== null ? t('flows.confirm.deleting') : t('flows.deleted.purge')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
