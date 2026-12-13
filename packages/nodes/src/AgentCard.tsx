import type { ChangeEvent, ReactElement } from 'react';
import {
  ALL_EFFORT_LEVELS,
  getOutputContractKind,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  AgentRuntimeConfig,
  DetectedProvider,
  EffortLevel,
  PlanQuotaWindow,
} from '@prometheon/contracts';
import { Badge, Button, IdenticonAvatar } from '@prometheon/ui';
import {
  Copy,
  Pencil,
  Terminal,
  Trash2,
  TriangleAlert,
} from 'lucide-react';
import {
  getAgentCategoryMeta,
  getAgentIconColorMeta,
  getCatalogModelsForProvider,
  getOutputKindBadgeStyle,
  getSupportedEffortsForModel,
  isAgentCliMissing,
  parseEffortLevel,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';

export interface AgentCardProps {
  readonly agent: AgentProfile;
  readonly providers: readonly DetectedProvider[];
  readonly compact?: boolean | undefined;
  readonly viewMode?: 'cards' | 'list' | undefined;
  readonly scopeLabel?: string | undefined;
  readonly onSelect?: ((agent: AgentProfile) => void) | undefined;
  readonly onEdit?: ((agent: AgentProfile) => void) | undefined;
  readonly onDuplicate?: ((agent: AgentProfile) => void) | undefined;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly onQuickModelChange?:
    | ((
        agent: AgentProfile,
        nextModel: string,
        nextEffort: EffortLevel | null,
      ) => void)
    | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

function formatRuntimePill(
  runtime: AgentRuntimeConfig,
  providers: readonly DetectedProvider[],
): string {
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      const providerName = resolveProviderDisplayName(
        providers,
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
        <span className="truncate text-zinc-400">{window.label}</span>
        <span
          className={joinClassNames(
            'inline-flex shrink-0 items-center gap-1 font-mono tabular-nums',
            isCritical ? 'font-medium text-rose-400' : 'text-zinc-400',
          )}
        >
          {trimmedReset.length > 0 && clampedPercent === 0 ? (
            <span className="font-sans text-zinc-500">{trimmedReset}</span>
          ) : null}
          <span>{`${String(roundedPercent)}%`}</span>
          {isCritical ? (
            <TriangleAlert
              className="h-3 w-3 shrink-0 text-rose-400"
              aria-hidden="true"
            />
          ) : null}
        </span>
      </div>
      <div className="h-1 w-full overflow-hidden rounded-full bg-zinc-800">
        <div
          style={{ width: `${String(clampedPercent)}%` }}
          className={joinClassNames(
            'h-full rounded-full transition-all',
            isCritical ? 'bg-rose-500' : 'bg-zinc-500',
          )}
        />
      </div>
    </div>
  );
}

export function AgentCard(props: AgentCardProps): ReactElement {
  const {
    agent,
    providers,
    compact = false,
    viewMode = 'cards',
    scopeLabel,
    onSelect,
    onEdit,
    onDuplicate,
    onDelete,
    onQuickModelChange,
    className,
    testId,
  } = props;

  const isListLayout = !compact && viewMode === 'list';
  const outputKind = getOutputContractKind(agent.output_contract);
  const outputBadge = getOutputKindBadgeStyle(outputKind);
  const runtimeSummary = formatRuntimePill(agent.runtime, providers);
  const cliMissing = isAgentCliMissing(agent, providers);
  const trimmedScope = scopeLabel?.trim() ?? '';
  const uiMeta = agent.ui_meta ?? null;
  const category = uiMeta?.category ?? 'None';
  const categoryMeta =
    category !== 'None' ? getAgentCategoryMeta(category) : null;
  const isArchived = uiMeta?.archived ?? false;
  const quotaWindows = !compact ? (uiMeta?.quota_windows ?? []) : [];

  const isDirectClass = uiMeta?.backing_kind === 'CliHarnessClass';
  const hasNanoBanana =
    uiMeta?.capabilities?.includes('nano-banana') ?? false;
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
      onDuplicate !== undefined ||
      onDelete !== undefined);

  const primaryClickHandler = onSelect ?? onEdit;

  const avatarElement: ReactElement =
    iconGlyph.length > 0 ? (
      <div
        data-seed={agent.id}
        data-testid={`agent-avatar-${agent.id}`}
        aria-label={agent.name}
        className={joinClassNames(
          'flex shrink-0 items-center justify-center rounded-xl border font-mono font-semibold select-none',
          compact ? 'h-8 w-8 text-xs' : 'h-10 w-10 text-sm',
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

  // Quick model & effort selector options (non-compact cli_harness only)
  const cliRuntime =
    !compact && agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime
      : null;
  const catalogModels =
    cliRuntime !== null
      ? getCatalogModelsForProvider(providers, cliRuntime.provider)
      : [];
  const currentModelInCatalog =
    cliRuntime !== null &&
    catalogModels.some((item) => item.id === cliRuntime.model);
  const supportedEfforts =
    cliRuntime !== null
      ? getSupportedEffortsForModel(
          providers,
          cliRuntime.provider,
          cliRuntime.model,
        )
      : null;
  const effortDisabled =
    supportedEfforts !== null && supportedEfforts.length === 0;
  const availableEfforts: readonly EffortLevel[] =
    supportedEfforts !== null ? supportedEfforts : ALL_EFFORT_LEVELS;

  function handleQuickModelSelect(
    event: ChangeEvent<HTMLSelectElement>,
  ): void {
    if (cliRuntime === null || onQuickModelChange === undefined) {
      return;
    }
    const nextModel = event.currentTarget.value;
    const nextSupported = getSupportedEffortsForModel(
      providers,
      cliRuntime.provider,
      nextModel,
    );
    let nextEffort: EffortLevel | null = cliRuntime.effort ?? null;
    if (
      nextSupported !== null &&
      (nextSupported.length === 0 ||
        (nextEffort !== null && !nextSupported.includes(nextEffort)))
    ) {
      nextEffort = null;
    }
    onQuickModelChange(agent, nextModel, nextEffort);
  }

  function handleQuickEffortSelect(
    event: ChangeEvent<HTMLSelectElement>,
  ): void {
    if (cliRuntime === null || onQuickModelChange === undefined) {
      return;
    }
    const nextEffort = parseEffortLevel(event.currentTarget.value);
    onQuickModelChange(agent, cliRuntime.model, nextEffort);
  }

  return (
    <article
      data-agent-id={agent.id}
      data-compact={compact ? 'true' : 'false'}
      data-view-mode={viewMode}
      data-testid={testId ?? `agent-card-${agent.id}`}
      className={joinClassNames(
        'flex border transition-colors',
        compact
          ? 'flex-col gap-2 rounded-xl bg-[#0e0e11] p-2.5'
          : isListLayout
            ? 'flex-col gap-3 rounded-xl bg-[#121215] px-4 py-3 hover:border-zinc-700 lg:flex-row lg:items-center lg:justify-between'
            : 'flex-col gap-3 rounded-2xl bg-[#121215] p-4 hover:border-zinc-700',
        cliMissing ? 'border-amber-500/45' : 'border-zinc-800/90',
        isArchived ? 'opacity-65' : '',
        className,
      )}
    >
      {/* Header + Description + Tag Pills */}
      <div
        className={joinClassNames(
          'flex min-w-0 flex-col gap-2.5',
          isListLayout ? 'flex-1' : '',
        )}
      >
        <div className="flex items-start gap-3">
          {avatarElement}

          <div className="min-w-0 flex-1">
            <div className="flex items-start justify-between gap-2">
              {primaryClickHandler !== undefined ? (
                <button
                  type="button"
                  onClick={(): void => {
                    primaryClickHandler(agent);
                  }}
                  className="min-w-0 text-left focus-visible:outline-none focus-visible:underline"
                >
                  <h3
                    title={agent.name}
                    className={joinClassNames(
                      'truncate font-semibold tracking-tight text-zinc-100 hover:text-white',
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
                    'truncate font-semibold tracking-tight text-zinc-100',
                    compact ? 'text-xs leading-4' : 'text-sm leading-5',
                  )}
                >
                  {agent.name}
                </h3>
              )}

              <div className="flex shrink-0 items-center gap-1.5">
                {categoryMeta !== null ? (
                  <span
                    data-testid={`agent-category-badge-${agent.id}`}
                    className={joinClassNames(
                      'inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
                      categoryMeta.badgeClassName,
                    )}
                  >
                    {categoryMeta.displayBadge}
                  </span>
                ) : null}

                {isArchived ? (
                  <Badge tone="neutral" className="shrink-0">
                    Archived
                  </Badge>
                ) : null}

                {trimmedScope.length > 0 ? (
                  <Badge
                    tone="neutral"
                    testId={`agent-scope-${agent.id}`}
                    className="shrink-0"
                  >
                    {trimmedScope}
                  </Badge>
                ) : null}
              </div>
            </div>

            <p
              title={agent.role}
              className={joinClassNames(
                'mt-0.5 text-zinc-400',
                compact || isListLayout
                  ? 'truncate text-[11px] leading-4'
                  : 'line-clamp-2 text-xs leading-relaxed',
              )}
            >
              {agent.role}
            </p>
          </div>
        </div>

        {/* Tag Pills Row */}
        <div className="flex flex-wrap items-center gap-1.5">
          <span
            data-testid={`agent-runtime-pill-${agent.id}`}
            title={runtimeSummary}
            className="inline-flex max-w-full items-center gap-1.5 rounded-full border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 font-mono text-[11px] leading-4 text-zinc-300"
          >
            <Terminal
              className="h-3 w-3 shrink-0 text-zinc-500"
              aria-hidden="true"
            />
            <span className="truncate">{runtimeSummary}</span>
          </span>

          {isRawCli ? (
            <span
              data-testid={`agent-raw-cli-badge-${agent.id}`}
              className="inline-flex items-center rounded-full border border-sky-500/35 bg-sky-500/10 px-2 py-0.5 text-[11px] font-medium leading-4 text-sky-300 whitespace-nowrap"
            >
              {'>_ Raw CLI'}
            </span>
          ) : null}

          {isDirectClass ? (
            <span
              data-testid={`agent-backing-class-badge-${agent.id}`}
              title={uiMeta?.harness_class ?? 'Direct CLI Harness Class'}
              className="inline-flex items-center rounded-full border border-zinc-700 bg-zinc-900/90 px-2 py-0.5 font-mono text-[11px] font-medium leading-4 text-zinc-300 whitespace-nowrap"
            >
              Class
            </span>
          ) : null}

          {hasNanoBanana ? (
            <span
              data-testid={`agent-nano-banana-badge-${agent.id}`}
              className="inline-flex items-center rounded-full border border-amber-500/30 bg-amber-500/10 px-2 py-0.5 text-[11px] font-medium leading-4 text-amber-300 whitespace-nowrap"
            >
              Nano Banana
            </span>
          ) : null}

          <span
            data-testid={`agent-output-badge-${agent.id}`}
            title={
              outputKind === 'Cards'
                ? 'Kanban board cards output placeholder'
                : undefined
            }
            className={joinClassNames(
              'inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
              outputBadge.className,
            )}
          >
            {outputKind === 'Cards'
              ? `${outputBadge.label} · Placeholder`
              : outputBadge.label}
          </span>

          {hasShell ? (
            <span
              data-testid={`agent-shell-badge-${agent.id}`}
              className="inline-flex items-center gap-1 rounded-full border border-amber-500/40 bg-amber-500/10 px-2 py-0.5 text-[11px] font-medium leading-4 text-amber-300 whitespace-nowrap"
            >
              <TriangleAlert className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>shell</span>
            </span>
          ) : null}

          {cliMissing ? (
            <Badge tone="warning" testId="cli-missing-badge">
              <TriangleAlert
                className="h-3 w-3 shrink-0"
                aria-hidden="true"
              />
              <span>CLI Missing</span>
            </Badge>
          ) : null}
        </div>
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

      {/* Inline Model & Effort Dropdowns + Action Buttons */}
      {cliRuntime !== null || showActions ? (
        <div
          className={joinClassNames(
            'flex flex-col gap-2.5',
            isListLayout ? 'lg:shrink-0 lg:items-end' : '',
          )}
        >
          {cliRuntime !== null ? (
            <div className="flex items-center gap-2">
              <select
                data-testid={`agent-card-model-select-${agent.id}`}
                aria-label={`Model for ${agent.name}`}
                value={cliRuntime.model}
                disabled={onQuickModelChange === undefined}
                onChange={handleQuickModelSelect}
                className="h-8 min-w-0 flex-1 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 text-xs text-zinc-200 transition-colors hover:border-zinc-700 focus:border-zinc-600 focus:outline-none disabled:cursor-default disabled:opacity-80"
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
                value={cliRuntime.effort ?? ''}
                disabled={onQuickModelChange === undefined || effortDisabled}
                onChange={handleQuickEffortSelect}
                className="h-8 w-28 shrink-0 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 text-xs text-zinc-200 transition-colors hover:border-zinc-700 focus:border-zinc-600 focus:outline-none disabled:cursor-default disabled:opacity-60"
              >
                <option value="">Default</option>
                {availableEfforts.map((level) => (
                  <option key={level} value={level}>
                    {level}
                  </option>
                ))}
              </select>
            </div>
          ) : null}

          {showActions ? (
            <div
              className={joinClassNames(
                'flex flex-wrap items-center justify-end gap-1.5',
                !isListLayout ? 'border-t border-zinc-800/80 pt-2.5' : '',
              )}
            >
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

              {onDuplicate !== undefined ? (
                <Button
                  variant="ghost"
                  size="sm"
                  ariaLabel={`Duplicate ${agent.name}`}
                  title={`Duplicate ${agent.name}`}
                  testId={`agent-duplicate-${agent.id}`}
                  onClick={(): void => {
                    onDuplicate(agent);
                  }}
                >
                  <Copy className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span>Duplicate</span>
                </Button>
              ) : null}

              {onDelete !== undefined ? (
                <Button
                  variant="danger"
                  size="sm"
                  ariaLabel={`Delete ${agent.name}`}
                  title={`Delete ${agent.name}`}
                  testId={`agent-delete-${agent.id}`}
                  onClick={(): void => {
                    onDelete(agent);
                  }}
                >
                  <Trash2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span>Delete</span>
                </Button>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </article>
  );
}
