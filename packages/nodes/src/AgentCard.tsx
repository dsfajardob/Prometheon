import { useState } from 'react';
import type { ChangeEvent, DragEvent, ReactElement } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  AgentRuntimeConfig,
  EffortId,
  HarnessOverview,
  LibraryItemId,
  LibraryScannedItem,
  PlanQuotaWindow,
} from '@prometheon/contracts';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  IdenticonAvatar,
} from '@prometheon/ui';
import { Copy, FlaskConical, Pencil, Plus, Terminal, Trash2, TriangleAlert, X } from 'lucide-react';
import {
  findHarnessOverview,
  formatEffortLabel,
  getAgentCategoryMeta,
  getAgentIconColorMeta,
  getAvailableEffortsForProvider,
  getCatalogModelsForProvider,
  getOutputKindBadgeStyle,
  getSupportedEffortsForModel,
  isAgentCliMissing,
  matchSupportedEffort,
  parseEffortId,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';

export interface AgentCardProps {
  readonly agent: AgentProfile;
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  readonly compact?: boolean | undefined;
  readonly viewMode?: 'cards' | 'list' | undefined;
  readonly scopeLabel?: string | undefined;
  /**
   * Show the category label in the meta line. Grouped rosters that already
   * head each section with the category pass `false` to avoid repeating it.
   */
  readonly showCategory?: boolean | undefined;
  readonly onSelect?: ((agent: AgentProfile) => void) | undefined;
  readonly onEdit?: ((agent: AgentProfile) => void) | undefined;
  readonly onTest?: ((agent: AgentProfile) => void) | undefined;
  readonly onDuplicate?: ((agent: AgentProfile) => void) | undefined;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly onQuickModelChange?:
    | ((
        agent: AgentProfile,
        nextModel: string,
        nextEffort: EffortId | null,
      ) => void)
    | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly avatarUrl?: string | null | undefined;
  readonly attachedLibraryItems?: readonly LibraryScannedItem[] | undefined;
  readonly removedLibraryItems?: readonly LibraryScannedItem[] | undefined;
  readonly pickedLibraryItem?: LibraryScannedItem | null | undefined;
  readonly onAttachLibraryItem?:
    | ((agent: AgentProfile, itemId: LibraryItemId) => void)
    | undefined;
  readonly onDetachLibraryItem?:
    | ((agent: AgentProfile, itemId: LibraryItemId) => void)
    | undefined;
  readonly onRestoreLibraryItem?:
    | ((agent: AgentProfile, itemId: LibraryItemId) => void)
    | undefined;
}

/** Quiet field recipe shared by the inline model & effort selects. */
const QUIET_SELECT_CLASS =
  'h-8 min-w-0 rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-default disabled:opacity-70';

/** Borderless pill: the helper styles carry a border color we deliberately drop. */
const QUIET_PILL_CLASS =
  'inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap';

const MAX_CAPABILITY_PILLS = 3;

function formatRuntimePill(
  runtime: AgentRuntimeConfig,
  harnesses: readonly HarnessOverview[],
): string {
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      const providerName = resolveProviderDisplayName(
        harnesses,
        runtime.provider,
      );
      const model = runtime.model.trim();
      const parts: string[] = [providerName];
      if (model.length > 0) {
        parts.push(model);
      }
      if (runtime.effort !== undefined && runtime.effort !== null) {
        parts.push(runtime.effort);
      }
      return parts.join(' · ');
    }
    case 'custom_program': {
      const framework = runtime.recognized_framework?.trim();
      return framework !== undefined && framework.length > 0
        ? `Custom · ${framework}`
        : 'Custom Program';
    }
    default:
      return runtime satisfies never;
  }
}

function renderQuotaWindow(
  window: PlanQuotaWindow,
  index: number,
): ReactElement {
  const clampedPercent = Math.max(0, Math.min(100, window.used_percent));
  const roundedPercent = Math.round(clampedPercent);
  const isCritical = clampedPercent >= 95;
  const trimmedReset = window.reset_note.trim();

  return (
    <div
      key={`${window.label}-${String(index)}`}
      title={trimmedReset.length > 0 ? trimmedReset : undefined}
      className="flex min-w-0 flex-col gap-1"
    >
      <div className="flex items-center justify-between gap-2 text-[11px] leading-4">
        <span className="truncate text-muted-foreground">{window.label}</span>
        <span
          className={joinClassNames(
            'inline-flex shrink-0 items-center gap-1 tabular-nums',
            isCritical
              ? 'font-medium text-status-error'
              : 'text-muted-foreground',
          )}
        >
          {trimmedReset.length > 0 && clampedPercent === 0 ? (
            <span className="text-muted-foreground">{trimmedReset}</span>
          ) : null}
          <span>{`${String(roundedPercent)}%`}</span>
          {isCritical ? (
            <TriangleAlert
              className="h-3 w-3 shrink-0 text-status-error"
              aria-hidden="true"
            />
          ) : null}
        </span>
      </div>
      <div className="h-1 w-full overflow-hidden rounded-full bg-secondary">
        <div
          style={{ width: `${String(clampedPercent)}%` }}
          className={joinClassNames(
            'h-full rounded-full transition-[width] duration-200',
            isCritical ? 'bg-status-error' : 'bg-primary/70',
          )}
        />
      </div>
    </div>
  );
}

function MetaSeparator(): ReactElement {
  return (
    <span aria-hidden="true" className="text-muted-foreground/60">
      ·
    </span>
  );
}

export function AgentCard(props: AgentCardProps): ReactElement {
  const {
    agent,
    harnesses = [],
    compact = false,
    viewMode = 'cards',
    scopeLabel,
    showCategory = true,
    onSelect,
    onEdit,
    onTest,
    onDuplicate,
    onDelete,
    onQuickModelChange,
    className,
    testId,
    avatarUrl,
    attachedLibraryItems = [],
    removedLibraryItems = [],
    pickedLibraryItem = null,
    onAttachLibraryItem,
    onDetachLibraryItem,
    onRestoreLibraryItem,
  } = props;

  const [failedAvatarSrc, setFailedAvatarSrc] = useState<string | null>(null);
  const [isLibraryDragOver, setIsLibraryDragOver] = useState<boolean>(false);

  const isListLayout = !compact && viewMode === 'list';
  const outputKind = getOutputContractKind(agent.output_contract);
  const outputBadge = getOutputKindBadgeStyle(outputKind);
  const cliMissing = isAgentCliMissing(agent, harnesses);
  const trimmedScope = scopeLabel?.trim() ?? '';
  const uiMeta = agent.ui_meta ?? null;
  const category = uiMeta?.category ?? 'None';
  const categoryMeta =
    showCategory && category !== 'None' ? getAgentCategoryMeta(category) : null;
  const isArchived = uiMeta?.archived ?? false;
  const quotaWindows = !compact ? (uiMeta?.quota_windows ?? []) : [];

  const isDirectClass = uiMeta?.backing_kind === 'CliHarnessClass';
  const harnessOverview =
    agent.runtime.runtime_kind === 'cli_harness'
      ? findHarnessOverview(harnesses, agent.runtime.provider)
      : undefined;
  const canGenerateAssets =
    harnessOverview?.descriptor.capabilities.asset_generation ?? false;
  const isRawCli =
    isDirectClass ||
    (agent.runtime.runtime_kind === 'cli_harness' &&
      agent.runtime.system_prompt.trim() === '' &&
      agent.runtime.main_prompt.trim() === '');
  const hasShell =
    agent.runtime.runtime_kind === 'cli_harness' && agent.runtime.tools.shell;

  const iconGlyph = uiMeta?.icon_glyph?.trim() ?? '';
  const iconColorMeta = getAgentIconColorMeta(uiMeta?.icon_color);

  const showActions =
    !compact &&
    (onEdit !== undefined ||
      onTest !== undefined ||
      onDuplicate !== undefined ||
      onDelete !== undefined);
  const hasMenuActions =
    onTest !== undefined ||
    onDuplicate !== undefined ||
    onDelete !== undefined;

  const primaryClickHandler = onSelect ?? onEdit;

  // Quick model & effort selector options (non-compact cli_harness only)
  const cliRuntime =
    !compact && agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime
      : null;
  const catalogModels =
    cliRuntime !== null
      ? getCatalogModelsForProvider(harnesses, cliRuntime.provider)
      : [];
  const currentModelInCatalog =
    cliRuntime !== null &&
    catalogModels.some((item) => item.id === cliRuntime.model);
  const supportedEfforts =
    cliRuntime !== null
      ? getSupportedEffortsForModel(
          harnesses,
          cliRuntime.provider,
          cliRuntime.model,
        )
      : null;
  const effortDisabled =
    supportedEfforts !== null && supportedEfforts.length === 0;
  const availableEfforts: readonly EffortId[] =
    supportedEfforts !== null
      ? supportedEfforts
      : cliRuntime !== null
        ? getAvailableEffortsForProvider(
            harnesses,
            cliRuntime.provider,
            cliRuntime.effort,
          )
        : [];
  const selectedEffortValue: EffortId | null =
    cliRuntime !== null && !effortDisabled
      ? matchSupportedEffort(availableEfforts, cliRuntime.effort)
      : null;

  // The model & effort selects already show model and effort, so the meta line
  // only names the harness when they are visible.
  const runtimeSummary =
    cliRuntime !== null
      ? resolveProviderDisplayName(harnesses, cliRuntime.provider)
      : formatRuntimePill(agent.runtime, harnesses);

  function handleQuickModelSelect(
    event: ChangeEvent<HTMLSelectElement>,
  ): void {
    if (cliRuntime === null || onQuickModelChange === undefined) {
      return;
    }
    const nextModel = event.currentTarget.value;
    const nextSupported = getSupportedEffortsForModel(
      harnesses,
      cliRuntime.provider,
      nextModel,
    );
    let nextEffort: EffortId | null = cliRuntime.effort ?? null;
    if (nextSupported !== null) {
      nextEffort =
        nextSupported.length === 0
          ? null
          : matchSupportedEffort(nextSupported, nextEffort);
    }
    onQuickModelChange(agent, nextModel, nextEffort);
  }

  function handleQuickEffortSelect(
    event: ChangeEvent<HTMLSelectElement>,
  ): void {
    if (cliRuntime === null || onQuickModelChange === undefined) {
      return;
    }
    const nextEffort = parseEffortId(event.currentTarget.value);
    onQuickModelChange(agent, cliRuntime.model, nextEffort);
  }

  const canDropLibraryItem = !compact && onAttachLibraryItem !== undefined;
  const isPickedAlreadyAttached =
    pickedLibraryItem !== null &&
    (attachedLibraryItems.some((item) => item.id === pickedLibraryItem.id) ||
      (agent.runtime.runtime_kind === 'cli_harness' &&
        agent.runtime.tools.library_item_ids.includes(pickedLibraryItem.id)));
  const canAttachPicked =
    canDropLibraryItem && pickedLibraryItem !== null && !isPickedAlreadyAttached;
  const showLibraryRow =
    !compact &&
    (attachedLibraryItems.length > 0 ||
      removedLibraryItems.length > 0 ||
      canAttachPicked);

  function handleLibraryDragOver(event: DragEvent<HTMLElement>): void {
    if (!canDropLibraryItem) {
      return;
    }
    event.preventDefault();
    if (event.dataTransfer !== null) {
      event.dataTransfer.dropEffect = 'copy';
    }
    if (!isLibraryDragOver) {
      setIsLibraryDragOver(true);
    }
  }

  function handleLibraryDragLeave(event: DragEvent<HTMLElement>): void {
    if (
      event.relatedTarget instanceof Node &&
      event.currentTarget.contains(event.relatedTarget)
    ) {
      return;
    }
    setIsLibraryDragOver(false);
  }

  function handleLibraryDrop(event: DragEvent<HTMLElement>): void {
    if (!canDropLibraryItem || onAttachLibraryItem === undefined) {
      return;
    }
    event.preventDefault();
    setIsLibraryDragOver(false);
    const dt = event.dataTransfer;
    if (dt === null) {
      return;
    }
    const customId = dt.getData('application/x-prometheon-library-item-id').trim();
    const fallbackId = dt.getData('text/plain').trim();
    const itemId = customId.length > 0 ? customId : fallbackId;
    if (itemId.length > 0) {
      onAttachLibraryItem(agent, itemId);
    }
  }

  const avatarFile = uiMeta?.avatar_file?.trim() ?? '';
  const resolvedAvatarUrl =
    avatarFile.length > 0 && avatarUrl != null && avatarUrl.trim().length > 0
      ? avatarUrl
      : null;

  const avatarElement: ReactElement =
    resolvedAvatarUrl !== null && failedAvatarSrc !== resolvedAvatarUrl ? (
      <img
        src={resolvedAvatarUrl}
        alt={agent.name}
        data-testid={`agent-avatar-${agent.id}`}
        onError={(): void => {
          setFailedAvatarSrc(resolvedAvatarUrl);
        }}
        className={joinClassNames(
          'shrink-0 rounded-lg object-cover select-none',
          compact ? 'h-8 w-8' : 'h-10 w-10',
        )}
      />
    ) : iconGlyph.length > 0 ? (
      <div
        data-seed={agent.id}
        data-testid={`agent-avatar-${agent.id}`}
        aria-label={agent.name}
        className={joinClassNames(
          'flex shrink-0 items-center justify-center rounded-lg font-mono font-semibold select-none',
          compact ? 'h-8 w-8 text-xs' : 'h-9 w-9 text-xs',
          iconColorMeta.boxClassName,
        )}
      >
        <span>{iconGlyph}</span>
      </div>
    ) : (
      <IdenticonAvatar
        seed={agent.id}
        name={agent.name}
        size={compact ? 32 : 40}
        testId={`agent-avatar-${agent.id}`}
      />
    );

  // At most three quiet capability pills, most important first.
  const capabilityPills: ReactElement[] = [];
  if (cliMissing) {
    capabilityPills.push(
      <Badge key="cli-missing" tone="warning" testId="cli-missing-badge">
        <TriangleAlert className="h-3 w-3 shrink-0" aria-hidden="true" />
        <span>Not installed</span>
      </Badge>,
    );
  }
  capabilityPills.push(
    <span
      key="output"
      data-testid={`agent-output-badge-${agent.id}`}
      title={
        outputKind === 'Cards'
          ? 'Structured Kanban board cards output'
          : `Output: ${outputBadge.label}`
      }
      className={joinClassNames(QUIET_PILL_CLASS, outputBadge.className)}
    >
      {outputBadge.label}
    </span>,
  );
  if (canGenerateAssets) {
    capabilityPills.push(
      <span
        key="asset-generation"
        data-testid={`agent-asset-generation-badge-${agent.id}`}
        className={joinClassNames(
          QUIET_PILL_CLASS,
          'bg-status-warning/14 text-status-warning',
        )}
      >
        Generates assets
      </span>,
    );
  }
  if (hasShell) {
    capabilityPills.push(
      <span
        key="shell"
        data-testid={`agent-shell-badge-${agent.id}`}
        title="Can run shell commands"
        className={joinClassNames(
          QUIET_PILL_CLASS,
          'bg-secondary text-muted-foreground',
        )}
      >
        <span>shell</span>
      </span>,
    );
  }

  const nameElement: ReactElement =
    primaryClickHandler !== undefined ? (
      <button
        type="button"
        onClick={(): void => {
          primaryClickHandler(agent);
        }}
        className="min-w-0 cursor-pointer text-left focus-visible:underline focus-visible:outline-none"
      >
        <h3
          title={agent.name}
          className={joinClassNames(
            'truncate font-semibold tracking-tight text-card-foreground transition-colors hover:text-primary',
            compact ? 'text-xs leading-4' : 'text-sm leading-5',
          )}
        >
          {agent.name}
        </h3>
      </button>
    ) : (
      <h3
        title={agent.name}
        className={joinClassNames(
          'truncate font-semibold tracking-tight text-card-foreground',
          compact ? 'text-xs leading-4' : 'text-sm leading-5',
        )}
      >
        {agent.name}
      </h3>
    );

  const actionsElement: ReactElement | null = showActions ? (
    <div className="flex shrink-0 items-center gap-0.5">
      {onEdit !== undefined ? (
        <Button
          variant="ghost"
          size="sm"
          ariaLabel={`Edit ${agent.name}`}
          title={`Edit ${agent.name}`}
          testId={`agent-edit-${agent.id}`}
          onClick={(): void => {
            onEdit(agent);
          }}
        >
          <Pencil className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>Edit</span>
        </Button>
      ) : null}
      {hasMenuActions ? (
        <ActionMenu
          ariaLabel={`More actions for ${agent.name}`}
          testId={`agent-actions-menu-${agent.id}`}
        >
          {onTest !== undefined ? (
            <DropdownMenuItem testId={`agent-test-${agent.id}`} onSelect={(): void => { onTest(agent); }}>
              <span>Test</span>
              <FlaskConical aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {onDuplicate !== undefined ? (
            <DropdownMenuItem
              testId={`agent-duplicate-${agent.id}`}
              onSelect={(): void => {
                onDuplicate(agent);
              }}
            >
              <span>Duplicate</span>
              <Copy aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {(onTest !== undefined || onDuplicate !== undefined) &&
          onDelete !== undefined ? (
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
              <span>Delete</span>
              <Trash2 aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
        </ActionMenu>
      ) : null}
    </div>
  ) : null;

  const selectsElement: ReactElement | null =
    cliRuntime !== null ? (
      <div
        className={joinClassNames(
          'flex items-center gap-2',
          isListLayout ? 'w-full lg:w-72' : '',
        )}
      >
        <select
          data-testid={`agent-card-model-select-${agent.id}`}
          aria-label={`Model for ${agent.name}`}
          value={cliRuntime.model}
          disabled={onQuickModelChange === undefined}
          onChange={handleQuickModelSelect}
          className={joinClassNames(QUIET_SELECT_CLASS, 'flex-1')}
        >
          {catalogModels.map((model) => (
            <option key={model.id} value={model.id}>
              {model.label}
            </option>
          ))}
          {!currentModelInCatalog && cliRuntime.model.trim().length > 0 ? (
            <option value={cliRuntime.model}>{cliRuntime.model}</option>
          ) : null}
        </select>

        <select
          data-testid={`agent-card-effort-select-${agent.id}`}
          aria-label={`Effort for ${agent.name}`}
          value={selectedEffortValue ?? ''}
          disabled={onQuickModelChange === undefined || effortDisabled}
          onChange={handleQuickEffortSelect}
          className={joinClassNames(QUIET_SELECT_CLASS, 'w-24 shrink-0')}
        >
          <option value="">Default</option>
          {availableEfforts.map((level) => (
            <option key={level} value={level}>
              {formatEffortLabel(level)}
            </option>
          ))}
        </select>
      </div>
    ) : null;

  return (
    <article
      data-agent-id={agent.id}
      data-compact={compact ? 'true' : 'false'}
      data-view-mode={viewMode}
      data-testid={testId ?? `agent-card-${agent.id}`}
      onDragOver={canDropLibraryItem ? handleLibraryDragOver : undefined}
      onDragLeave={canDropLibraryItem ? handleLibraryDragLeave : undefined}
      onDrop={canDropLibraryItem ? handleLibraryDrop : undefined}
      className={joinClassNames(
        'flex text-card-foreground',
        compact
          ? 'flex-col gap-2 rounded-md bg-muted/50 p-2.5'
          : isListLayout
            ? 'flex-col gap-3 rounded-lg border border-border bg-card px-4 py-3 shadow-card transition-[border-color,box-shadow] hover:border-border-strong lg:flex-row lg:items-center lg:gap-5'
            : 'flex-col gap-3.5 rounded-lg border border-border bg-card p-4 shadow-card transition-[border-color,box-shadow] hover:border-border-strong hover:shadow-raised',
        isLibraryDragOver ? 'border-primary ring-2 ring-primary/25' : '',
        isArchived ? 'opacity-65' : '',
        className,
      )}
    >
      {/* Identity: avatar, name, role, one quiet meta line */}
      <div
        className={joinClassNames(
          'flex min-w-0 items-start gap-3',
          isListLayout ? 'flex-1' : '',
        )}
      >
        {avatarElement}

        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-2">
            {nameElement}
            {isArchived ? (
              <span className="shrink-0 text-[11px] text-muted-foreground">
                Archived
              </span>
            ) : null}
            {trimmedScope.length > 0 ? (
              <span
                data-testid={`agent-scope-${agent.id}`}
                className="shrink-0 text-[11px] text-muted-foreground"
              >
                {trimmedScope}
              </span>
            ) : null}
          </div>

          <p
            title={agent.role}
            className={joinClassNames(
              'text-muted-foreground',
              compact || isListLayout
                ? 'truncate text-[11px] leading-4'
                : 'mt-0.5 line-clamp-2 text-xs leading-relaxed',
            )}
          >
            {agent.role}
          </p>

          <div className="mt-2 flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-[11px] leading-4 text-muted-foreground">
            <span
              data-testid={`agent-runtime-pill-${agent.id}`}
              title={formatRuntimePill(agent.runtime, harnesses)}
              className="inline-flex min-w-0 items-center gap-1"
            >
              <Terminal className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span className="truncate">{runtimeSummary}</span>
            </span>
            {categoryMeta !== null ? (
              <>
                <MetaSeparator />
                <span data-testid={`agent-category-badge-${agent.id}`}>
                  {categoryMeta.displayBadge}
                </span>
              </>
            ) : null}
            {isRawCli ? (
              <>
                <MetaSeparator />
                <span
                  data-testid={`agent-raw-cli-badge-${agent.id}`}
                  title={
                    isDirectClass
                      ? (uiMeta?.harness_class ?? 'Direct CLI harness')
                      : undefined
                  }
                >
                  Raw CLI
                </span>
              </>
            ) : null}
            <span className="ml-1 inline-flex flex-wrap items-center gap-1">
              {capabilityPills.slice(0, MAX_CAPABILITY_PILLS)}
            </span>
          </div>
        </div>

        {!isListLayout ? actionsElement : null}
      </div>

      {/* Plan Quota Windows */}
      {quotaWindows.length > 0 ? (
        <div
          data-testid={`agent-quota-windows-${agent.id}`}
          className={joinClassNames(
            'grid gap-3',
            isListLayout
              ? 'w-full grid-cols-2 lg:w-56 lg:shrink-0'
              : quotaWindows.length > 1
                ? 'grid-cols-2'
                : 'grid-cols-1',
          )}
        >
          {quotaWindows.map((win, idx) => renderQuotaWindow(win, idx))}
        </div>
      ) : null}

      {selectsElement}

      {showLibraryRow ? (
        <div
          data-testid={`agent-library-items-${agent.id}`}
          className="flex flex-wrap items-center gap-1.5"
        >
          {attachedLibraryItems.map((item) => (
            <span
              key={item.id}
              data-testid={`agent-lib-chip-${agent.id}-${item.id}`}
              className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted/70 px-1.5 py-0.5 text-[11px] font-medium text-foreground"
            >
              <span className="max-w-36 truncate">{item.name}</span>
              {onDetachLibraryItem !== undefined ? (
                <button
                  type="button"
                  aria-label={`Detach ${item.name}`}
                  title={`Detach ${item.name}`}
                  data-testid={`agent-lib-detach-${agent.id}-${item.id}`}
                  onClick={(): void => {
                    onDetachLibraryItem(agent, item.id);
                  }}
                  className="inline-flex h-3.5 w-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
                >
                  <X className="h-2.5 w-2.5" aria-hidden="true" />
                </button>
              ) : null}
            </span>
          ))}
          {removedLibraryItems.map((item) => (
            <span
              key={`removed-${item.id}`}
              data-testid={`agent-lib-removed-chip-${agent.id}-${item.id}`}
              className="inline-flex items-center gap-1 rounded-sm border border-border/70 bg-muted/40 px-1.5 py-0.5 text-[11px] text-muted-foreground line-through opacity-75"
            >
              <span className="max-w-36 truncate">{item.name}</span>
              {onRestoreLibraryItem !== undefined ? (
                <button
                  type="button"
                  aria-label={`Restore ${item.name}`}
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
              title={`Attach ${pickedLibraryItem.name}`}
              onClick={(): void => {
                onAttachLibraryItem(agent, pickedLibraryItem.id);
              }}
              className="h-6 px-2 text-[11px]"
            >
              <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>Attach</span>
            </Button>
          ) : null}
        </div>
      ) : null}

      {isListLayout ? actionsElement : null}
    </article>
  );
}
