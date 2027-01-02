import { useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import { ASSET_WAYS, agentKindOf } from '@prometheon/contracts';
import type {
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
} from '@prometheon/contracts';
import {
  Badge,
  FlipCard,
  Icon,
  agentAvatarSrc,
  joinClassNames,
  part,
  useAgentAvatarUrls,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import {
  findHarnessOverview,
  getAgentCategoryMeta,
  isAgentCliMissing,
  resolveProviderDisplayName,
} from './agentHelpers';
import { ModelControl } from './ModelControl';
import { PlanWindowsLine } from './PlanMeterRing';
import { AgentCardActions } from './agentCard/AgentCardActions';
import {
  AgentCapabilityPills,
  AgentCardAvatar,
  AgentQuotaWindows,
  QUIET_PILL_CLASS,
  cardFrame,
  formatRuntimePill,
} from './agentCard/AgentCardIdentityParts';
import { AgentLibraryRow } from './agentCard/AgentLibraryRow';
import {
  AgentCardBack,
  AgentPerformanceFront,
} from './agentCard/AgentPerformanceSections';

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

/** A short word on the badge and the way's full name (as the form says it) on hover. */
const ASSET_WAY_LABELS: Readonly<
  Record<AssetWay, { readonly short: MessageKey; readonly long: MessageKey }>
> = {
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

function MetaSeparator(): ReactElement {
  return (
    <span aria-hidden="true" className="text-muted-foreground/60">
      ·
    </span>
  );
}

/** The least height of a turning card (px), on both faces: room on the back for how it runs. */
const AGENT_CARD_TURN_MIN_HEIGHT = 240;

function resolveCardLayoutClass(
  compact: boolean,
  isListLayout: boolean,
  frame: { readonly border: string; readonly hover: string },
): string {
  if (compact) {
    return 'flex-col gap-2 rounded-md bg-muted/50 p-2.5';
  }
  if (isListLayout) {
    return `flex-col gap-3 rounded-lg border ${frame.border} bg-card px-4 py-3 shadow-card transition-[border-color,box-shadow] ${frame.hover} lg:flex-row lg:items-center lg:gap-5`;
  }
  // Less padding at the foot: the turn button's strip is under the content.
  return `h-full flex-col gap-3.5 rounded-lg border ${frame.border} bg-card px-4 pt-4 pb-1 shadow-card transition-[border-color,box-shadow] ${frame.hover} hover:shadow-raised`;
}

export function AgentCard(props: AgentCardProps): ReactElement {
  const avatarUrls = useAgentAvatarUrls();
  const { t } = useI18n();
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

  const [isLibraryDragOver, setIsLibraryDragOver] = useState<boolean>(false);
  // Turned over or not, per card and never saved.
  const [isFlipped, setIsFlipped] = useState<boolean>(false);

  const installOffer = onInstallUpdate !== undefined ? updateOffer : undefined;
  const updateLabel =
    installOffer !== undefined
      ? t('agentCard.updateAvailable', {
          available: String(installOffer.available_version),
          installed: String(installOffer.installed_version),
        })
      : '';

  const isListLayout = !compact && viewMode === 'list';
  // A card in the cards view turns over (decision 8): its back says how it runs.
  const canTurn = !compact && viewMode === 'cards';
  const showPerformanceCard = canTurn && performanceCard !== null;
  const cliMissing = isAgentCliMissing(agent, harnesses);
  const trimmedScope = scopeLabel?.trim() ?? '';
  const uiMeta = agent.ui_meta ?? null;
  const category = uiMeta?.category ?? 'None';
  const categoryMeta = showCategory && category !== 'None' ? getAgentCategoryMeta(category) : null;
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
  const canGenerateAssets = harnessOverview?.descriptor.capabilities.asset_generation ?? false;
  const isRawCli =
    isDirectClass ||
    (agent.runtime.runtime_kind === 'cli_harness' &&
      agent.runtime.system_prompt.trim() === '' &&
      agent.runtime.main_prompt.trim() === '');
  const hasShell = agent.runtime.runtime_kind === 'cli_harness' && agent.runtime.tools.shell;

  const showActions =
    !compact &&
    (onEdit !== undefined ||
      onTest !== undefined ||
      onDuplicate !== undefined ||
      onDelete !== undefined);
  const primaryClickHandler = onSelect ?? onEdit;

  // Quick model & effort selector options (non-compact cli_harness only)
  const cliRuntime = !compact && agent.runtime.runtime_kind === 'cli_harness' ? agent.runtime : null;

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
    (attachedLibraryItems.length > 0 || removedLibraryItems.length > 0 || canAttachPicked);

  // An uploaded picture (a CAS hash or a stored file) shows through the
  // identicon, which falls back to the agent's own pattern if it fails to load.
  const hasUploadedAvatar =
    (agent.avatar_cas_hash?.trim() ?? '').length > 0 ||
    (uiMeta?.avatar_file?.trim() ?? '').length > 0;
  // Without a given address, the app's own (a card drawn on a flow canvas).
  const shownAvatarUrl =
    avatarUrl ?? (avatarUrls === null ? undefined : agentAvatarSrc(agent, avatarUrls));
  const resolvedAvatarUrl =
    hasUploadedAvatar && shownAvatarUrl != null && shownAvatarUrl.trim().length > 0
      ? shownAvatarUrl
      : null;

  function handleLibraryDragOver(event: DragEvent<HTMLElement>): void {
    if (!canDropLibraryItem) return;
    event.preventDefault();
    if (event.dataTransfer !== null) {
      event.dataTransfer.dropEffect = 'copy';
    }
    if (!isLibraryDragOver) setIsLibraryDragOver(true);
  }

  function handleLibraryDragLeave(event: DragEvent<HTMLElement>): void {
    if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) {
      return;
    }
    setIsLibraryDragOver(false);
  }

  function handleLibraryDrop(event: DragEvent<HTMLElement>): void {
    if (!canDropLibraryItem || onAttachLibraryItem === undefined) return;
    event.preventDefault();
    setIsLibraryDragOver(false);
    const dt = event.dataTransfer;
    if (dt === null) return;
    const customId = dt.getData('application/x-prometheon-library-item-id').trim();
    const fallbackId = dt.getData('text/plain').trim();
    const itemId = customId.length > 0 ? customId : fallbackId;
    if (itemId.length > 0) {
      onAttachLibraryItem(agent, itemId);
    }
  }

  const actionsElement = (
    <AgentCardActions
      agent={agent}
      isArchived={isArchived}
      showActions={showActions}
      installOffer={installOffer}
      onInstallUpdate={onInstallUpdate}
      onEdit={onEdit}
      onRename={onRename}
      onArchive={onArchive}
      onTest={onTest}
      onDuplicate={onDuplicate}
      onDelete={onDelete}
    />
  );

  const headingClassName = joinClassNames(
    'truncate font-semibold tracking-tight text-card-foreground',
    primaryClickHandler !== undefined ? 'transition-colors hover:text-primary' : '',
    compact ? 'text-xs leading-4' : 'text-sm leading-5',
  );

  const surfaceClass = joinClassNames(
    'flex text-card-foreground',
    resolveCardLayoutClass(compact, isListLayout, frame),
    compact && isAssetWorker ? 'ring-1 ring-inset ring-status-warning/35' : '',
    isLibraryDragOver ? 'border-primary ring-2 ring-primary/25' : '',
    isArchived ? 'opacity-65' : '',
  );

  const content = (
    <>
      {/* Identity: avatar, name, role, one quiet meta line */}
      <div className={joinClassNames('flex min-w-0 items-start gap-3', isListLayout ? 'flex-1' : '')}>
        <AgentCardAvatar
          agent={agent}
          resolvedAvatarUrl={resolvedAvatarUrl}
          compact={compact}
          showPerformanceCard={showPerformanceCard}
          performanceCard={performanceCard}
        />

        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-2">
            {primaryClickHandler !== undefined ? (
              <button
                {...part('link')}
                type="button"
                onClick={(): void => {
                  primaryClickHandler(agent);
                }}
                className="min-w-0 cursor-pointer text-left focus-visible:underline focus-visible:outline-none"
              >
                <h3 title={agent.name} className={headingClassName}>
                  {agent.name}
                </h3>
              </button>
            ) : (
              <h3 title={agent.name} className={headingClassName}>
                {agent.name}
              </h3>
            )}
            {installOffer !== undefined ? (
              <Badge
                variant="secondary"
                className="h-5 shrink-0"
                title={updateLabel}
                testId={`agent-update-badge-${agent.id}`}
              >
                <span aria-hidden="true">{t('agentCard.update')}</span>
                <span className="sr-only tabular-nums">{updateLabel}</span>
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
            <AgentCapabilityPills
              agent={agent}
              cliMissing={cliMissing}
              fileMissing={fileMissing}
              customCodeStatus={customCodeStatus}
              canGenerateAssets={canGenerateAssets}
              isAssetWorker={isAssetWorker}
              hasShell={hasShell}
              showPerformanceCard={showPerformanceCard}
              performanceCard={performanceCard}
            />
          </div>

          <AssetWayBadges
            runtime={agent.runtime}
            testId={`agent-asset-ways-${agent.id}`}
            className="mt-1.5"
          />
        </div>

        {!isListLayout ? actionsElement : null}
      </div>

      {showPerformanceCard && performanceCard !== null ? (
        <AgentPerformanceFront agentId={agent.id} performanceCard={performanceCard} />
      ) : null}

      <AgentQuotaWindows
        agentId={agent.id}
        quotaWindows={quotaWindows}
        isListLayout={isListLayout}
      />

      {cliRuntime !== null ? (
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
      ) : null}

      {cliRuntime !== null ? (
        <PlanWindowsLine
          harnessId={cliRuntime.provider}
          testId={`agent-card-plan-${agent.id}`}
        />
      ) : null}

      {showLibraryRow ? (
        <AgentLibraryRow
          agent={agent}
          attachedLibraryItems={attachedLibraryItems}
          removedLibraryItems={removedLibraryItems}
          pickedLibraryItem={pickedLibraryItem}
          canAttachPicked={canAttachPicked}
          onAttachLibraryItem={onAttachLibraryItem}
          onDetachLibraryItem={onDetachLibraryItem}
          onRestoreLibraryItem={onRestoreLibraryItem}
        />
      ) : null}

      {isListLayout ? actionsElement : null}
    </>
  );

  const articleAttributes = {
    'data-agent-id': agent.id,
    'data-compact': compact ? 'true' : 'false',
    'data-view-mode': viewMode,
    'data-flipped': canTurn && isFlipped ? 'true' : 'false',
    'data-testid': testId ?? `agent-card-${agent.id}`,
    ...(isAssetWorker ? { 'data-agent-kind': 'asset_worker' } : {}),
  };
  const dropHandlers = {
    onDragOver: canDropLibraryItem ? handleLibraryDragOver : undefined,
    onDragLeave: canDropLibraryItem ? handleLibraryDragLeave : undefined,
    onDrop: canDropLibraryItem ? handleLibraryDrop : undefined,
  };

  if (!canTurn) {
    return (
      <article {...part('card')} {...articleAttributes} {...dropHandlers} className={joinClassNames(surfaceClass, className)}>
        {content}
      </article>
    );
  }
  // The whole card turns over on its button (`FlipCard`): both faces wear the card's surface and
  // the back takes the front's height, so the grid around it never moves.
  return (
    <article {...articleAttributes} {...dropHandlers} className={joinClassNames('h-full', className)}>
      <FlipCard
        turned={isFlipped}
        onTurnedChange={setIsFlipped}
        label={agent.name}
        className="h-full"
        faceClassName={surfaceClass}
        faceAttributes={{ ...part('card') }}
        minHeight={AGENT_CARD_TURN_MIN_HEIGHT}
        testId={`agent-card-flip-${agent.id}`}
        front={content}
        renderBack={() => <AgentCardBack agent={agent} harnesses={harnesses} performanceCard={performanceCard} />}
      />
    </article>
  );
}
