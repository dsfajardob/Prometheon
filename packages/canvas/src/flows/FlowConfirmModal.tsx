import { Fragment, useEffect } from 'react';
import type { ReactElement } from 'react';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

export type FlowConfirmAction = 'duplicate' | 'delete' | 'install_update';
export type FlowConfirmTargetKind = 'flow' | 'template' | 'agent';

export interface FlowConfirmModalProps {
  readonly isOpen: boolean;
  readonly action: FlowConfirmAction;
  readonly targetKind: FlowConfirmTargetKind;
  readonly targetName: string;
  readonly targetId: string;
  readonly isPending?: boolean | undefined;
  /** The shipped version an `install_update` puts in place of the user's copy. */
  readonly installVersion?: number | undefined;
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}

function getConfirmHeading(
  action: FlowConfirmAction,
  targetKind: FlowConfirmTargetKind,
): MessageKey {
  const kind = targetKind === 'template' ? 'Template' : 'Flow';
  switch (action) {
    case 'duplicate':
      return `flows.confirm.duplicate${kind}`;
    case 'delete':
      return `flows.confirm.delete${kind}`;
    case 'install_update':
      return 'flows.confirm.installTitle';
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
    installVersion,
    onCancel,
    onConfirm,
  } = props;
  const { t } = useI18n();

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
  const isInstall = action === 'install_update';
  const heading = t(getConfirmHeading(action, targetKind));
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
    >
      <div {...part('dialog', { state: 'open' })} className="w-full max-w-md rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-pop">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0 space-y-0.5">
            <h2
              id="flow-confirm-modal-title"
              className="text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {heading}
            </h2>
            <p className="truncate text-xs text-muted-foreground">
              {targetName}
            </p>
          </div>

          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            aria-label={t('flows.confirm.close')}
            onClick={onCancel}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <p className="mt-4 text-mid leading-relaxed text-muted-foreground">
          {isInstall
            ? t('flows.confirm.installBody', { version: String(installVersion ?? ''), name: targetName })
            : t(isDelete ? (targetKind === 'template' ? 'flows.confirm.deleteTemplateBody' : 'flows.confirm.deleteFlowBody') : 'flows.confirm.duplicateBody')
              .split('{path}')
              .map((segment, i) => (i === 0 ? segment : <Fragment key={segment}><span className="font-mono text-xs text-foreground">{configFilePath}</span>{segment}</Fragment>))}
        </p>

        <div className="mt-5 flex items-center justify-end gap-2">
          <Button
            variant="secondary"
            size="md"
            onClick={onCancel}
            disabled={isPending}
            testId="flow-confirm-cancel"
          >
            <span>{t('ui.common.cancel')}</span>
          </Button>
          <Button
            variant={isDelete ? 'danger' : 'primary'}
            size="md"
            onClick={onConfirm}
            disabled={isPending}
            testId="flow-confirm-accept"
          >
            <span>
              {t(isInstall
                ? isPending ? 'flows.confirm.installing' : 'flows.confirm.install'
                : isPending
                  ? isDelete ? 'flows.confirm.deleting' : 'flows.confirm.duplicating'
                  : isDelete ? 'flows.delete' : 'flows.duplicate')}
            </span>
          </Button>
        </div>
      </div>
    </div>
  );
}
