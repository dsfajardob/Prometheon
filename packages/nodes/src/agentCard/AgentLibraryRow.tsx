import type { ReactElement } from 'react';
import type { AgentProfile, LibraryItemId, LibraryScannedItem } from '@prometheon/contracts';
import { Button, Icon, part, useI18n } from '@prometheon/ui';

export interface AgentLibraryRowProps {
  readonly agent: AgentProfile;
  readonly attachedLibraryItems: readonly LibraryScannedItem[];
  readonly removedLibraryItems: readonly LibraryScannedItem[];
  readonly pickedLibraryItem: LibraryScannedItem | null;
  readonly canAttachPicked: boolean;
  readonly onAttachLibraryItem: ((agent: AgentProfile, itemId: LibraryItemId) => void) | undefined;
  readonly onDetachLibraryItem: ((agent: AgentProfile, itemId: LibraryItemId) => void) | undefined;
  readonly onRestoreLibraryItem: ((agent: AgentProfile, itemId: LibraryItemId) => void) | undefined;
}

export function AgentLibraryRow(props: AgentLibraryRowProps): ReactElement {
  const {
    agent,
    attachedLibraryItems,
    removedLibraryItems,
    pickedLibraryItem,
    canAttachPicked,
    onAttachLibraryItem,
    onDetachLibraryItem,
    onRestoreLibraryItem,
  } = props;
  const { t } = useI18n();

  return (
    <div
      data-testid={`agent-library-items-${agent.id}`}
      className="flex flex-wrap items-center gap-1.5"
    >
      {attachedLibraryItems.map((item) => (
        <span
          {...part('chip', { tone: 'neutral' })}
          key={item.id}
          data-testid={`agent-lib-chip-${agent.id}-${item.id}`}
          className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted/70 px-1.5 py-0.5 text-2xs font-medium text-foreground"
        >
          <span className="max-w-36 truncate">{item.name}</span>
          {onDetachLibraryItem !== undefined ? (
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              type="button"
              aria-label={t('agentCard.detach', { name: item.name })}
              title={t('agentCard.detach', { name: item.name })}
              data-testid={`agent-lib-detach-${agent.id}-${item.id}`}
              onClick={(): void => {
                onDetachLibraryItem(agent, item.id);
              }}
              className="inline-flex h-3.5 w-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              <Icon name="x" className="h-2.5 w-2.5" aria-hidden="true" />
            </button>
          ) : null}
        </span>
      ))}
      {removedLibraryItems.map((item) => (
        <span
          {...part('chip', { tone: 'neutral', state: { disabled: true } })}
          key={`removed-${item.id}`}
          data-testid={`agent-lib-removed-chip-${agent.id}-${item.id}`}
          className="inline-flex items-center gap-1 rounded-sm border border-border/70 bg-muted/40 px-1.5 py-0.5 text-2xs text-muted-foreground line-through opacity-75"
        >
          <span className="max-w-36 truncate">{item.name}</span>
          {onRestoreLibraryItem !== undefined ? (
            <button
              {...part('button', { variant: 'link', size: 'xs' })}
              type="button"
              aria-label={t('agentCard.restore', { name: item.name })}
              data-testid={`agent-lib-restore-${agent.id}-${item.id}`}
              onClick={(): void => {
                onRestoreLibraryItem(agent, item.id);
              }}
              className="ml-0.5 inline-block cursor-pointer font-medium text-primary no-underline hover:underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              Restore
            </button>
          ) : null}
        </span>
      ))}
      {canAttachPicked && pickedLibraryItem !== null && onAttachLibraryItem !== undefined ? (
        <Button
          variant="secondary"
          size="sm"
          testId={`agent-attach-picked-${agent.id}`}
          title={t('agentCard.attachNamed', { name: pickedLibraryItem.name })}
          onClick={(): void => {
            onAttachLibraryItem(agent, pickedLibraryItem.id);
          }}
          className="h-6 px-2 text-2xs"
        >
          <Icon name="plus" className="h-3 w-3 shrink-0" aria-hidden="true" />
          <span>{t('agentCard.attach')}</span>
        </Button>
      ) : null}
    </div>
  );
}
