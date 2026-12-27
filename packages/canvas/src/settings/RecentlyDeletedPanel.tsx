import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { RetentionDeletedItem, RetentionItemKind } from '@prometheon/contracts';
import type { RecentlyDeletedEntry, RetentionApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, FieldErrorText, SectionHeading, getLocale, translate, useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { branchInFolder } from './DeleteImpactDialog';
import { RecordsChoice, RecordsGoneList } from './ProjectRecordsChoice';

const DAY_MS = 86_400_000;

const KIND_LABEL: Readonly<Record<RetentionItemKind, MessageKey>> = {
  project: 'recentlyDeleted.kind.project', session: 'recentlyDeleted.kind.session', flow: 'recentlyDeleted.kind.flow', agent: 'recentlyDeleted.kind.agent',
};

/** "in 3 days", "within a day", or "today" once its time is up. */
export function goesForGoodIn(restorableUntil: number, now: number, locale: Locale): string {
  const days = Math.ceil((restorableUntil - now) / DAY_MS);
  return days > 1
    ? translate(locale, 'recentlyDeleted.inDays', { n: days })
    : translate(locale, days === 1 ? 'recentlyDeleted.withinADay' : 'recentlyDeleted.today');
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
  const [items, setItems] = useState<readonly RecentlyDeletedEntry[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** When the list was read: the days left count from then. */
  const [readAt, setReadAt] = useState<number>(0);
  const [purging, setPurging] = useState<RecentlyDeletedEntry | null>(null);
  const { locale, t } = useI18n();
  /** A project's purge deletes its records too only when ticked, then confirmed once more. */
  const [records, setRecords] = useState<boolean>(false);
  const [recordsStep, setRecordsStep] = useState<boolean>(false);
  /** The list of what goes has rendered: only then can the records step be confirmed. */
  const [listed, setListed] = useState<boolean>(false);
  /** The purge is sent at most once per open dialog. */
  const sent = useRef<boolean>(false);
  const openPurge = (item: RecentlyDeletedEntry): void => { sent.current = false; setPurging(item); };
  const closePurge = (): void => { setPurging(null); setRecords(false); setRecordsStep(false); setListed(false); };

  useEffect((): (() => void) => {
    let live = true;
    void client?.listRecentlyDeleted()
      .then((list): void => { if (live) { setReadAt(Date.now()); setItems(list); } })
      .catch((): void => { if (live) { setItems([]); setError(translate(getLocale(), 'recentlyDeleted.readFailed')); } });
    return (): void => { live = false; };
  }, [client]);

  const act = async (item: RecentlyDeletedEntry, purge: boolean, deleteRecords = false): Promise<void> => {
    if (client === null) return;
    if (purge) {
      if (sent.current) return;
      sent.current = true;
    }
    setBusy(key(item));
    setError(null);
    try {
      // The daemon kept the branches ticked at the delete; the purge takes those, and only those.
      await (purge ? client.purge(item.kind, item.id, deleteRecords) : client.restore(item.kind, item.id));
      setItems((list) => (list ?? []).filter((i) => key(i) !== key(item)));
      if (!purge) onRestored?.(item);
    } catch (err: unknown) {
      setError(err instanceof Error && err.message.trim() ? err.message : t(purge ? 'recentlyDeleted.purgeFailed' : 'recentlyDeleted.restoreFailed', { name: item.name }));
    } finally {
      setBusy(null);
      closePurge();
    }
  };

  return (
    <div className="flex flex-col gap-2" data-testid="settings-recently-deleted">
      <SectionHeading title={t('flows.recentlyDeleted')} count={items?.length} testId="settings-recently-deleted-heading" />
      <p className="text-xs text-muted-foreground">
        {t('recentlyDeleted.hint')}
      </p>
      {items === null ? null : items.length === 0 ? (
        <p className="py-2 text-sm text-muted-foreground" data-testid="settings-recently-deleted-empty">{t('recentlyDeleted.empty')}</p>
      ) : (
        <ul className="flex flex-col" data-testid="settings-recently-deleted-list">
          {items.map((item) => (
            <li key={key(item)} className="flex items-center gap-3 py-2 text-sm" data-testid={`settings-recently-deleted-${item.kind}-${item.id}`}>
              <span className="w-16 text-xs text-muted-foreground">{t(KIND_LABEL[item.kind])}</span>
              <span className="min-w-0 flex-1 truncate text-foreground" title={item.name}>{item.name}</span>
              <span className="text-xs text-muted-foreground tabular-nums">{t(item.kind === 'project' ? 'recentlyDeleted.forgotten' : 'recentlyDeleted.goesForGood', { when: goesForGoodIn(item.restorable_until_utc_ms, readAt, locale) })}</span>
              <Button variant="secondary" size="xs" disabled={busy !== null} testId={`settings-recently-deleted-restore-${item.id}`} onClick={(): void => { void act(item, false); }}>{t('flows.deleted.restore')}</Button>
              <Button variant="ghost" size="xs" disabled={busy !== null} testId={`settings-recently-deleted-purge-${item.id}`} onClick={(): void => { openPurge(item); }}>{t('recentlyDeleted.deleteNow')}</Button>
            </li>
          ))}
        </ul>
      )}
      <FieldErrorText message={error} testId="settings-recently-deleted-error" />

      <AlertDialog open={purging !== null} onOpenChange={(open): void => { if (!open && busy === null) closePurge(); }}>
        <AlertDialogContent testId="settings-recently-deleted-purge-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{recordsStep ? `Delete the records of ${purging?.name ?? ''} for good?` : purging?.kind === 'project' ? t('recentlyDeleted.forgetTitle', { name: purging.name }) : t('recentlyDeleted.purgeTitle', { name: purging?.name ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>
              {recordsStep
                ? 'Prometheon forgets this project and deletes its records. This cannot be undone.'
                : purging?.kind === 'project' && records
                  ? 'Prometheon forgets this project. Next you see what deleting its records removes, and confirm again.'
                  : purging?.kind === 'project'
                  ? t('recentlyDeleted.forgetHint')
                  : t('recentlyDeleted.purgeHint')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {purging?.kind === 'project' && !recordsStep ? <RecordsChoice item={purging} checked={records} onChange={setRecords} /> : null}
          {recordsStep && purging !== null && client !== null ? <RecordsGoneList item={purging} client={client} onListed={(): void => { setListed(true); }} /> : null}
          {(purging?.delete_branches?.length ?? 0) > 0 ? (
            <p data-testid="settings-recently-deleted-purge-branches" className="text-xs text-muted-foreground">
              {t('recentlyDeleted.alsoBranches', { branches: (purging?.delete_branches ?? []).map((b) => branchInFolder(b, locale)).join(', ') })}
            </p>
          ) : null}
          {recordsStep ? (
            // Its own controls, not step one's: a second click or Enter on "Continue" lands on Cancel.
            <AlertDialogFooter key="records">
              <Button key="records-cancel" variant="secondary" size="sm" autoFocus disabled={busy !== null} testId="settings-recently-deleted-records-cancel" onClick={closePurge}>{t('ui.common.cancel')}</Button>
              <Button
                key="records-confirm" variant="danger" size="sm" disabled={busy !== null || !listed} testId="settings-recently-deleted-records-confirm"
                onKeyDown={(e): void => { if (e.key === 'Enter') e.preventDefault(); }}
                onClick={(e): void => { if (e.detail <= 1 && purging !== null) void act(purging, true, true); }}
              >
                Delete records
              </Button>
            </AlertDialogFooter>
          ) : (
            <AlertDialogFooter key="purge">
              <Button variant="secondary" size="sm" autoFocus disabled={busy !== null} testId="settings-recently-deleted-purge-cancel" onClick={closePurge}>{t('ui.common.cancel')}</Button>
              <Button
                variant="danger" size="sm" disabled={busy !== null} testId="settings-recently-deleted-purge-confirm"
                onClick={(): void => {
                  if (purging === null) return;
                  if (records) setRecordsStep(true);
                  else void act(purging, true);
                }}
              >
                {purging?.kind === 'project' ? (records ? 'Continue' : t('recentlyDeleted.forget')) : t('recentlyDeleted.deleteForGood')}
              </Button>
            </AlertDialogFooter>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
