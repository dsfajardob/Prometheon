import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ConcurrencyConflictPayload } from '@prometheon/contracts';
import { Badge, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, ErrorBanner } from '@prometheon/ui';
import { AlertTriangle, ChevronDown, ChevronRight } from 'lucide-react';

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
  if (!p.open || p.conflict === null) return null;
  const busy = p.pendingAction !== null && p.pendingAction !== undefined;
  return (
    <Dialog open={p.open} onOpenChange={(next): void => { if (!next && !busy) p.onCancel(); }}>
      <DialogContent testId="concurrency-conflict-dialog" showCloseButton={!busy} className="max-w-xl">
        <DialogHeader>
          <div className="flex items-center gap-2">
            <AlertTriangle className="size-4 shrink-0 text-status-warning" aria-hidden="true" />
            <DialogTitle>{`This ${p.entityKindLabel} changed before your save`}</DialogTitle>
            <Badge tone="warning" variant="outline" className="ml-auto tabular-nums">{`v${String(p.conflict.current_revision)}`}</Badge>
          </div>
          <DialogDescription>{`${p.entityName} was updated elsewhere. Review what changed, then choose how to resolve it.`}</DialogDescription>
        </DialogHeader>
        <div className="space-y-3 px-5 py-4 text-xs">
          {p.errorMessage !== null && p.errorMessage !== undefined && p.errorMessage.trim().length > 0 ? <ErrorBanner title="Resolve failed" messages={[p.errorMessage]} testId="concurrency-conflict-error" /> : null}
          <div data-testid="concurrency-conflict-summary" className="rounded-md border border-border bg-card px-3 py-2 text-card-foreground">{p.conflict.summary}</div>
          {p.conflict.changes.length > 0 ? (
            <div className="space-y-1.5">
              <button type="button" data-testid="concurrency-conflict-toggle-changes" onClick={(): void => { setDetailsOpen((d) => !d); }} className="inline-flex cursor-pointer items-center gap-1 text-[11px] font-medium text-muted-foreground hover:text-foreground">
                {detailsOpen ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
                <span className="tabular-nums">{`${String(p.conflict.changes.length)} changed field${p.conflict.changes.length === 1 ? '' : 's'}`}</span>
              </button>
              {detailsOpen ? (
                <div data-testid="concurrency-conflict-changes" className="max-h-48 space-y-2 overflow-y-auto rounded-md border border-border bg-muted/40 p-2.5">
                  {p.conflict.changes.map((e) => (
                    <div key={e.field} data-testid={`conflict-change-${e.field}`} className="space-y-1 border-b border-border/60 pb-2 last:border-b-0 last:pb-0">
                      <p className="font-mono text-[11px] font-medium text-foreground">{e.field}</p>
                      <div className="grid grid-cols-2 gap-2 font-mono text-[11px]"><span className="truncate rounded-sm bg-card px-1.5 py-0.5 text-muted-foreground">{e.before ?? '—'}</span><span className="truncate rounded-sm bg-card px-1.5 py-0.5 text-foreground">{e.after ?? '—'}</span></div>
                    </div>
                  ))}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={busy} testId="conflict-cancel-button" onClick={p.onCancel}>Cancel</Button>
          <Button variant="secondary" size="sm" disabled={busy} testId="conflict-take-theirs-button" onClick={(): void => { void p.onTakeTheirs(); }}>{p.pendingAction === 'take_theirs' ? 'Reloading…' : 'Take theirs'}</Button>
          <Button variant="primary" size="sm" disabled={busy} testId="conflict-keep-mine-button" onClick={(): void => { void p.onKeepMine(); }}>{p.pendingAction === 'keep_mine' ? 'Saving…' : 'Keep mine'}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
