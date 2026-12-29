import type { ReactElement } from 'react';
import type { AgentProfile, DefinitionUpdate } from '@prometheon/contracts';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Icon,
  useI18n,
} from '@prometheon/ui';

export interface AgentCardActionsProps {
  readonly agent: AgentProfile;
  readonly isArchived: boolean;
  readonly showActions: boolean;
  readonly showPerformanceCard: boolean;
  readonly isFlipped: boolean;
  readonly onToggleFlip: () => void;
  readonly installOffer: DefinitionUpdate | undefined;
  readonly onInstallUpdate: ((agent: AgentProfile) => void) | undefined;
  readonly onEdit: ((agent: AgentProfile) => void) | undefined;
  readonly onRename: ((agent: AgentProfile) => void) | undefined;
  readonly onArchive: ((agent: AgentProfile, archived: boolean) => void) | undefined;
  readonly onTest: ((agent: AgentProfile) => void) | undefined;
  readonly onDuplicate: ((agent: AgentProfile) => void) | undefined;
  readonly onDelete: ((agent: AgentProfile) => void) | undefined;
}

export function AgentCardActions(props: AgentCardActionsProps): ReactElement | null {
  const {
    agent,
    isArchived,
    showActions,
    showPerformanceCard,
    isFlipped,
    onToggleFlip,
    installOffer,
    onInstallUpdate,
    onEdit,
    onRename,
    onArchive,
    onTest,
    onDuplicate,
    onDelete,
  } = props;
  const { t } = useI18n();

  const hasMenuActions =
    installOffer !== undefined ||
    onRename !== undefined ||
    onArchive !== undefined ||
    onTest !== undefined ||
    onDuplicate !== undefined ||
    onDelete !== undefined;

  if (!showActions && !showPerformanceCard) return null;

  return (
    <div className="flex shrink-0 items-center gap-0.5">
      {showPerformanceCard ? (
        <Button
          variant="ghost"
          size="xs"
          ariaPressed={isFlipped}
          ariaLabel={
            isFlipped
              ? t('agentCard.showFrontOf', { name: agent.name })
              : t('agentCard.flipNamed', { name: agent.name })
          }
          title={isFlipped ? t('agentCard.showFront') : t('agentCard.flipCard')}
          testId={`agent-card-flip-${agent.id}`}
          onClick={onToggleFlip}
        >
          <Icon name="rotate-cw" className="h-3 w-3 shrink-0" aria-hidden="true" />
          <span>{isFlipped ? t('agentCard.front') : t('agentCard.flip')}</span>
        </Button>
      ) : null}

      {showActions && onEdit !== undefined ? (
        <Button
          variant="ghost"
          size="sm"
          ariaLabel={t('agentCard.editNamed', { name: agent.name })}
          title={t('agentCard.editNamed', { name: agent.name })}
          testId={`agent-edit-${agent.id}`}
          onClick={(): void => {
            onEdit(agent);
          }}
        >
          <Icon name="pencil" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{t('agentCard.edit')}</span>
        </Button>
      ) : null}

      {hasMenuActions && showActions ? (
        <ActionMenu
          ariaLabel={t('agentCard.moreActions', { name: agent.name })}
          testId={`agent-actions-menu-${agent.id}`}
        >
          {installOffer !== undefined && onInstallUpdate !== undefined ? (
            <DropdownMenuItem
              testId={`agent-install-update-${agent.id}`}
              onSelect={(): void => {
                onInstallUpdate(agent);
              }}
            >
              <span>{t('agentCard.installUpdate')}</span>
              <Icon name="download" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {onRename !== undefined ? (
            <DropdownMenuItem
              testId={`agent-rename-${agent.id}`}
              onSelect={(): void => {
                onRename(agent);
              }}
            >
              {t('retention.rename')}
            </DropdownMenuItem>
          ) : null}
          {onArchive !== undefined ? (
            <DropdownMenuItem
              testId={`agent-archive-${agent.id}`}
              onSelect={(): void => {
                onArchive(agent, !isArchived);
              }}
            >
              {isArchived ? t('retention.unarchive') : t('retention.archive')}
            </DropdownMenuItem>
          ) : null}
          {onTest !== undefined ? (
            <DropdownMenuItem
              testId={`agent-test-${agent.id}`}
              onSelect={(): void => {
                onTest(agent);
              }}
            >
              <span>{t('agentCard.test')}</span>
              <Icon name="flask-conical" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {onDuplicate !== undefined ? (
            <DropdownMenuItem
              testId={`agent-duplicate-${agent.id}`}
              onSelect={(): void => {
                onDuplicate(agent);
              }}
            >
              <span>{t('agentCard.duplicate')}</span>
              <Icon name="copy" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {(onTest !== undefined || onDuplicate !== undefined) && onDelete !== undefined ? (
            <DropdownMenuSeparator />
          ) : null}
          {onDelete !== undefined ? (
            <DropdownMenuItem
              destructive
              testId={`agent-delete-${agent.id}`}
              onSelect={(): void => {
                onDelete(agent);
              }}
            >
              <span>{t('retention.delete')}</span>
              <Icon name="trash-2" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
        </ActionMenu>
      ) : null}
    </div>
  );
}
