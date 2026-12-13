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
        onCancel();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-xs"
    >
      <div className="w-full max-w-md rounded-xl border border-zinc-800 bg-[#121215] p-5 text-zinc-100 shadow-2xl">
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-start gap-3">
            <span
              aria-hidden="true"
              className={
                isDelete
                  ? 'flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-rose-500/40 bg-rose-500/15 text-rose-300'
                  : 'flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-sky-500/40 bg-sky-500/15 text-sky-300'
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
                className="text-sm font-semibold text-zinc-100"
              >
                {heading}
              </h2>
              <p className="text-xs font-medium text-zinc-300">{targetName}</p>
            </div>
          </div>

          <button
            type="button"
            aria-label="Close confirmation dialog"
            onClick={onCancel}
            className="rounded-md p-1 text-zinc-400 transition-colors hover:bg-zinc-800 hover:text-zinc-100"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="mt-4 rounded-lg border border-zinc-800/90 bg-[#0b0b0d] p-3 text-xs leading-relaxed text-zinc-400">
          {isDelete ? (
            <div className="flex items-start gap-2">
              <AlertTriangle
                className="mt-0.5 h-3.5 w-3.5 shrink-0 text-rose-400"
                aria-hidden="true"
              />
              <p>
                This will permanently remove the{' '}
                {targetKind === 'template' ? 'template' : 'flow'} definition{' '}
                <code className="rounded bg-zinc-900 px-1 py-0.5 font-mono text-[11px] text-zinc-200">
                  {configFilePath}
                </code>{' '}
                and cannot be undone.
              </p>
            </div>
          ) : (
            <p>
              This will create an independent copy of{' '}
              <code className="rounded bg-zinc-900 px-1 py-0.5 font-mono text-[11px] text-zinc-200">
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
