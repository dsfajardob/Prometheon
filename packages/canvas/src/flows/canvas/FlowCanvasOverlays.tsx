import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  NodeId,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Icon,
  Kbd,
  Popover,
  PopoverContent,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import type { FlowCanvasHeatMode } from '../flowCanvasTypes';
import type { GraphSkin } from '../graphSkin';
import {
  HUD_BUTTON_CLASS,
  HUD_ICON_BUTTON_CLASS,
  HUD_SEGMENT_ACTIVE_CLASS,
  HUD_SEGMENT_CLASS,
  QUICK_ADD_NODE_OPTIONS,
  isFlowCanvasHeatMode,
  num,
} from './flowCanvasConstants';
import type { QuickAddItem, QuickAddState } from './flowCanvasConstants';

export interface PendingLastInstanceDelete {
  readonly nodeId: NodeId;
  readonly label: string;
  readonly isMultiTurn: boolean;
}

export interface FlowCanvasHudProps {
  readonly isLiveMode: boolean;
  readonly graphSkin: GraphSkin;
  readonly isQuickAddOpen: boolean;
  readonly onToggleQuickAdd: () => void;
  readonly activeFlowCheckLabel: string | null;
  readonly onClearFlowCheck: () => void;
  readonly graphValidationErrorCount: number;
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly hasOverlap: boolean;
  readonly canUndo: boolean;
  readonly onUndo: () => void;
  readonly canRedo: boolean;
  readonly onRedo: () => void;
  readonly onTidyLayout: () => void;
  readonly onFitView: () => void;
  readonly zoomPercent: number;
  readonly onZoomReset: () => void;
  readonly edgeMode: EdgeKind;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly onChangeEdgeMode?: ((mode: EdgeKind) => void) | undefined;
  readonly onChangeEdgeInteraction?:
    | ((interaction: EdgeInteraction) => void)
    | undefined;
  readonly isViewMenuOpen: boolean;
  readonly onViewMenuOpenChange: (open: boolean) => void;
  readonly heatMode: FlowCanvasHeatMode;
  readonly onChangeHeatMode: (mode: FlowCanvasHeatMode) => void;
  readonly hideTalkLines: boolean;
  readonly onToggleHideTalkLines?: (() => void) | undefined;
  readonly viewMode: 'graph' | 'list';
  readonly onChangeViewMode?: ((mode: 'graph' | 'list') => void) | undefined;
}

export function FlowCanvasHud(props: FlowCanvasHudProps): ReactElement {
  const {
    isLiveMode,
    graphSkin,
    isQuickAddOpen,
    onToggleQuickAdd,
    activeFlowCheckLabel,
    onClearFlowCheck,
    graphValidationErrorCount,
    nodeCount,
    edgeCount,
    hasOverlap,
    canUndo,
    onUndo,
    canRedo,
    onRedo,
    onTidyLayout,
    onFitView,
    zoomPercent,
    onZoomReset,
    edgeMode,
    edgeInteraction,
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    isViewMenuOpen,
    onViewMenuOpenChange,
    heatMode,
    onChangeHeatMode,
    hideTalkLines,
    onToggleHideTalkLines,
    viewMode,
    onChangeViewMode,
  } = props;
  const { t } = useI18n();

  const hudPositionClass =
    graphSkin.toolbar.position === 'bottom' ? 'bottom-3' : 'top-3';
  const hudAlignClass =
    graphSkin.toolbar.align === 'start'
      ? 'justify-start'
      : graphSkin.toolbar.align === 'end'
        ? 'justify-end'
        : 'justify-center';
  const useCustomHudLayout = !graphSkin.isBuiltin;

  const quickAddChrome = (
    <div className="pointer-events-auto flex items-center gap-1.5">
      {!isLiveMode ? (
        <button
          type="button"
          {...part('button', { variant: 'secondary', size: 'sm' })}
          data-testid="flow-canvas-quick-add-trigger"
          title={t('flowCanvas.quickAddTitle')}
          aria-expanded={isQuickAddOpen}
          onClick={onToggleQuickAdd}
          className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-xl border border-border bg-popover/90 px-2.5 text-xs font-medium text-popover-foreground shadow-pop backdrop-blur-md transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <Icon
            name="plus"
            className="h-3.5 w-3.5 text-primary"
            aria-hidden="true"
          />
          <span className="@max-4xl/canvas:sr-only">
            {t('flowCanvas.quickAdd')}
          </span>
          <Kbd>/</Kbd>
        </button>
      ) : null}

      {activeFlowCheckLabel !== null ? (
        <div
          data-testid="flow-canvas-check-chip"
          className="inline-flex h-8 items-center gap-1.5 rounded-xl bg-status-success/14 pr-1 pl-2.5 text-2xs font-medium text-status-success backdrop-blur-md"
        >
          <span>{activeFlowCheckLabel}</span>
          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            aria-label={t('flowCanvas.clearFocus')}
            onClick={onClearFlowCheck}
            className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-md text-status-success hover:bg-status-success/20"
          >
            <Icon name="x" className="h-3 w-3" aria-hidden="true" />
          </button>
        </div>
      ) : null}
    </div>
  );

  const hudChrome = (
    <div
      {...part('hud')}
      data-testid="flow-canvas-hud"
      data-hud-position={graphSkin.toolbar.position}
      data-hud-align={graphSkin.toolbar.align}
      className="pointer-events-auto flex flex-wrap items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 text-popover-foreground shadow-pop backdrop-blur-md"
    >
      <span
        className="inline-flex h-6 items-center gap-1.5 px-1.5 text-2xs"
        title={
          graphValidationErrorCount === 0
            ? t('flowCanvas.validTitle')
            : t('flowCanvas.errorsTitle')
        }
      >
        <span
          aria-hidden="true"
          className={
            graphValidationErrorCount > 0
              ? 'size-1.5 rounded-full bg-status-error'
              : 'size-1.5 rounded-full bg-status-success'
          }
        />
        <span
          data-testid="toolbar-validation-status"
          className={
            graphValidationErrorCount > 0
              ? 'font-medium text-status-error'
              : 'font-medium text-foreground'
          }
        >
          {graphValidationErrorCount === 0
            ? t('flowGraph.toolbar.valid')
            : t(
                graphValidationErrorCount === 1
                  ? 'flowCanvas.errors.one'
                  : 'flowCanvas.errors.other',
                { n: num(graphValidationErrorCount) },
              )}
        </span>
        <span
          data-testid="toolbar-graph-counts"
          className="tabular-nums text-muted-foreground @max-4xl/canvas:hidden"
        >
          {`${t(nodeCount === 1 ? 'flowCanvas.nodes.one' : 'flowCanvas.nodes.other', { n: num(nodeCount) })} · ${t(edgeCount === 1 ? 'flowGraph.toolbar.edges.one' : 'flowGraph.toolbar.edges.other', { count: num(edgeCount) })}`}
        </span>
      </span>

      <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />

      {!isLiveMode && hasOverlap ? (
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'xs' })}
          data-testid="flow-canvas-fix-overlap"
          onClick={onTidyLayout}
          className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-status-warning/14 px-2 text-2xs font-medium text-status-warning transition-colors hover:bg-status-warning/24"
        >
          <Icon name="alert-triangle" className="h-3 w-3" aria-hidden="true" />
          <span>{t('flowCanvas.overlapTidy')}</span>
        </button>
      ) : null}

      {!isLiveMode ? (
        <>
          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            data-testid="flow-canvas-undo"
            disabled={!canUndo}
            aria-label={t('flowGraph.toolbar.undo')}
            title={canUndo ? t('flowCanvas.undoTitle') : t('flowCanvas.nothingToUndo')}
            onClick={onUndo}
            className={HUD_ICON_BUTTON_CLASS}
          >
            <Icon name="undo-2" className="h-3.5 w-3.5" aria-hidden="true" />
          </button>

          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            data-testid="flow-canvas-redo"
            disabled={!canRedo}
            aria-label={t('flowGraph.toolbar.redo')}
            title={canRedo ? t('flowGraph.toolbar.redoTitle') : t('flowCanvas.nothingToRedo')}
            onClick={onRedo}
            className={HUD_ICON_BUTTON_CLASS}
          >
            <Icon name="redo-2" className="h-3.5 w-3.5" aria-hidden="true" />
          </button>

          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'xs' })}
            data-testid="flow-canvas-auto-layout"
            title={t('flowCanvas.tidyTitle')}
            onClick={onTidyLayout}
            className={HUD_BUTTON_CLASS}
          >
            <Icon name="sparkles" className="h-3 w-3" aria-hidden="true" />
            <span className="@max-4xl/canvas:sr-only">
              {t('flowCanvas.tidy')}
            </span>
          </button>
        </>
      ) : null}

      <button
        type="button"
        {...part('button', { variant: 'ghost', size: 'xs' })}
        data-testid="flow-canvas-fit-view"
        title={t('flowGraph.toolbar.fitTitle')}
        onClick={onFitView}
        className={HUD_BUTTON_CLASS}
      >
        <Icon name="maximize-2" className="h-3 w-3" aria-hidden="true" />
        <span className="@max-4xl/canvas:sr-only">
          {t('flowGraph.toolbar.fit')}
        </span>
      </button>

      <button
        type="button"
        {...part('button', { variant: 'ghost', size: 'xs' })}
        data-testid="flow-canvas-zoom-reset"
        title={t('flowCanvas.resetZoom')}
        onClick={onZoomReset}
        className="inline-flex h-6 min-w-11 cursor-pointer items-center justify-center rounded-md px-1.5 text-2xs font-medium tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
      >
        {`${String(zoomPercent)}%`}
      </button>

      {!isLiveMode && onChangeEdgeMode !== undefined ? (
        <>
          <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />
          <div
            role="group"
            {...part('toggle-group', { size: 'xs' })}
            aria-label={t('flowGraph.toolbar.edgeMode')}
            title={t('flowCanvas.drawAs')}
            className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
          >
            <button
              type="button"
              {...part('toggle-item', {
                size: 'xs',
                state: {
                  pressed:
                    edgeMode === 'Forward' &&
                    (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff',
                },
              })}
              aria-pressed={
                edgeMode === 'Forward' &&
                (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff'
              }
              data-testid="edge-mode-forward"
              title={t('flowCanvas.drawOutput')}
              onClick={(): void => {
                onChangeEdgeMode('Forward');
                onChangeEdgeInteraction?.('OutputHandoff');
              }}
              className={
                edgeMode === 'Forward' &&
                (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff'
                  ? HUD_SEGMENT_ACTIVE_CLASS
                  : HUD_SEGMENT_CLASS
              }
            >
              <Icon name="arrow-right" className="h-3 w-3" aria-hidden="true" />
              <span className="@max-4xl/canvas:sr-only">
                {t('flowCanvas.output')}
              </span>
            </button>
            <button
              type="button"
              {...part('toggle-item', {
                size: 'xs',
                state: {
                  pressed:
                    edgeMode === 'Forward' &&
                    edgeInteraction === 'Conversation',
                },
              })}
              aria-pressed={
                edgeMode === 'Forward' && edgeInteraction === 'Conversation'
              }
              data-testid="edge-mode-conversation"
              title={t('flowCanvas.drawTalk')}
              onClick={(): void => {
                onChangeEdgeMode('Forward');
                onChangeEdgeInteraction?.('Conversation');
              }}
              className={
                edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                  ? HUD_SEGMENT_ACTIVE_CLASS
                  : HUD_SEGMENT_CLASS
              }
            >
              <Icon
                name="message-square"
                className={
                  edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                    ? 'h-3 w-3 text-status-accent'
                    : 'h-3 w-3'
                }
                aria-hidden="true"
              />
              <span className="@max-4xl/canvas:sr-only">
                {t('glossary.talk-line.label')}
              </span>
            </button>
            <button
              type="button"
              {...part('toggle-item', {
                size: 'xs',
                state: { pressed: edgeMode === 'LoopBack' },
              })}
              aria-pressed={edgeMode === 'LoopBack'}
              data-testid="edge-mode-loopback"
              title={t('flowCanvas.drawLoop')}
              onClick={(): void => {
                onChangeEdgeMode('LoopBack');
              }}
              className={
                edgeMode === 'LoopBack'
                  ? HUD_SEGMENT_ACTIVE_CLASS
                  : HUD_SEGMENT_CLASS
              }
            >
              <Icon
                name="repeat"
                className={
                  edgeMode === 'LoopBack'
                    ? 'h-3 w-3 text-status-warning'
                    : 'h-3 w-3'
                }
                aria-hidden="true"
              />
              <span className="@max-4xl/canvas:sr-only">
                {t('flowCanvas.loopBack')}
              </span>
            </button>
          </div>
        </>
      ) : null}

      <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />

      <Popover open={isViewMenuOpen} onOpenChange={onViewMenuOpenChange}>
        <button
          type="button"
          {...part('button', {
            variant: 'ghost',
            size: 'xs',
            state: { open: isViewMenuOpen },
          })}
          data-testid="flow-canvas-view-menu"
          aria-haspopup="menu"
          aria-expanded={isViewMenuOpen}
          title={t('flowCanvas.viewTitle')}
          onClick={(): void => {
            onViewMenuOpenChange(!isViewMenuOpen);
          }}
          className={cn(
            HUD_BUTTON_CLASS,
            isViewMenuOpen || heatMode !== 'none' || hideTalkLines
              ? 'bg-accent text-accent-foreground'
              : null,
          )}
        >
          <Icon name="eye" className="h-3 w-3" aria-hidden="true" />
          <span className="@max-4xl/canvas:sr-only">
            {t('flowCanvas.view')}
          </span>
          <Icon name="chevron-down" className="h-3 w-3" aria-hidden="true" />
        </button>
        <PopoverContent
          align="end"
          testId="flow-canvas-view-popover"
          className="w-56 space-y-1 p-1.5"
        >
          <label
            htmlFor="flow-canvas-heat-select"
            className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-xs text-popover-foreground"
          >
            <span className="inline-flex items-center gap-2">
              <Icon
                name="flame"
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.heat')}</span>
            </span>
            <select
              id="flow-canvas-heat-select"
              {...part('field', { size: 'sm' })}
              aria-label={t('flowCanvas.heatLabel')}
              data-testid="flow-canvas-heat-select"
              value={heatMode}
              onChange={(event): void => {
                const raw = event.currentTarget.value;
                if (isFlowCanvasHeatMode(raw)) {
                  onChangeHeatMode(raw);
                }
              }}
              className="h-7 cursor-pointer rounded-md border border-input bg-field px-1.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            >
              <option
                value="none"
                className="bg-popover text-popover-foreground"
              >
                {t('flowCanvas.heatOff')}
              </option>
              <option
                value="tokens"
                className="bg-popover text-popover-foreground"
              >
                {t('flowCanvas.heatTokens')}
              </option>
              <option
                value="iterations"
                className="bg-popover text-popover-foreground"
              >
                {t('flowCanvas.heatRounds')}
              </option>
            </select>
          </label>

          {onToggleHideTalkLines !== undefined ? (
            <button
              type="button"
              {...part('menu-item', {
                tone: 'neutral',
                state: { checked: hideTalkLines },
              })}
              data-testid="toggle-talk-lines"
              aria-pressed={hideTalkLines}
              onClick={onToggleHideTalkLines}
              className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
            >
              {hideTalkLines ? (
                <Icon
                  name="eye"
                  className="h-3.5 w-3.5 text-status-accent"
                  aria-hidden="true"
                />
              ) : (
                <Icon
                  name="eye-off"
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
              )}
              <span>
                {t(
                  hideTalkLines
                    ? 'flowGraph.toolbar.talkLinesShow'
                    : 'flowGraph.toolbar.talkLinesHide',
                )}
              </span>
            </button>
          ) : null}
        </PopoverContent>
      </Popover>

      {onChangeViewMode !== undefined ? (
        <div
          role="group"
          {...part('toggle-group', { size: 'xs' })}
          aria-label={t('flowCanvas.viewMode')}
          className="ml-0.5 inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          <button
            type="button"
            {...part('toggle-item', {
              size: 'xs',
              state: { pressed: viewMode === 'graph' },
            })}
            data-testid="flow-view-mode-graph"
            aria-pressed={viewMode === 'graph'}
            onClick={(): void => {
              onChangeViewMode('graph');
            }}
            className={
              viewMode === 'graph'
                ? HUD_SEGMENT_ACTIVE_CLASS
                : HUD_SEGMENT_CLASS
            }
          >
            <Icon name="layout-grid" className="h-3 w-3" aria-hidden="true" />
            <span className="@max-4xl/canvas:sr-only">
              {t('flowCanvas.graph')}
            </span>
          </button>
          <button
            type="button"
            {...part('toggle-item', {
              size: 'xs',
              state: { pressed: viewMode === 'list' },
            })}
            data-testid="flow-view-mode-list"
            aria-pressed={viewMode === 'list'}
            onClick={(): void => {
              onChangeViewMode('list');
            }}
            className={
              viewMode === 'list' ? HUD_SEGMENT_ACTIVE_CLASS : HUD_SEGMENT_CLASS
            }
          >
            <Icon name="list" className="h-3 w-3" aria-hidden="true" />
            <span className="@max-4xl/canvas:sr-only">
              {t('flowCanvas.list')}
            </span>
          </button>
        </div>
      ) : null}
    </div>
  );

  if (!useCustomHudLayout) {
    return (
      <div className="pointer-events-none absolute inset-x-3 top-3 z-20 flex flex-wrap items-start justify-between gap-2">
        {quickAddChrome}
        {hudChrome}
      </div>
    );
  }

  if (
    graphSkin.toolbar.position === 'top' &&
    graphSkin.toolbar.align === 'start'
  ) {
    return (
      <div className="pointer-events-none absolute inset-x-3 top-3 z-20 flex flex-wrap items-start justify-start gap-2">
        {quickAddChrome}
        {hudChrome}
      </div>
    );
  }

  return (
    <>
      <div className="pointer-events-none absolute top-3 left-3 z-20 flex flex-wrap items-start gap-2">
        {quickAddChrome}
      </div>
      <div
        className={cn(
          'pointer-events-none absolute inset-x-3 z-20 flex flex-wrap items-start gap-2',
          hudPositionClass,
          hudAlignClass,
          graphSkin.toolbar.position === 'bottom' &&
            graphSkin.toolbar.align === 'start'
            ? 'pl-11'
            : null,
          graphSkin.toolbar.position === 'bottom' &&
            graphSkin.toolbar.align === 'end'
            ? 'pr-56'
            : null,
        )}
      >
        {hudChrome}
      </div>
    </>
  );
}

export interface FlowCanvasEmptyOnboardingProps {
  readonly onAddAgent: () => void;
  readonly onAddInput: () => void;
}

export function FlowCanvasEmptyOnboarding(
  props: FlowCanvasEmptyOnboardingProps,
): ReactElement {
  const { onAddAgent, onAddInput } = props;
  const { t } = useI18n();

  return (
    <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center p-6">
      <div
        {...part('popover', { state: 'open' })}
        data-testid="flow-canvas-empty-onboarding"
        className="pointer-events-auto flex max-w-sm flex-col items-center gap-3 rounded-xl border border-border bg-popover/95 p-5 text-center text-popover-foreground shadow-pop backdrop-blur-md"
      >
        <div className="space-y-1">
          <p className="text-sm font-semibold text-popover-foreground">
            {t('flowCanvas.emptyTitle')}
          </p>
          <p className="text-xs leading-relaxed text-muted-foreground">
            {t('flowCanvas.emptyBefore')} <Kbd>/</Kbd>{' '}
            {t('flowCanvas.emptyAfter')}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            variant="primary"
            size="sm"
            testId="empty-onboarding-add-agent"
            onClick={onAddAgent}
          >
            <Icon name="bot" className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{t('flowCanvas.addAgent')}</span>
          </Button>
          <Button
            variant="secondary"
            size="sm"
            testId="empty-onboarding-add-input"
            onClick={onAddInput}
          >
            <Icon
              name="file-input"
              className="h-3.5 w-3.5"
              aria-hidden="true"
            />
            <span>{t('flowCanvas.addInput')}</span>
          </Button>
        </div>
      </div>
    </div>
  );
}

export interface FlowCanvasQuickAddPopoverProps {
  readonly quickAddState: QuickAddState;
  readonly availableAgents: readonly AgentProfile[];
  readonly onSelectItem: (item: QuickAddItem) => void;
  readonly onClose: () => void;
}

export function FlowCanvasQuickAddPopover(
  props: FlowCanvasQuickAddPopoverProps,
): ReactElement {
  const { quickAddState, availableAgents, onSelectItem, onClose } = props;
  const { t } = useI18n();
  const [quickAddQuery, setQuickAddQuery] = useState<string>('');
  const [quickAddIndex, setQuickAddIndex] = useState<number>(0);

  const quickAddItems = useMemo<readonly QuickAddItem[]>(() => {
    const agentItems: QuickAddItem[] = availableAgents.map((agent) => {
      const runtimeSubtitle =
        agent.runtime.runtime_kind === 'cli_harness'
          ? `${agent.runtime.provider} · ${agent.runtime.model}`
          : agent.runtime.source_path;
      return {
        kind: 'agent',
        id: `quick-agent-${agent.id}`,
        agent,
        label: agent.name,
        subtitle: `${agent.role} · ${runtimeSubtitle}`,
        testId: `quick-add-agent-${agent.id}`,
      };
    });
    const combined: QuickAddItem[] = [
      ...QUICK_ADD_NODE_OPTIONS.map((o) => ({
        ...o,
        label: t(o.label),
        subtitle: t(o.subtitle),
      })),
      ...agentItems,
    ];
    const query = quickAddQuery.trim().toLowerCase();
    if (query.length === 0) {
      return combined;
    }
    return combined.filter(
      (item) =>
        item.label.toLowerCase().includes(query) ||
        item.subtitle.toLowerCase().includes(query),
    );
  }, [availableAgents, quickAddQuery, t]);

  const clampedQuickAddIndex =
    quickAddItems.length === 0
      ? 0
      : Math.min(Math.max(0, quickAddIndex), quickAddItems.length - 1);

  return (
    <div
      {...part('command')}
      data-testid="flow-canvas-quick-add-popover"
      style={{
        left: `${String(quickAddState.left)}px`,
        top: `${String(quickAddState.top)}px`,
      }}
      className="absolute z-40 w-72 overflow-hidden rounded-xl border border-border bg-popover/95 text-popover-foreground shadow-pop backdrop-blur-md"
    >
      <div className="flex items-center gap-2 border-b border-border px-2.5 py-2">
        <Icon
          name="search"
          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <input
          type="text"
          {...part('command-input')}
          autoFocus
          aria-label={t('flowCanvas.quickAddSearch')}
          data-testid="flow-quick-add-search"
          value={quickAddQuery}
          onChange={(event): void => {
            setQuickAddQuery(event.currentTarget.value);
            setQuickAddIndex(0);
          }}
          onKeyDown={(event): void => {
            if (event.key === 'Escape') {
              event.preventDefault();
              event.stopPropagation();
              onClose();
            } else if (event.key === 'ArrowDown') {
              event.preventDefault();
              if (quickAddItems.length > 0) {
                setQuickAddIndex(
                  (clampedQuickAddIndex + 1) % quickAddItems.length,
                );
              }
            } else if (event.key === 'ArrowUp') {
              event.preventDefault();
              if (quickAddItems.length > 0) {
                setQuickAddIndex(
                  (clampedQuickAddIndex - 1 + quickAddItems.length) %
                    quickAddItems.length,
                );
              }
            } else if (event.key === 'Enter') {
              event.preventDefault();
              const chosen = quickAddItems[clampedQuickAddIndex];
              if (chosen !== undefined) {
                onSelectItem(chosen);
              }
            }
          }}
          placeholder={t('flowCanvas.quickAddPlaceholder')}
          className="min-w-0 flex-1 bg-transparent text-xs text-popover-foreground placeholder:text-muted-foreground focus:outline-none"
        />
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          aria-label={t('flowCanvas.quickAddClose')}
          data-testid="flow-quick-add-close"
          onClick={onClose}
          className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-accent-foreground"
        >
          <Icon name="x" className="h-3 w-3" aria-hidden="true" />
        </button>
      </div>
      <div
        role="listbox"
        aria-label={t('flowCanvas.quickAddItems')}
        className="prometheon-sidebar-scroll max-h-64 space-y-0.5 overflow-y-auto p-1.5"
      >
        {quickAddItems.length === 0 ? (
          <div className="px-2 py-4 text-center text-xs text-muted-foreground">
            {t('flowCanvas.noMatches')}
          </div>
        ) : (
          quickAddItems.map((item, idx) => {
            const isActive = idx === clampedQuickAddIndex;
            return (
              <button
                key={item.id}
                type="button"
                role="option"
                {...part('row', { state: { selected: isActive } })}
                aria-selected={isActive}
                data-testid={item.testId}
                onMouseEnter={(): void => {
                  setQuickAddIndex(idx);
                }}
                onClick={(): void => {
                  onSelectItem(item);
                }}
                className={cn(
                  'flex w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition-colors',
                  isActive
                    ? 'bg-accent text-accent-foreground'
                    : 'text-popover-foreground hover:bg-accent/70',
                )}
              >
                {item.kind === 'node' ? (
                  item.nodeKind === 'Input' ? (
                    <Icon
                      name="file-input"
                      className="h-3.5 w-3.5 shrink-0 text-status-running"
                      aria-hidden="true"
                    />
                  ) : item.nodeKind === 'Agent' ? (
                    <Icon
                      name="bot"
                      className="h-3.5 w-3.5 shrink-0 text-primary"
                      aria-hidden="true"
                    />
                  ) : item.nodeKind === 'LoopController' ? (
                    <Icon
                      name="repeat"
                      className="h-3.5 w-3.5 shrink-0 text-status-warning"
                      aria-hidden="true"
                    />
                  ) : (
                    <Icon
                      name="diamond"
                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )
                ) : (
                  <span
                    aria-hidden="true"
                    className="h-2 w-2 shrink-0 rounded-full bg-status-running"
                  />
                )}
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs font-medium text-popover-foreground">
                    {item.label}
                  </div>
                  <div className="truncate text-3xs text-muted-foreground">
                    {item.subtitle}
                  </div>
                </div>
              </button>
            );
          })
        )}
      </div>
    </div>
  );
}

export interface FlowCanvasEdgeQuickBarProps {
  readonly selectedEdge: FlowEdge;
  readonly nodeLabelById: ReadonlyMap<string, string>;
  readonly onDeleteEdge: (edgeId: string) => void;
}

export function FlowCanvasEdgeQuickBar(
  props: FlowCanvasEdgeQuickBarProps,
): ReactElement {
  const { selectedEdge, nodeLabelById, onDeleteEdge } = props;
  const { t } = useI18n();

  const isHandoff =
    selectedEdge.kind === 'Forward' &&
    (selectedEdge.interaction === undefined ||
      selectedEdge.interaction === null ||
      selectedEdge.interaction === 'OutputHandoff');
  const isTalk =
    selectedEdge.kind === 'Forward' &&
    selectedEdge.interaction === 'Conversation';
  const isNextRound =
    selectedEdge.kind === 'Forward' &&
    selectedEdge.interaction === 'NextRound';
  const isLoopBack = selectedEdge.kind === 'LoopBack';

  return (
    <div
      {...part('hud')}
      data-testid="flow-edge-quick-bar"
      className="absolute bottom-4 left-1/2 z-20 flex -translate-x-1/2 flex-wrap items-center gap-1 rounded-xl border border-border bg-popover/90 p-1 pl-3 text-popover-foreground shadow-pop backdrop-blur-md"
    >
      <span className="mr-1 text-xs font-medium text-popover-foreground">
        {`${nodeLabelById.get(selectedEdge.source_node) ?? selectedEdge.source_node} → ${nodeLabelById.get(selectedEdge.target_node) ?? selectedEdge.target_node}`}
      </span>

      <button
        type="button"
        {...part('toggle-item', { size: 'xs', state: { pressed: isHandoff } })}
        data-testid="edge-quick-mode-handoff"
        onClick={(): void => {
          useFlowGraphStore
            .getState()
            .updateEdgeModeAndInteraction(
              selectedEdge.id,
              'Forward',
              'OutputHandoff',
            );
        }}
        className={
          isHandoff
            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-primary/15 px-2 text-2xs font-semibold text-primary'
            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }
      >
        <Icon name="arrow-right" className="h-3 w-3" aria-hidden="true" />
        <span>{t('flowCanvas.output')}</span>
      </button>

      <button
        type="button"
        {...part('toggle-item', { size: 'xs', state: { pressed: isTalk } })}
        data-testid="edge-quick-mode-talk"
        onClick={(): void => {
          useFlowGraphStore
            .getState()
            .updateEdgeModeAndInteraction(
              selectedEdge.id,
              'Forward',
              'Conversation',
            );
        }}
        className={
          isTalk
            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-accent/15 px-2 text-2xs font-semibold text-status-accent'
            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }
      >
        <Icon name="message-square" className="h-3 w-3" aria-hidden="true" />
        <span>{t('glossary.talk-line.label')}</span>
      </button>

      <button
        type="button"
        {...part('toggle-item', { size: 'xs', state: { pressed: isNextRound } })}
        data-testid="edge-quick-mode-next-round"
        onClick={(): void => {
          useFlowGraphStore
            .getState()
            .updateEdgeModeAndInteraction(
              selectedEdge.id,
              'Forward',
              'NextRound',
            );
        }}
        className={
          isNextRound
            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-secondary px-2 text-2xs font-semibold text-secondary-foreground'
            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }
      >
        <Icon name="corner-down-right" className="h-3 w-3" aria-hidden="true" />
        <span>{t('flowCanvas.nextRound')}</span>
      </button>

      <button
        type="button"
        {...part('toggle-item', { size: 'xs', state: { pressed: isLoopBack } })}
        data-testid="edge-quick-mode-loopback"
        onClick={(): void => {
          useFlowGraphStore
            .getState()
            .updateEdgeModeAndInteraction(selectedEdge.id, 'LoopBack');
        }}
        className={
          isLoopBack
            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-warning/15 px-2 text-2xs font-semibold text-status-warning'
            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }
      >
        <Icon name="repeat" className="h-3 w-3" aria-hidden="true" />
        <span>{t('flowCanvas.loopBack')}</span>
      </button>

      <button
        type="button"
        {...part('button', { variant: 'ghost', size: 'xs' })}
        data-testid="edge-quick-delete"
        onClick={(): void => {
          onDeleteEdge(selectedEdge.id);
        }}
        className="ml-1 inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-destructive/12 hover:text-destructive"
      >
        <Icon name="trash-2" className="h-3 w-3" aria-hidden="true" />
        <span>{t('flowCanvas.deleteEdge')}</span>
      </button>
    </div>
  );
}

export interface FlowCanvasDeleteConfirmDialogProps {
  readonly pendingMultiDeleteIds: readonly NodeId[];
  readonly pendingLastInstanceDelete: PendingLastInstanceDelete | null;
  readonly onDismiss: () => void;
  readonly onConfirmMultiDelete: (ids: readonly NodeId[]) => void;
  readonly onConfirmLastInstanceDelete: (
    target: PendingLastInstanceDelete,
  ) => void;
}

export function FlowCanvasDeleteConfirmDialog(
  props: FlowCanvasDeleteConfirmDialogProps,
): ReactElement {
  const {
    pendingMultiDeleteIds,
    pendingLastInstanceDelete,
    onDismiss,
    onConfirmMultiDelete,
    onConfirmLastInstanceDelete,
  } = props;
  const { t } = useI18n();
  const isMultiDelete = pendingMultiDeleteIds.length >= 2;
  const isOpen = isMultiDelete || pendingLastInstanceDelete !== null;

  return (
    <AlertDialog
      open={isOpen}
      onOpenChange={(open): void => {
        if (!open) {
          onDismiss();
        }
      }}
    >
      <AlertDialogContent
        testId={
          isMultiDelete
            ? 'flow-multi-delete-confirm'
            : 'flow-last-instance-delete-confirm'
        }
      >
        <AlertDialogHeader>
          <AlertDialogTitle>
            {isMultiDelete
              ? t('flowCanvas.deleteSelectedTitle', {
                  n: num(pendingMultiDeleteIds.length),
                })
              : pendingLastInstanceDelete !== null
                ? t('flowCanvas.removeTitle', {
                    name: pendingLastInstanceDelete.label,
                  })
                : t('flowCanvas.removeAgentTitle')}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {isMultiDelete
              ? t('flowCanvas.deleteSelectedBody')
              : t(
                  pendingLastInstanceDelete?.isMultiTurn === true
                    ? 'flowCanvas.removeSharedBody'
                    : 'flowCanvas.removeStepBody',
                )}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button
            variant="secondary"
            size="sm"
            testId={
              isMultiDelete
                ? 'flow-multi-delete-cancel'
                : 'flow-last-instance-delete-cancel'
            }
            onClick={onDismiss}
          >
            {t('ui.common.cancel')}
          </Button>
          <Button
            variant="danger"
            size="sm"
            testId={
              isMultiDelete
                ? 'flow-multi-delete-accept'
                : 'flow-last-instance-delete-accept'
            }
            onClick={(): void => {
              if (isMultiDelete) {
                onConfirmMultiDelete(pendingMultiDeleteIds);
                return;
              }
              if (pendingLastInstanceDelete !== null) {
                onConfirmLastInstanceDelete(pendingLastInstanceDelete);
              }
            }}
          >
            {isMultiDelete
              ? t('flowCanvas.deleteNodes', {
                  n: num(pendingMultiDeleteIds.length),
                })
              : t('flowCanvas.removeAgent')}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
