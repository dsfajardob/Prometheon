import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ConcurrencyConflictPayload } from '@prometheon/contracts';
import { extractConcurrencyConflict } from '@prometheon/domain';
import { Button, Icon, getLocale, part, translate, useBottomClearance, useI18n } from '@prometheon/ui';
import { ConcurrencyConflictDialog } from './ConcurrencyConflictDialog';

export interface UndoBannerProps {
  readonly message: string;
  readonly busy?: boolean | undefined;
  readonly onUndo: () => void | Promise<void>;
  readonly onDismiss: () => void;
  readonly testId?: string | undefined;
}
export function UndoBanner({ message, busy = false, onUndo, onDismiss, testId = 'versions-undo-banner' }: UndoBannerProps): ReactElement {
  const { t } = useI18n();
  return (
    <div {...part('toast', { tone: 'info' })} role="status" data-testid={testId} className="pointer-events-auto flex items-center gap-3 rounded-lg border border-border bg-popover/95 px-3.5 py-2 text-xs text-popover-foreground shadow-pop backdrop-blur-md">
      <span className="min-w-0 flex-1 truncate font-medium">{message}</span>
      <Button variant="secondary" size="xs" disabled={busy} testId="undo-action-button" onClick={(): void => { void onUndo(); }}><Icon name="rotate-ccw" className="size-3" aria-hidden="true" /><span>{busy ? t('undoBanner.undoing') : t('builder.undo')}</span></Button>
      <Button variant="ghost" size="icon-sm" disabled={busy} ariaLabel={t('undoBanner.dismiss')} testId="undo-dismiss-button" onClick={onDismiss} className="size-6"><Icon name="x" className="size-3.5" aria-hidden="true" /></Button>
    </div>
  );
}

export interface ConflictState<TPayload> { readonly id: string; readonly name: string; readonly payload: TPayload; readonly conflict: ConcurrencyConflictPayload }
export type UndoActionState = { readonly kind: 'save'; readonly id: string; readonly name: string; readonly prevRevision: number } | { readonly kind: 'delete'; readonly id: string; readonly name: string };
export interface VersionRecoveryOverlayProps<TPayload> {
  readonly entityKindLabel: 'agent' | 'flow';
  readonly conflictState: ConflictState<TPayload> | null;
  readonly onUpdateConflict: (next: ConflictState<TPayload> | null) => void;
  readonly onKeepMine: (state: ConflictState<TPayload>) => Promise<void>;
  readonly onTakeTheirs: (state: ConflictState<TPayload>) => Promise<void>;
  readonly undoState: UndoActionState | null;
  readonly onClearUndo: () => void;
  readonly onUndo: (state: UndoActionState) => Promise<void>;
  readonly onUndoError: (err: unknown) => void;
}
export function VersionRecoveryOverlay<TPayload>(p: VersionRecoveryOverlayProps<TPayload>): ReactElement {
  const [pendingAction, setPendingAction] = useState<'keep_mine' | 'take_theirs' | null>(null);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const [undoBusy, setUndoBusy] = useState<boolean>(false);
  const { t } = useI18n();
  const bottom = useBottomClearance();
  const runConflict = async (kind: 'keep_mine' | 'take_theirs', fn: (s: ConflictState<TPayload>) => Promise<void>): Promise<void> => {
    if (p.conflictState === null) return;
    const snap = p.conflictState;
    setPendingAction(kind); setConflictError(null);
    try { await fn(snap); } catch (err: unknown) {
      const next = kind === 'keep_mine' ? extractConcurrencyConflict(err) : null;
      if (next !== null) p.onUpdateConflict({ ...snap, conflict: next });
      else setConflictError(err instanceof Error ? err.message : translate(getLocale(), 'undoBanner.failed'));
    } finally { setPendingAction(null); }
  };
  return (
    <>
      <ConcurrencyConflictDialog
        open={p.conflictState !== null} entityKindLabel={p.entityKindLabel} entityName={p.conflictState?.name ?? ''}
        conflict={p.conflictState?.conflict ?? null} pendingAction={pendingAction} errorMessage={conflictError}
        onKeepMine={(): Promise<void> => runConflict('keep_mine', p.onKeepMine)} onTakeTheirs={(): Promise<void> => runConflict('take_theirs', p.onTakeTheirs)}
        onCancel={(): void => { p.onUpdateConflict(null); setConflictError(null); }}
      />
      {p.undoState !== null ? (
        <div className="pointer-events-none fixed right-4 bottom-4 z-40" style={{ bottom }}>
          <UndoBanner
            message={t(p.undoState.kind === 'save' ? 'undoBanner.saved' : 'undoBanner.deleted', { name: p.undoState.name })} busy={undoBusy} onDismiss={p.onClearUndo}
            onUndo={async (): Promise<void> => { if (p.undoState === null) return; setUndoBusy(true); try { await p.onUndo(p.undoState); p.onClearUndo(); } catch (err: unknown) { p.onUndoError(err); } finally { setUndoBusy(false); } }}
          />
        </div>
      ) : null}
    </>
  );
}
