import { useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import { ASSET_WAYS, agentKindOf, getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentLevelTier,
  AgentPerformanceCardPayload,
  AgentProfile,
  AgentRuntimeConfig,
  AssetWay,
  DefinitionUpdate,
  EffortId,
  FieldProvenance,
  HarnessOverview,
  LibraryItemId,
  LibraryScannedItem,
  OverrideLayer,
  PlanQuotaWindow,
} from '@prometheon/contracts';
import {
  ActionMenu,
  AgentFigureArt,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Icon,
  IdenticonAvatar,
  agentAvatarSrc,
  exportAgentPerformanceCardPicture,
  formatDataFieldsMark,
  formatNumber,
  part,
  useAgentAvatarUrls,
  useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey, UseI18nResult } from '@prometheon/ui';
import {
  findHarnessOverview,
  getAgentCategoryMeta,
  getAgentIconColorMeta,
  getOutputKindBadgeStyle,
  isAgentCliMissing,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';
import { ModelControl } from './ModelControl';
import { PlanWindowsLine } from './PlanMeterRing';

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
  readonly performanceCard?: AgentPerformanceCardPayload | null | undefined;
  readonly boundLayer?: OverrideLayer | undefined;
  readonly modelProvenance?: FieldProvenance | undefined;
  readonly effortProvenance?: FieldProvenance | undefined;
  readonly onResetModelOverride?: (() => void) | undefined;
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
  readonly customCodeStatus?: 'ok' | 'missing' | undefined;
  readonly fileMissing?: boolean | undefined;
  /** A shipped version newer than this agent: one quiet badge and one menu item. */
  readonly updateOffer?: DefinitionUpdate | undefined;
  readonly onInstallUpdate?: ((agent: AgentProfile) => void) | undefined;
  /** Menu items: rename in place, archive or bring back (`archived` is the new state). */
  readonly onRename?: ((agent: AgentProfile) => void) | undefined;
  readonly onArchive?: ((agent: AgentProfile, archived: boolean) => void) | undefined;
}

/** Borderless pill: the helper styles carry a border color we deliberately drop. */
const QUIET_PILL_CLASS =
  'inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-2xs font-medium leading-4 whitespace-nowrap';

const MAX_CAPABILITY_PILLS = 3;

/** A short word on the badge and the way's full name (as the form says it) on hover. */
const ASSET_WAY_LABELS: Readonly<Record<AssetWay, { readonly short: MessageKey; readonly long: MessageKey }>> = {
  template: { short: 'agentCard.way.template.short', long: 'agentCard.way.template.long' },
  code: { short: 'agentCard.way.code.short', long: 'agentCard.way.code.long' },
  picture: { short: 'agentCard.way.picture.short', long: 'agentCard.way.picture.long' },
  tool: { short: 'agentCard.way.tool.short', long: 'agentCard.way.tool.long' },
  by_hand: { short: 'agentCard.way.by_hand.short', long: 'agentCard.way.by_hand.long' },
};

export interface AssetWayBadgesProps {
  readonly runtime: AgentRuntimeConfig;
  readonly testId: string;
  readonly className?: string | undefined;
}

/** One small badge per way an asset worker may use, in the order of `ASSET_WAYS`; nothing for any other agent. */
export function AssetWayBadges(props: AssetWayBadgesProps): ReactElement | null {
  const { runtime, testId, className } = props;
  const chosen = runtime.runtime_kind === 'cli_harness' ? (runtime.asset_worker?.ways ?? []) : [];
  const ways = ASSET_WAYS.filter((way) => chosen.includes(way));
  const { t } = useI18n();
  if (ways.length === 0) {
    return null;
  }
  return (
    <ul
      aria-label={t('agentCard.waysLabel')}
      data-testid={testId}
      className={joinClassNames('flex min-w-0 flex-wrap items-center gap-1', className)}
    >
      {ways.map((way) => (
        <li
          key={way}
          data-testid={`${testId}-${way}`}
          title={t(ASSET_WAY_LABELS[way].long)}
          className={joinClassNames(QUIET_PILL_CLASS, 'bg-status-warning/12 text-status-warning')}
        >
          {t(ASSET_WAY_LABELS[way].short)}
        </li>
      ))}
    </ul>
  );
}

/** An asset worker's card wears the Asset colour on its frame; every other card keeps the plain one. */
function cardFrame(isAssetWorker: boolean): { readonly border: string; readonly hover: string } {
  return isAssetWorker
    ? { border: 'border-status-warning/40', hover: 'hover:border-status-warning/65' }
    : { border: 'border-border', hover: 'hover:border-border-strong' };
}

function formatRuntimePill(
  t: UseI18nResult['t'],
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
        ? t('agentCard.customFramework', { framework })
        : t('agentCard.customProgram');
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
      <div className="flex items-center justify-between gap-2 text-2xs leading-4">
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
            <Icon name="alert-triangle"
              className="h-3 w-3 shrink-0 text-status-error"
              aria-hidden="true"
            />
          ) : null}
        </span>
      </div>
      <div {...part('progress')} className="h-1 w-full overflow-hidden rounded-full bg-secondary">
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

function resolveFigureKind(
  agent: AgentProfile,
  card: AgentPerformanceCardPayload,
): 'cli_harness' | 'custom_program' | 'asset_worker' {
  const kind = agentKindOf(agent.runtime);
  return kind === 'cli_harness' && card.category === 'Artist' ? 'asset_worker' : kind;
}

function formatCardPlanHealth(card: AgentPerformanceCardPayload, t: UseI18nResult['t'], locale: Locale): string {
  if (
    !card.plan_health.reported ||
    card.plan_health.remaining_percent === undefined ||
    card.plan_health.remaining_percent === null
  ) {
    return t('agentCard.notReported');
  }
  const pct = t('agentCard.percentLeft', { pct: formatNumber(Math.round(card.plan_health.remaining_percent), locale) });
  const win = card.plan_health.window_label?.trim();
  return win !== undefined && win.length > 0 ? `${win} · ${pct}` : pct;
}

function formatLevelTierRange(tier: AgentLevelTier): string {
  if (tier.max_runs !== undefined && tier.max_runs !== null) {
    return `${String(tier.min_runs)}–${String(tier.max_runs)}`;
  }
  return `${String(tier.min_runs)}+`;
}

function formatToolsSummary(runtime: AgentRuntimeConfig, t: UseI18nResult['t']): string {
  if (runtime.runtime_kind !== 'cli_harness') {
    return runtime.recognized_framework?.trim() || t('agentCard.customProgram');
  }
  const active: string[] = [];
  if (runtime.tools.read) active.push(t('agentCard.tool.read'));
  if (runtime.tools.edit) active.push(t('agentCard.tool.edit'));
  if (runtime.tools.shell) active.push(t('agentCard.tool.shell'));
  if (runtime.tools.web) active.push(t('agentCard.tool.web'));
  return active.length > 0 ? active.join(', ') : t('agentCard.tool.none');
}

export function AgentCard(props: AgentCardProps): ReactElement {
  const avatarUrls = useAgentAvatarUrls();
  const { locale, t } = useI18n();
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
    performanceCard = null,
    boundLayer = 'agent',
    modelProvenance,
    effortProvenance,
    onResetModelOverride,
    attachedLibraryItems = [],
    removedLibraryItems = [],
    pickedLibraryItem = null,
    onAttachLibraryItem,
    onDetachLibraryItem,
    onRestoreLibraryItem,
    customCodeStatus,
    fileMissing = false,
    updateOffer,
    onInstallUpdate,
    onRename,
    onArchive,
  } = props;
  const installOffer = onInstallUpdate !== undefined ? updateOffer : undefined;
  const updateLabel = installOffer !== undefined
    ? t('agentCard.updateAvailable', { available: String(installOffer.available_version), installed: String(installOffer.installed_version) })
    : '';

  const [isLibraryDragOver, setIsLibraryDragOver] = useState<boolean>(false);
  const [isFlipped, setIsFlipped] = useState<boolean>(false);

  const isListLayout = !compact && viewMode === 'list';
  const showPerformanceCard = !compact && viewMode === 'cards' && performanceCard !== null;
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

  const isAssetWorker = agentKindOf(agent.runtime) === 'asset_worker';
  // While a Library item is dragged over, the drop highlight takes the frame.
  const frame = cardFrame(isAssetWorker && !isLibraryDragOver);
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
    installOffer !== undefined ||
    onRename !== undefined ||
    onArchive !== undefined ||
    onTest !== undefined ||
    onDuplicate !== undefined ||
    onDelete !== undefined;

  const primaryClickHandler = onSelect ?? onEdit;

  // Quick model & effort selector options (non-compact cli_harness only)
  const cliRuntime =
    !compact && agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime
      : null;

  // The model & effort selects already show model and effort, so the meta line
  // only names the harness when they are visible.
  const runtimeSummary =
    cliRuntime !== null
      ? resolveProviderDisplayName(harnesses, cliRuntime.provider)
      : formatRuntimePill(t, agent.runtime, harnesses);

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
  // An uploaded picture (a CAS hash or a stored file) shows through the
  // identicon, which falls back to the agent's own pattern if it fails to load.
  const hasUploadedAvatar =
    (agent.avatar_cas_hash?.trim() ?? '').length > 0 ||
    (uiMeta?.avatar_file?.trim() ?? '').length > 0;
  // Without a given address, the app's own (a card drawn on a flow canvas).
  const shownAvatarUrl = avatarUrl ?? (avatarUrls === null ? undefined : agentAvatarSrc(agent, avatarUrls));
  const resolvedAvatarUrl =
    hasUploadedAvatar && shownAvatarUrl != null && shownAvatarUrl.trim().length > 0
      ? shownAvatarUrl
      : null;

  const avatarElement: ReactElement =
    resolvedAvatarUrl !== null ? (
      <IdenticonAvatar
        seed={agent.id}
        name={agent.name}
        avatarUrl={resolvedAvatarUrl}
        size={compact ? 32 : showPerformanceCard ? 48 : 40}
        testId={`agent-avatar-${agent.id}`}
        className="rounded-lg"
      />
    ) : showPerformanceCard && performanceCard !== null ? (
      <AgentFigureArt
        name={agent.name}
        runtimeKind={resolveFigureKind(agent, performanceCard)}
        size={48}
        testId={`agent-card-figure-${agent.id}`}
        className="shrink-0"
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
        <Icon name="alert-triangle" className="h-3 w-3 shrink-0" aria-hidden="true" />
        <span>{t('agentCard.notInstalled')}</span>
      </Badge>,
    );
  }
  if (agent.runtime.runtime_kind === 'custom_program') {
    const isFileMissing = fileMissing || customCodeStatus === 'missing';
    const needsReview = !agent.runtime.enabled || !agent.runtime.approved_hash;
    const frameworkLabel =
      agent.runtime.recognized_framework !== undefined &&
      agent.runtime.recognized_framework !== null &&
      agent.runtime.recognized_framework.trim().length > 0
        ? agent.runtime.recognized_framework.trim()
        : 'Python';
    if (isFileMissing) {
      capabilityPills.push(
        <Badge
          key="custom-file-missing"
          tone="danger"
          testId={`agent-custom-file-missing-badge-${agent.id}`}
        >
          <span>{t('agentCard.fileMissing')}</span>
        </Badge>,
      );
    } else if (needsReview) {
      capabilityPills.push(
        <Badge
          key="custom-review-required"
          tone="warning"
          testId={`agent-custom-review-badge-${agent.id}`}
        >
          <span>{t('agentCard.reviewRequired')}</span>
        </Badge>,
      );
    }
    capabilityPills.push(
      <Badge
        key="custom-framework"
        tone="accent"
        testId={`agent-custom-framework-badge-${agent.id}`}
      >
        <span>{frameworkLabel}</span>
      </Badge>,
    );
  }
  const dataFieldsMark =
    agent.output_contract.kind === 'data'
      ? formatDataFieldsMark(agent.output_contract.fields)
      : null;
  capabilityPills.push(
    <span key="output" className="inline-flex items-center gap-1">
      <span
        data-testid={`agent-output-badge-${agent.id}`}
        title={
          outputKind === 'Cards'
            ? t('agentCard.cardsOutput')
            : t('agentCard.output', { kind: outputBadge.label })
        }
        className={joinClassNames(QUIET_PILL_CLASS, outputBadge.className)}
      >
        {outputBadge.label}
      </span>
      {dataFieldsMark !== null ? (
        <span
          data-testid={`agent-data-fields-mark-${agent.id}`}
          {...(dataFieldsMark.title !== undefined ? { title: dataFieldsMark.title } : {})}
          className="text-2xs leading-4 tabular-nums text-muted-foreground whitespace-nowrap"
        >
          {dataFieldsMark.label}
        </span>
      ) : null}
    </span>,
  );
  // An asset worker's way badges already say how it makes assets.
  if (canGenerateAssets && !isAssetWorker) {
    capabilityPills.push(
      <span
        key="asset-generation"
        data-testid={`agent-asset-generation-badge-${agent.id}`}
        className={joinClassNames(
          QUIET_PILL_CLASS,
          'bg-status-warning/14 text-status-warning',
        )}
      >
        {t('agentCard.generatesAssets')}
      </span>,
    );
  }
  if (hasShell) {
    capabilityPills.push(
      <span
        key="shell"
        data-testid={`agent-shell-badge-${agent.id}`}
        title={t('agentCard.canRunShell')}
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
        {...part('link')}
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

  const flipButtonElement: ReactElement | null = showPerformanceCard ? (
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
      onClick={(): void => {
        setIsFlipped((prev) => !prev);
      }}
    >
      <Icon name="rotate-cw" className="h-3 w-3 shrink-0" aria-hidden="true" />
      <span>{isFlipped ? t('agentCard.front') : t('agentCard.flip')}</span>
    </Button>
  ) : null;

  const actionsElement: ReactElement | null =
    showActions || flipButtonElement !== null ? (
      <div className="flex shrink-0 items-center gap-0.5">
        {flipButtonElement}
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
            <DropdownMenuItem testId={`agent-install-update-${agent.id}`} onSelect={(): void => { onInstallUpdate(agent); }}>
              <span>{t('agentCard.installUpdate')}</span>
              <Icon name="download" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
          {onRename !== undefined ? (
            <DropdownMenuItem testId={`agent-rename-${agent.id}`} onSelect={(): void => { onRename(agent); }}>{t('retention.rename')}</DropdownMenuItem>
          ) : null}
          {onArchive !== undefined ? (
            <DropdownMenuItem testId={`agent-archive-${agent.id}`} onSelect={(): void => { onArchive(agent, !isArchived); }}>
              {isArchived ? t('retention.unarchive') : t('retention.archive')}
            </DropdownMenuItem>
          ) : null}
          {onTest !== undefined ? (
            <DropdownMenuItem testId={`agent-test-${agent.id}`} onSelect={(): void => { onTest(agent); }}>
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
              <span>{t('retention.delete')}</span>
              <Icon name="trash-2" aria-hidden="true" />
            </DropdownMenuItem>
          ) : null}
        </ActionMenu>
      ) : null}
    </div>
  ) : null;

  const selectsElement: ReactElement | null =
    cliRuntime !== null ? (
      <ModelControl
        boundLayer={boundLayer}
        provider={cliRuntime.provider}
        model={cliRuntime.model}
        effort={cliRuntime.effort ?? null}
        modelProvenance={modelProvenance}
        effortProvenance={effortProvenance}
        harnesses={harnesses}
        disabled={onQuickModelChange === undefined}
        agentLabel={agent.name}
        modelTestId={`agent-card-model-select-${agent.id}`}
        effortTestId={`agent-card-effort-select-${agent.id}`}
        resetTestId={`agent-card-model-reset-${agent.id}`}
        onChange={(next): void => {
          onQuickModelChange?.(agent, next.model ?? '', next.effort);
        }}
        onReset={onResetModelOverride}
        className={isListLayout ? 'w-full lg:w-72' : undefined}
      />
    ) : null;

  const systemPromptPreview =
    agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime.system_prompt.trim()
      : '';
  const mainPromptPreview =
    agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime.main_prompt.trim()
      : agent.runtime.source_path;

  return (
    <article
      {...part('card')}
      data-agent-id={agent.id}
      data-compact={compact ? 'true' : 'false'}
      data-view-mode={viewMode}
      data-flipped={showPerformanceCard && isFlipped ? 'true' : 'false'}
      data-testid={testId ?? `agent-card-${agent.id}`}
      {...(isAssetWorker ? { 'data-agent-kind': 'asset_worker' } : {})}
      onDragOver={canDropLibraryItem ? handleLibraryDragOver : undefined}
      onDragLeave={canDropLibraryItem ? handleLibraryDragLeave : undefined}
      onDrop={canDropLibraryItem ? handleLibraryDrop : undefined}
      className={joinClassNames(
        'flex text-card-foreground',
        compact
          ? 'flex-col gap-2 rounded-md bg-muted/50 p-2.5'
          : isListLayout
            ? `flex-col gap-3 rounded-lg border ${frame.border} bg-card px-4 py-3 shadow-card transition-[border-color,box-shadow] ${frame.hover} lg:flex-row lg:items-center lg:gap-5`
            : `flex-col gap-3.5 rounded-lg border ${frame.border} bg-card p-4 shadow-card transition-[border-color,box-shadow] ${frame.hover} hover:shadow-raised`,
        compact && isAssetWorker ? 'ring-1 ring-inset ring-status-warning/35' : '',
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
            {installOffer !== undefined ? (
              <Badge variant="secondary" className="h-5 shrink-0" title={updateLabel} testId={`agent-update-badge-${agent.id}`}>
                <span aria-hidden="true">{t('agentCard.update')}</span><span className="sr-only tabular-nums">{updateLabel}</span>
              </Badge>
            ) : null}
            {isArchived ? (
              <span className="shrink-0 text-2xs text-muted-foreground">
                {t('project.archivedBadge')}
              </span>
            ) : null}
            {trimmedScope.length > 0 ? (
              <span
                data-testid={`agent-scope-${agent.id}`}
                className="shrink-0 text-2xs text-muted-foreground"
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
                ? 'truncate text-2xs leading-4'
                : 'mt-0.5 line-clamp-2 text-xs leading-relaxed',
            )}
          >
            {agent.role}
          </p>

          <div className="mt-2 flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-2xs leading-4 text-muted-foreground">
            <span
              data-testid={`agent-runtime-pill-${agent.id}`}
              title={formatRuntimePill(t, agent.runtime, harnesses)}
              className="inline-flex min-w-0 items-center gap-1"
            >
              <Icon name="terminal" className="h-3 w-3 shrink-0" aria-hidden="true" />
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
                      ? (uiMeta?.harness_class ?? t('agentCard.directHarness'))
                      : undefined
                  }
                >
                  {t('agentCard.rawCli')}
                </span>
              </>
            ) : null}
            <span className="ml-1 inline-flex flex-wrap items-center gap-1">
              {capabilityPills.slice(0, MAX_CAPABILITY_PILLS)}
              {showPerformanceCard && performanceCard !== null ? (
                <Badge
                  tone="accent"
                  className="tabular-nums"
                  testId={`agent-card-level-${agent.id}`}
                >
                  {t('agentCard.levelTitle', { level: formatNumber(performanceCard.level_info.level, locale), title: performanceCard.level_info.title })}
                </Badge>
              ) : null}
            </span>
          </div>

          <AssetWayBadges
            runtime={agent.runtime}
            testId={`agent-asset-ways-${agent.id}`}
            className="mt-1.5"
          />
        </div>

        {!isListLayout ? actionsElement : null}
      </div>

      {showPerformanceCard && performanceCard !== null && isFlipped ? (
        <div
          {...part('well')}
          data-testid={`agent-card-back-${agent.id}`}
          className="space-y-2.5 rounded-md border border-border bg-muted/45 p-2.5 text-xs"
        >
          <div className="space-y-1.5">
            <div>
              <div className="text-2xs font-medium text-muted-foreground">
                {t('promptSources.systemPrompt')}
              </div>
              <p
                {...part('code')}
                data-testid={`agent-card-system-prompt-${agent.id}`}
                className="mt-0.5 line-clamp-3 rounded-sm bg-card/70 px-2 py-1 font-mono text-2xs text-card-foreground"
              >
                {systemPromptPreview.length > 0 ? systemPromptPreview : t('agentCard.none')}
              </p>
            </div>
            <div>
              <div className="text-2xs font-medium text-muted-foreground">
                {t('promptSources.mainPrompt')}
              </div>
              <p
                {...part('code')}
                data-testid={`agent-card-main-prompt-${agent.id}`}
                className="mt-0.5 line-clamp-3 rounded-sm bg-card/70 px-2 py-1 font-mono text-2xs text-card-foreground"
              >
                {mainPromptPreview.length > 0 ? mainPromptPreview : t('agentCard.none')}
              </p>
            </div>
          </div>

          <div
            data-testid={`agent-card-settings-${agent.id}`}
            className="space-y-1 border-t border-border/70 pt-2 text-2xs"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">{t('agentCard.tools')}</span>
              <span className="font-mono text-card-foreground">
                {formatToolsSummary(agent.runtime, t)}
              </span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">{t('agentCard.context')}</span>
              <span className="font-mono text-card-foreground">
                {uiMeta?.context_mode ?? 'fresh'}
              </span>
            </div>
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">{t('agentCard.fallbackModels')}</span>
              <span className="truncate font-mono text-card-foreground">
                {performanceCard.fallback_models.length > 0
                  ? performanceCard.fallback_models.join(', ')
                  : t('agentCard.none')}
              </span>
            </div>
          </div>

          <div className="space-y-1 border-t border-border/70 pt-2 text-2xs">
            <div className="flex items-center justify-between gap-2">
              <span className="font-medium text-card-foreground">
                {t('agentCard.levelScale')}
              </span>
              <span className="tabular-nums text-muted-foreground">
                {`${String(performanceCard.level_info.completed_real_runs)} real runs`}
              </span>
            </div>
            <ul
              data-testid={`agent-card-scale-tiers-${agent.id}`}
              className="space-y-0.5"
            >
              {performanceCard.level_info.scale_tiers.map((tier) => {
                const isActive = tier.level === performanceCard.level_info.level;
                return (
                  <li
                    key={tier.level}
                    className={joinClassNames(
                      'flex items-center justify-between rounded-sm px-1.5 py-0.5 tabular-nums',
                      isActive
                        ? 'bg-primary/12 font-medium text-foreground'
                        : 'text-muted-foreground',
                    )}
                  >
                    <span>{t('agentCard.levelTier', { level: formatNumber(tier.level, locale), title: tier.title })}</span>
                    <span className="font-mono">
                      {formatLevelTierRange(tier)}
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>

          <div className="flex items-center justify-end gap-1.5 border-t border-border/70 pt-2">
            <Button
              variant="outline"
              size="xs"
              testId={`agent-card-export-picture-${agent.id}`}
              onClick={(): void => {
                void exportAgentPerformanceCardPicture(performanceCard, {
                  format: 'svg',
                  systemPromptPreview,
                  mainPromptPreview,
                });
              }}
            >
              <Icon name="download" className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>{t('agentCard.saveAsPicture')}</span>
            </Button>
            <Button
              variant="ghost"
              size="xs"
              testId={`agent-card-export-png-${agent.id}`}
              onClick={(): void => {
                void exportAgentPerformanceCardPicture(performanceCard, {
                  format: 'png',
                  systemPromptPreview,
                  mainPromptPreview,
                });
              }}
            >
              <span>PNG</span>
            </Button>
          </div>
        </div>
      ) : (
        <>
          {showPerformanceCard && performanceCard !== null ? (
            <div
              data-testid={`agent-card-performance-${agent.id}`}
              className="space-y-2"
            >
              <div {...part('well')} className="space-y-1.5 rounded-md border border-border bg-muted/45 px-2.5 py-2 text-2xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-muted-foreground">{t('agentCard.planHealth')}</span>
                  <span
                    data-testid={`agent-card-plan-health-${agent.id}`}
                    className="font-medium tabular-nums text-card-foreground"
                  >
                    {formatCardPlanHealth(performanceCard, t, locale)}
                  </span>
                </div>
                <div
                  data-testid={`agent-card-metrics-${agent.id}`}
                  className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-border/70 pt-1.5"
                >
                  {performanceCard.record.threshold_met ? (
                    <>
                      {performanceCard.record.success_rate_pct !== undefined &&
                      performanceCard.record.success_rate_pct !== null ? (
                        <span className="font-medium tabular-nums text-card-foreground">
                          {t('agentCard.success', { pct: formatNumber(Math.round(performanceCard.record.success_rate_pct.value), locale), n: formatNumber(performanceCard.record.success_rate_pct.sample_count, locale) })}
                        </span>
                      ) : null}
                      {performanceCard.record.median_duration_ms !== undefined &&
                      performanceCard.record.median_duration_ms !== null ? (
                        <span className="tabular-nums text-muted-foreground">
                          {`${formatNumber(performanceCard.record.median_duration_ms.value / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}s (n=${formatNumber(performanceCard.record.median_duration_ms.sample_count, locale)})`}
                        </span>
                      ) : null}
                      {performanceCard.record.median_total_tokens !== undefined &&
                      performanceCard.record.median_total_tokens !== null ? (
                        <span className="tabular-nums text-muted-foreground">
                          {`${formatNumber(Math.round(performanceCard.record.median_total_tokens.value), locale)} tok (n=${formatNumber(performanceCard.record.median_total_tokens.sample_count, locale)})`}
                        </span>
                      ) : null}
                    </>
                  ) : (
                    <span className="tabular-nums text-muted-foreground">
                      {`${String(performanceCard.record.total_real_runs)}/${String(performanceCard.record.min_runs_threshold)} runs to unlock stats`}
                    </span>
                  )}
                </div>
              </div>

              {performanceCard.moves.length > 0 ? (
                <div
                  data-testid={`agent-card-moves-${agent.id}`}
                  className="flex flex-wrap items-center gap-1"
                >
                  {performanceCard.moves.slice(0, 5).map((move) => (
                    <Badge
                      key={move.id}
                      variant="outline"
                      testId={`agent-card-move-${agent.id}-${move.id}`}
                    >
                      {move.label}
                    </Badge>
                  ))}
                </div>
              ) : null}

              {performanceCard.fallback_models.length > 0 ? (
                <div
                  data-testid={`agent-card-fallbacks-${agent.id}`}
                  className="flex flex-wrap items-center gap-1"
                >
                  <span className="text-2xs text-muted-foreground">
                    Fallbacks
                  </span>
                  {performanceCard.fallback_models.map((fallbackModel) => (
                    <Badge
                      key={fallbackModel}
                      tone="neutral"
                      testId={`agent-card-fallback-${agent.id}-${fallbackModel}`}
                    >
                      {fallbackModel}
                    </Badge>
                  ))}
                </div>
              ) : null}
            </div>
          ) : null}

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
          {cliRuntime !== null ? <PlanWindowsLine harnessId={cliRuntime.provider} testId={`agent-card-plan-${agent.id}`} /> : null}

          {showLibraryRow ? (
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
          ) : null}
        </>
      )}

      {isListLayout ? actionsElement : null}
    </article>
  );
}
