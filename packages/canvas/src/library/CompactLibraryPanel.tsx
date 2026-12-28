import { useMemo, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import type {
  LibraryItemId,
  LibraryItemKind,
  LibraryScannedItem,
} from '@prometheon/contracts';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Icon,
  Input,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

export interface CompactLibraryPanelProps {
  readonly items: readonly LibraryScannedItem[];
  readonly pickedItemId: LibraryItemId | null;
  readonly agentCount: number;
  readonly onPickItem: (itemId: LibraryItemId | null) => void;
  readonly onAttachAllAgents: (itemId: LibraryItemId) => void | Promise<void>;
  readonly onOpenLibrary: () => void;
  readonly className?: string | undefined;
}

/** A kind's short label: the wire value stays as sent. */
const kindShortKey = (kind: LibraryItemKind): MessageKey => `library.kindShort.${kind}`;

function readDraggedLibraryItemId(
  dataTransfer: DataTransfer | null,
): LibraryItemId | null {
  if (dataTransfer === null) {
    return null;
  }
  const customId = dataTransfer
    .getData('application/x-prometheon-library-item-id')
    .trim();
  const fallbackId = dataTransfer.getData('text/plain').trim();
  const resolved = customId.length > 0 ? customId : fallbackId;
  return resolved.length > 0 ? resolved : null;
}

export function CompactLibraryPanel(
  props: CompactLibraryPanelProps,
): ReactElement {
  const {
    items,
    pickedItemId,
    agentCount,
    onPickItem,
    onAttachAllAgents,
    onOpenLibrary,
    className,
  } = props;

  const [searchQuery, setSearchQuery] = useState<string>('');
  const [isAllDropOver, setIsAllDropOver] = useState<boolean>(false);
  const [pendingAllItem, setPendingAllItem] =
    useState<LibraryScannedItem | null>(null);
  const [isApplyingAll, setIsApplyingAll] = useState<boolean>(false);

  const { t } = useI18n();
  const enabledItems = useMemo<readonly LibraryScannedItem[]>(
    () => items.filter((item) => item.enabled),
    [items],
  );

  const filteredItems = useMemo<readonly LibraryScannedItem[]>(() => {
    const query = searchQuery.trim().toLowerCase();
    if (query.length === 0) {
      return enabledItems;
    }
    return enabledItems.filter(
      (item) =>
        item.name.toLowerCase().includes(query) ||
        item.description.toLowerCase().includes(query) ||
        item.kind.toLowerCase().includes(query),
    );
  }, [enabledItems, searchQuery]);

  const pickedItem = useMemo<LibraryScannedItem | null>(
    () =>
      pickedItemId === null
        ? null
        : (enabledItems.find((item) => item.id === pickedItemId) ?? null),
    [enabledItems, pickedItemId],
  );

  if (enabledItems.length === 0) {
    return (
      <p
        data-testid="agents-library-callout"
        className={cn('text-mid text-muted-foreground', className)}
      >
        {t('agentsPage.libraryEmpty')}{' '}
        <button
          {...part('link')}
          type="button"
          data-testid="agents-open-library-link"
          onClick={onOpenLibrary}
          className="cursor-pointer text-foreground underline decoration-border-strong underline-offset-4 transition-colors hover:text-primary"
        >
          {t('agentsPage.openLibrary')}
        </button>
      </p>
    );
  }

  function handleItemDragStart(
    event: DragEvent<HTMLDivElement>,
    itemId: LibraryItemId,
  ): void {
    if (event.dataTransfer === null) {
      return;
    }
    event.dataTransfer.setData(
      'application/x-prometheon-library-item-id',
      itemId,
    );
    event.dataTransfer.setData('text/plain', itemId);
    event.dataTransfer.effectAllowed = 'copy';
  }

  function handleAllDragOver(event: DragEvent<HTMLButtonElement>): void {
    event.preventDefault();
    if (event.dataTransfer !== null) {
      event.dataTransfer.dropEffect = 'copy';
    }
    if (!isAllDropOver) {
      setIsAllDropOver(true);
    }
  }

  function handleAllDragLeave(event: DragEvent<HTMLButtonElement>): void {
    if (
      event.relatedTarget instanceof Node &&
      event.currentTarget.contains(event.relatedTarget)
    ) {
      return;
    }
    setIsAllDropOver(false);
  }

  function handleAllDrop(event: DragEvent<HTMLButtonElement>): void {
    event.preventDefault();
    setIsAllDropOver(false);
    const draggedId = readDraggedLibraryItemId(event.dataTransfer);
    if (draggedId === null) {
      return;
    }
    const matched = enabledItems.find((item) => item.id === draggedId);
    if (matched !== undefined && agentCount > 0) {
      setPendingAllItem(matched);
    }
  }

  async function handleConfirmAttachAll(): Promise<void> {
    if (pendingAllItem === null) {
      return;
    }
    setIsApplyingAll(true);
    try {
      await onAttachAllAgents(pendingAllItem.id);
      setPendingAllItem(null);
    } finally {
      setIsApplyingAll(false);
    }
  }

  return (
    <aside
      {...part('panel')}
      data-testid="compact-library-panel"
      aria-label={t('compactLibrary.aria')}
      className={cn(
        'flex flex-col gap-3 rounded-lg border border-border bg-card p-3.5 text-card-foreground shadow-card',
        className,
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Icon name="sparkles"
            className="h-3.5 w-3.5 shrink-0 text-primary"
            aria-hidden="true"
          />
          <h2 className="truncate text-xs font-semibold tracking-tight text-foreground">
            {t('compactLibrary.title')}
          </h2>
          <span className="text-2xs tabular-nums text-muted-foreground">
            {String(enabledItems.length)}
          </span>
        </div>
        <button
          {...part('link')}
          type="button"
          data-testid="agents-open-library-link"
          onClick={onOpenLibrary}
          className="cursor-pointer text-2xs text-muted-foreground underline decoration-border-strong underline-offset-4 transition-colors hover:text-primary"
        >
          {t('agentsPage.openLibrary')}
        </button>
      </div>

      <div className="relative">
        <Icon name="search"
          className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
          aria-hidden="true"
        />
        <Input
          type="search"
          value={searchQuery}
          onChange={(event): void => {
            setSearchQuery(event.currentTarget.value);
          }}
          placeholder={t('compactLibrary.filter')}
          ariaLabel={t('compactLibrary.filterAria')}
          testId="compact-library-search"
          className="h-8 pl-8 text-xs"
        />
      </div>

      <button
        {...part('row', { state: { 'drop-target': isAllDropOver } })}
        type="button"
        data-testid="library-attach-all-agents"
        onDragOver={handleAllDragOver}
        onDragLeave={handleAllDragLeave}
        onDrop={handleAllDrop}
        onClick={(): void => {
          if (pickedItem !== null && agentCount > 0) {
            setPendingAllItem(pickedItem);
          }
        }}
        className={cn(
          'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md border border-dashed px-2.5 py-2 text-left text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
          isAllDropOver
            ? 'border-primary bg-primary/10 text-foreground'
            : pickedItem !== null && agentCount > 0
              ? 'border-primary/60 bg-muted/60 text-foreground hover:border-primary hover:bg-muted'
              : 'border-border bg-muted/40 text-muted-foreground hover:border-border-strong',
        )}
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <Icon name="layers" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate font-medium">{t('settingsGeneral.capAll')}</span>
        </span>
        <span className="shrink-0 text-2xs tabular-nums">
          {pickedItem !== null && agentCount > 0
            ? t('compactLibrary.attachTo', { n: agentCount })
            : t('compactLibrary.dropHere', { n: agentCount })}
        </span>
      </button>

      {filteredItems.length === 0 ? (
        <p className="py-2 text-center text-xs text-muted-foreground">
          {t('compactLibrary.noMatch')}
        </p>
      ) : (
        <div className="flex max-h-80 flex-col gap-1.5 overflow-y-auto pr-0.5">
          {filteredItems.map((item) => {
            const isPicked = pickedItemId === item.id;
            return (
              <div
                {...part('row', { state: { selected: isPicked } })}
                key={item.id}
                draggable={true}
                data-testid={`compact-library-item-${item.id}`}
                onDragStart={(event): void => {
                  handleItemDragStart(event, item.id);
                }}
                className={cn(
                  'flex items-center justify-between gap-2 rounded-md border px-2 py-1.5 transition-colors',
                  isPicked
                    ? 'border-primary bg-primary/10'
                    : 'border-border bg-background/60 hover:border-border-strong',
                )}
              >
                <div className="flex min-w-0 flex-1 items-center gap-1.5">
                  <Icon name="grip-vertical"
                    className="h-3.5 w-3.5 shrink-0 cursor-grab text-muted-foreground"
                    aria-hidden="true"
                  />
                  <div className="min-w-0 flex-1">
                    <p
                      title={item.description || item.name}
                      className="truncate text-xs font-medium text-foreground"
                    >
                      {item.name}
                    </p>
                  </div>
                  <Badge tone="neutral">{t(kindShortKey(item.kind))}</Badge>
                </div>
                <Button
                  variant={isPicked ? 'primary' : 'secondary'}
                  size="xs"
                  ariaPressed={isPicked}
                  testId={`library-pick-${item.id}`}
                  onClick={(): void => {
                    onPickItem(isPicked ? null : item.id);
                  }}
                >
                  <span>{isPicked ? t('compactLibrary.picked') : t('compactLibrary.pick')}</span>
                </Button>
              </div>
            );
          })}
        </div>
      )}

      <AlertDialog
        open={pendingAllItem !== null}
        onOpenChange={(open): void => {
          if (!open && !isApplyingAll) {
            setPendingAllItem(null);
          }
        }}
      >
        <AlertDialogContent testId="confirm-attach-all-modal">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('compactLibrary.confirmTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {pendingAllItem !== null
                ? t(agentCount === 1 ? 'compactLibrary.confirm.one' : 'compactLibrary.confirm.other', { name: pendingAllItem.name, n: agentCount })
                : ''}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button
              variant="secondary"
              size="md"
              disabled={isApplyingAll}
              testId="confirm-attach-all-cancel"
              onClick={(): void => {
                setPendingAllItem(null);
              }}
            >
              <span>{t('ui.common.cancel')}</span>
            </Button>
            <Button
              variant="primary"
              size="md"
              disabled={isApplyingAll}
              testId="confirm-attach-all-confirm"
              onClick={(): void => {
                void handleConfirmAttachAll();
              }}
            >
              <span>{isApplyingAll ? t('compactLibrary.attaching') : t('compactLibrary.attachAll')}</span>
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </aside>
  );
}
