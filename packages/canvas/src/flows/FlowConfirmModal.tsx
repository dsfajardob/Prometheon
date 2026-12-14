import { useEffect } from 'react';
import type { ReactElement } from 'react';
import { Button } from '@prometheon/ui';
import { AlertTriangle, Copy, Trash2, X } from 'lucide-react';

export type FlowConfirmAction = 'duplicate' | 'delete';
export type FlowConfirmTargetKind = 'flow' | 'template';

export interface FlowConfirmModalProps {
  readonly isOpen: boolean;
  readonly action: FlowConfirmAction;
  readonly targetKind: FlowConfirmTargetKind;
  readonly targetName: string;
  readonly targetId: string;
  readonly isPending?: boolean | undefined;
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}

function getConfirmHeading(
  action: FlowConfirmAction,
  targetKind: FlowConfirmTargetKind,
): string {
  switch (action) {
    case 'duplicate':
      return targetKind === 'template'
        ? 'Duplicate template?'
        : 'Duplicate flow?';
    case 'delete':
      return targetKind === 'template' ? 'Delete template?' : 'Delete flow?';
    default:
      return action satisfies never;
  }
}

export function FlowConfirmModal(
  props: FlowConfirmModalProps,
): ReactElement | null {
  const {
    isOpen,
    action,
    targetKind,
    targetName,
    targetId,
    isPending = false,
    onCancel,
    onConfirm,
  } = props;

  useEffect(() => {
    if (!isOpen) {
      return undefined;
    }
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onCancel();
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [isOpen, onCancel]);

  if (!isOpen) {
    return null;
  }

  const isDelete = action === 'delete';
  const heading = getConfirmHeading(action, targetKind);
  const configFilePath =
    targetKind === 'template'
      ? `flow-templates/${targetId}.json`
      : `flows/${targetId}.json`;

  return (
    <div
      data-testid="flow-confirm-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="flow-confirm-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-foreground/35 p-4 backdrop-blur-xs"
    >
      <div className="w-full max-w-md rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-2xl">
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-start gap-3">
            <span
              aria-hidden="true"
              className={
                isDelete
                  ? 'flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-destructive/40 bg-destructive/12 text-destructive'
                  : 'flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-primary/40 bg-primary/12 text-primary'
              }
            >
              {isDelete ? (
                <Trash2 className="h-4 w-4" />
              ) : (
                <Copy className="h-4 w-4" />
              )}
            </span>
            <div className="space-y-1">
              <h2
                id="flow-confirm-modal-title"
                className="text-sm font-semibold text-popover-foreground"
              >
                {heading}
              </h2>
              <p className="text-xs font-medium text-muted-foreground">
                {targetName}
              </p>
            </div>
          </div>

          <button
            type="button"
            aria-label="Close confirmation dialog"
            onClick={onCancel}
            className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="mt-4 rounded-lg border border-border bg-muted p-3 text-xs leading-relaxed text-muted-foreground">
          {isDelete ? (
            <div className="flex items-start gap-2">
              <AlertTriangle
                className="mt-0.5 h-3.5 w-3.5 shrink-0 text-destructive"
                aria-hidden="true"
              />
              <p>
                This will permanently remove the{' '}
                {targetKind === 'template' ? 'template' : 'flow'} definition{' '}
                <code className="rounded border border-border bg-card px-1 py-0.5 font-mono text-[11px] text-card-foreground">
                  {configFilePath}
                </code>{' '}
                and cannot be undone.
              </p>
            </div>
          ) : (
            <p>
              This will create an independent copy of{' '}
              <code className="rounded border border-border bg-card px-1 py-0.5 font-mono text-[11px] text-card-foreground">
                {configFilePath}
              </code>{' '}
              along with its turns, rounds, agents, and connections.
            </p>
          )}
        </div>

        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            variant="ghost"
            size="sm"
            onClick={onCancel}
            disabled={isPending}
            testId="flow-confirm-cancel"
          >
            <span>Cancel</span>
          </Button>
          <Button
            variant={isDelete ? 'danger' : 'primary'}
            size="sm"
            onClick={onConfirm}
            disabled={isPending}
            testId="flow-confirm-accept"
          >
            <span>
              {isPending
                ? isDelete
                  ? 'Deleting...'
                  : 'Duplicating...'
                : isDelete
                  ? 'Delete'
                  : 'Duplicate'}
            </span>
          </Button>
        </div>
      </div>
    </div>
  );
}
