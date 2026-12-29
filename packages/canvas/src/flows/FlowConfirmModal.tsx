import { Fragment } from 'react';
import type { ReactElement } from 'react';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Icon,
  useI18n,
} from '@prometheon/ui';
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
    <AlertDialog
      open={isOpen}
      onOpenChange={(nextOpen): void => {
        if (!nextOpen && !isPending) {
          onCancel();
        }
      }}
    >
      <AlertDialogContent
        testId="flow-confirm-modal"
        className="max-w-md"
      >
        <AlertDialogHeader className="flex-row items-start justify-between gap-3 pr-5">
          <div className="min-w-0 space-y-0.5">
            <AlertDialogTitle className="text-popover-foreground">
              {heading}
            </AlertDialogTitle>
            <AlertDialogDescription className="truncate">
              {targetName}
            </AlertDialogDescription>
          </div>

          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel={t('flows.confirm.close')}
            disabled={isPending}
            onClick={onCancel}
            className="shrink-0"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </Button>
        </AlertDialogHeader>

        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          <p className="text-mid leading-relaxed text-muted-foreground">
            {isInstall
              ? t('flows.confirm.installBody', { version: String(installVersion ?? ''), name: targetName })
              : t(isDelete ? (targetKind === 'template' ? 'flows.confirm.deleteTemplateBody' : 'flows.confirm.deleteFlowBody') : 'flows.confirm.duplicateBody')
                .split('{path}')
                .map((segment, i) => (i === 0 ? segment : <Fragment key={segment}><span className="font-mono text-xs text-foreground">{configFilePath}</span>{segment}</Fragment>))}
          </p>
        </div>

        <AlertDialogFooter>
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
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
