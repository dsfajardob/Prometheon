import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ConcurrencyConflictPayload } from '@prometheon/contracts';
import { Badge, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, ErrorBanner, Icon, part, useI18n } from '@prometheon/ui';

export interface ConcurrencyConflictDialogProps {
  readonly open: boolean;
  readonly entityKindLabel: 'agent' | 'flow';
  readonly entityName: string;
  readonly conflict: ConcurrencyConflictPayload | null;
  readonly pendingAction?: 'keep_mine' | 'take_theirs' | null | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly onKeepMine: () => void | Promise<void>;
  readonly onTakeTheirs: () => void | Promise<void>;
  readonly onCancel: () => void;
}

export function ConcurrencyConflictDialog(p: ConcurrencyConflictDialogProps): ReactElement | null {
  const [detailsOpen, setDetailsOpen] = useState<boolean>(true);
  const { t } = useI18n();
  if (!p.open || p.conflict === null) return null;
  const busy = p.pendingAction !== null && p.pendingAction !== undefined;
  return (
    <Dialog open={p.open} onOpenChange={(next): void => { if (!next && !busy) p.onCancel(); }}>
      <DialogContent testId="concurrency-conflict-dialog" showCloseButton={!busy} className="max-w-xl">
        <DialogHeader>
          <div className="flex items-center gap-2">
            <Icon name="alert-triangle" className="size-4 shrink-0 text-status-warning" aria-hidden="true" />
            <DialogTitle>{t(`conflictDialog.title.${p.entityKindLabel}`)}</DialogTitle>
            <Badge tone="warning" variant="outline" className="ml-auto tabular-nums">{`v${String(p.conflict.current_revision)}`}</Badge>
          </div>
          <DialogDescription>{t('conflictDialog.lead', { name: p.entityName })}</DialogDescription>
        </DialogHeader>
        <div className="space-y-3 px-5 py-4 text-xs">
          {p.errorMessage !== null && p.errorMessage !== undefined && p.errorMessage.trim().length > 0 ? <ErrorBanner title={t('conflictDialog.failed')} messages={[p.errorMessage]} testId="concurrency-conflict-error" /> : null}
          <div {...part('well')} data-testid="concurrency-conflict-summary" className="rounded-md border border-border bg-card px-3 py-2 text-card-foreground">{p.conflict.summary}</div>
          {p.conflict.changes.length > 0 ? (
            <div className="space-y-1.5">
              <button {...part('button', { variant: 'ghost', size: 'xs' })} type="button" data-testid="concurrency-conflict-toggle-changes" onClick={(): void => { setDetailsOpen((d) => !d); }} className="inline-flex cursor-pointer items-center gap-1 text-2xs font-medium text-muted-foreground hover:text-foreground">
                {detailsOpen ? <Icon name="chevron-down" className="size-3.5" aria-hidden="true" /> : <Icon name="chevron-right" className="size-3.5" aria-hidden="true" />}
                <span className="tabular-nums">{t(p.conflict.changes.length === 1 ? 'conflictDialog.fields.one' : 'conflictDialog.fields.other', { n: p.conflict.changes.length })}</span>
              </button>
              {detailsOpen ? (
                <div {...part('well')} data-testid="concurrency-conflict-changes" className="max-h-48 space-y-2 overflow-y-auto rounded-md border border-border bg-muted/40 p-2.5">
                  {p.conflict.changes.map((e) => (
                    <div key={e.field} data-testid={`conflict-change-${e.field}`} className="space-y-1 border-b border-border/60 pb-2 last:border-b-0 last:pb-0">
                      <p className="font-mono text-2xs font-medium text-foreground">{e.field}</p>
                      <div className="grid grid-cols-2 gap-2 font-mono text-2xs"><span {...part('code')} className="truncate rounded-sm bg-card px-1.5 py-0.5 text-muted-foreground">{e.before ?? '—'}</span><span {...part('code')} className="truncate rounded-sm bg-card px-1.5 py-0.5 text-foreground">{e.after ?? '—'}</span></div>
                    </div>
                  ))}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={busy} testId="conflict-cancel-button" onClick={p.onCancel}>{t('ui.common.cancel')}</Button>
          <Button variant="secondary" size="sm" disabled={busy} testId="conflict-take-theirs-button" onClick={(): void => { void p.onTakeTheirs(); }}>{p.pendingAction === 'take_theirs' ? t('conflictDialog.reloading') : t('conflictDialog.takeTheirs')}</Button>
          <Button variant="primary" size="sm" disabled={busy} testId="conflict-keep-mine-button" onClick={(): void => { void p.onKeepMine(); }}>{p.pendingAction === 'keep_mine' ? t('conflictDialog.saving') : t('conflictDialog.keepMine')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
