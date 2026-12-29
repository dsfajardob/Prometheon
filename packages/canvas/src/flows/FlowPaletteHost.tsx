import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { Icon, cn, part, useI18n, useThemeSlot } from '@prometheon/ui';
import {
  FlowGraphPaletteSidebar,
  FlowPaletteAgentsSearch,
  FlowPaletteAgentsSection,
  FlowPaletteFlowPickerDialog,
  FlowPaletteNodesSection,
  useFlowPaletteState,
} from './FlowGraphPaletteSidebar';
import type { FlowGraphPaletteSidebarProps } from './FlowGraphPaletteSidebar';

/** Width of the floating Nodes panel (`w-48`). */
export const FLOATING_NODES_PANEL_WIDTH_PX = 192;
/** Width of the floating Agents panel (`w-56`). */
export const FLOATING_AGENTS_PANEL_WIDTH_PX = 224;
/** Outer inset from the canvas edges (`left-3` / `right-3`). */
export const FLOATING_PANEL_INSET_PX = 12;
/** Top clearance inside the canvas wrapper so floating panels clear the top HUD and Step timeline (`top-14`). */
export const FLOATING_PANEL_TOP_PX = 56;
/** Gap between floating panel edge and fitted graph nodes. */
export const FLOATING_PANEL_FIT_GAP_PX = 16;

/** Pixel clearances derived from the panel constants above (inset + width + gap). */
const FLOATING_TOP_CLEAR_PX = '72px';
const FLOATING_BOTTOM_CLEAR_PX = '32px';
const FLOATING_NODES_CLEAR_PX = '220px';
const FLOATING_AGENTS_CLEAR_PX = '252px';

export interface FloatingFitPadding {
  readonly top: `${number}px`;
  readonly right: `${number}px`;
  readonly bottom: `${number}px`;
  readonly left: `${number}px`;
}

/**
 * ReactFlow `fitView` padding that keeps every node clear of the two floating
 * palette panels (without shrinking the canvas behind them). Returns
 * `undefined` when the floating panels are collapsed.
 */
export function computeFloatingPaletteFitPadding(
  paletteSide: 'left' | 'right',
  isCollapsed: boolean,
): FloatingFitPadding | undefined {
  if (isCollapsed) return undefined;
  return {
    top: FLOATING_TOP_CLEAR_PX,
    bottom: FLOATING_BOTTOM_CLEAR_PX,
    left: paletteSide === 'left' ? FLOATING_NODES_CLEAR_PX : FLOATING_AGENTS_CLEAR_PX,
    right: paletteSide === 'left' ? FLOATING_AGENTS_CLEAR_PX : FLOATING_NODES_CLEAR_PX,
  };
}

/** Width threshold below which floating palettes (`kiln`) auto-collapse so the graph stays usable. */
export const FLOATING_PALETTE_AUTO_COLLAPSE_WIDTH_PX = 900;

export interface FlowPaletteHostProps extends FlowGraphPaletteSidebarProps {
  readonly collapsed: boolean;
  readonly onToggleCollapse: () => void;
  /** Fires when floating palettes auto-collapse/expand due to narrow container width. */
  readonly onEffectiveCollapsedChange?: ((effectiveCollapsed: boolean) => void) | undefined;
}

/**
 * Renders the flow editor palette in the active theme's `palette.model` layout:
 * - `column` (default): the classic sidebar column (`FlowGraphPaletteSidebar`)
 * - `drawer`: a collapsible horizontal strip below the canvas (`faceplate`)
 * - `floating`: two glass panels floating over the canvas edges below the Step timeline (`kiln`)
 *
 * All three models share the same hooks, sections, drag payloads and `data-testid`s.
 */
export function FlowPaletteHost(props: FlowPaletteHostProps): ReactElement | null {
  const paletteModel = useThemeSlot('palette.model');
  const { collapsed, onToggleCollapse, ...paletteProps } = props;

  if (paletteModel === 'column') {
    return collapsed ? null : <FlowGraphPaletteSidebar {...paletteProps} />;
  }
  if (paletteModel === 'drawer') {
    return (
      <FlowPaletteDrawer
        {...paletteProps}
        collapsed={collapsed}
        onToggleCollapse={onToggleCollapse}
      />
    );
  }
  return (
    <FlowPaletteFloating
      {...paletteProps}
      collapsed={collapsed}
      onToggleCollapse={onToggleCollapse}
    />
  );
}

function FlowPaletteDrawer(props: FlowPaletteHostProps): ReactElement {
  const {
    collapsed,
    onToggleCollapse,
    onAddNodeKind,
    onAddAgent,
    flowClient,
    subflowStep,
    onAddSubFlow,
  } = props;
  const { t } = useI18n();
  const state = useFlowPaletteState(props);

  if (collapsed) {
    return (
      <div
        {...part('drawer', { variant: 'inline' })}
        data-palette-model="drawer"
        data-palette-collapsed="true"
        className="flex shrink-0 items-center justify-center border-t border-border bg-sidebar/90 px-3 py-1"
      >
        <button
          {...part('button', { variant: 'ghost', size: 'sm' })}
          type="button"
          data-testid="flow-toggle-palette-sidebar"
          data-palette-model="drawer"
          aria-label={t('flowGraph.paletteExpand')}
          aria-expanded={false}
          title={t('flowGraph.paletteShow')}
          onClick={onToggleCollapse}
          className="inline-flex h-6 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <Icon name="chevron-up" className="h-3.5 w-3.5" aria-hidden="true" />
          <span>{t('palette.nodes')}</span>
          <span aria-hidden="true" className="text-muted-foreground/50">·</span>
          <span>{t('palette.agents')}</span>
        </button>
      </div>
    );
  }

  return (
    <aside
      {...part('drawer', { variant: 'inline', state: 'open' })}
      data-testid="flow-graph-palette-sidebar"
      data-palette-model="drawer"
      aria-label={t('palette.aria')}
      className="prometheon-sidebar-scroll flex max-h-56 shrink-0 flex-col gap-2 overflow-y-auto border-t border-border bg-sidebar px-3 py-2 text-sidebar-foreground"
    >
      <div className="flex shrink-0 items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2">
          <h2 className="shrink-0 text-xs font-medium text-muted-foreground">
            {t('palette.nodes')}
          </h2>
          <span aria-hidden="true" className="text-muted-foreground/50">·</span>
          <h2 className="shrink-0 text-xs font-medium text-muted-foreground">
            {t('palette.agents')}
          </h2>
          <span className="shrink-0 text-2xs tabular-nums text-muted-foreground/70">
            {String(state.availableAgents.length)}
          </span>
        </div>

        <div className="flex min-w-0 items-center gap-2">
          <FlowPaletteAgentsSearch
            searchQuery={state.searchQuery}
            setSearchQuery={state.setSearchQuery}
            className="w-48"
          />
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            data-testid="flow-toggle-palette-sidebar"
            data-palette-model="drawer"
            aria-label={t('flowGraph.paletteCollapse')}
            aria-expanded={true}
            title={t('flowGraph.paletteHide')}
            onClick={onToggleCollapse}
            className="inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="x" className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="flex min-h-0 items-start gap-4 overflow-x-auto pb-1">
        <FlowPaletteNodesSection
          layout="horizontal"
          onAddNodeKind={onAddNodeKind}
          flowClient={flowClient}
          onAddSubFlow={onAddSubFlow}
          openFlowPicker={state.openFlowPicker}
          hideHeader
        />

        <span aria-hidden="true" className="w-px self-stretch bg-border" />

        <FlowPaletteAgentsSection
          layout="horizontal"
          state={state}
          onAddAgent={onAddAgent}
          hideHeader
          hideSearch
        />
      </div>

      <FlowPaletteFlowPickerDialog
        state={state}
        subflowStep={subflowStep}
        onAddSubFlow={onAddSubFlow}
      />
    </aside>
  );
}

function isDisplayContents(element: HTMLElement): boolean {
  if (typeof window !== 'undefined' && typeof window.getComputedStyle === 'function') {
    if (window.getComputedStyle(element).display === 'contents') {
      return true;
    }
    if (element.style.display === '' && element.classList.contains('contents')) {
      return true;
    }
    return false;
  }
  return element.classList.contains('contents');
}

/**
 * Walks past `display: contents` wrappers (which generate no CSS layout box and
 * never fire `ResizeObserver`) to locate the real layout ancestor to observe.
 */
function findLayoutContainer(anchor: HTMLElement | null): HTMLElement | null {
  let current = anchor?.parentElement ?? null;
  while (current !== null && isDisplayContents(current)) {
    current = current.parentElement;
  }
  return current;
}

function isNarrowFloatingContainer(container: HTMLElement | null): boolean {
  const width = container?.clientWidth ?? 0;
  if (width > 0) {
    return width < FLOATING_PALETTE_AUTO_COLLAPSE_WIDTH_PX;
  }
  return (
    typeof window !== 'undefined' &&
    window.innerWidth > 0 &&
    window.innerWidth < FLOATING_PALETTE_AUTO_COLLAPSE_WIDTH_PX
  );
}

function FlowPaletteFloating(props: FlowPaletteHostProps): ReactElement {
  const {
    collapsed,
    onToggleCollapse,
    onEffectiveCollapsedChange,
    onAddNodeKind,
    onAddAgent,
    flowClient,
    subflowStep,
    onAddSubFlow,
  } = props;
  const { t } = useI18n();
  const paletteSide = useThemeSlot('palette.side');
  const state = useFlowPaletteState(props);
  const anchorRef = useRef<HTMLElement | null>(null);
  const [narrowState, setNarrowState] = useState<{
    readonly isNarrow: boolean;
    readonly userExpandedWhileNarrow: boolean;
  }>(() => ({
    isNarrow:
      typeof window !== 'undefined' &&
      window.innerWidth > 0 &&
      window.innerWidth < FLOATING_PALETTE_AUTO_COLLAPSE_WIDTH_PX,
    userExpandedWhileNarrow: false,
  }));

  useEffect(() => {
    const container = findLayoutContainer(anchorRef.current);
    const applyWidth = (width: number): void => {
      const nextNarrow =
        width > 0
          ? width < FLOATING_PALETTE_AUTO_COLLAPSE_WIDTH_PX
          : isNarrowFloatingContainer(container);
      setNarrowState((prev) =>
        prev.isNarrow === nextNarrow
          ? prev
          : { isNarrow: nextNarrow, userExpandedWhileNarrow: false },
      );
    };
    applyWidth(container?.clientWidth ?? 0);
    let observer: ResizeObserver | null = null;
    if (container !== null && typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver((entries) => {
        const entry = entries[0];
        applyWidth(entry?.contentRect.width ?? container.clientWidth);
      });
      observer.observe(container);
    }
    const onResize = (): void => {
      applyWidth(container?.clientWidth ?? 0);
    };
    window.addEventListener('resize', onResize);
    return (): void => {
      observer?.disconnect();
      window.removeEventListener('resize', onResize);
    };
  }, []);

  const effectiveCollapsed = narrowState.isNarrow
    ? !narrowState.userExpandedWhileNarrow
    : collapsed;

  useEffect(() => {
    onEffectiveCollapsedChange?.(effectiveCollapsed);
  }, [effectiveCollapsed, onEffectiveCollapsedChange]);

  const handleToggleCollapse = (): void => {
    if (narrowState.isNarrow) {
      setNarrowState((prev) => ({
        ...prev,
        userExpandedWhileNarrow: !prev.userExpandedWhileNarrow,
      }));
      return;
    }
    onToggleCollapse();
  };

  if (effectiveCollapsed) {
    return (
      <button
        ref={(el): void => {
          anchorRef.current = el;
        }}
        {...part('button', { variant: 'secondary', size: 'sm' })}
        type="button"
        data-testid="flow-toggle-palette-sidebar"
        data-palette-model="floating"
        data-palette-auto-collapsed={narrowState.isNarrow ? 'true' : undefined}
        aria-label={t('flowGraph.paletteExpand')}
        aria-expanded={false}
        title={t('flowGraph.paletteShow')}
        onClick={handleToggleCollapse}
        className={cn(
          'absolute top-14 z-30 inline-flex h-8 cursor-pointer items-center gap-1 border border-border bg-popover/90 px-2 text-xs font-medium text-popover-foreground shadow-pop backdrop-blur-md transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
          paletteSide === 'right'
            ? 'right-0 rounded-l-lg border-r-0'
            : 'left-0 rounded-r-lg border-l-0',
        )}
      >
        <Icon
          name={paletteSide === 'right' ? 'chevron-left' : 'chevron-right'}
          className="h-3.5 w-3.5"
          aria-hidden="true"
        />
        <span>{t('palette.nodes')}</span>
      </button>
    );
  }

  return (
    <div
      ref={(el): void => {
        anchorRef.current = el;
      }}
      data-testid="flow-graph-palette-sidebar"
      data-palette-model="floating"
      data-side={paletteSide}
      aria-label={t('palette.aria')}
      className="pointer-events-none absolute inset-x-3 top-14 bottom-3 z-20 flex items-start justify-between gap-3"
    >
      <section
        {...part('panel')}
        data-testid="flow-palette-floating-nodes"
        aria-label={t('palette.nodesAria')}
        className={cn(
          'prometheon-sidebar-scroll pointer-events-auto relative isolate flex max-h-full w-48 shrink-0 flex-col gap-1.5 overflow-y-auto rounded-xl border border-border bg-popover/90 p-2 text-popover-foreground shadow-pop backdrop-blur-md',
          paletteSide === 'right' ? 'order-2' : 'order-1',
        )}
      >
        <div className="flex items-center justify-between px-2">
          <h2 className="text-xs font-medium text-muted-foreground">
            {t('palette.nodes')}
          </h2>
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            data-testid="flow-toggle-palette-sidebar"
            data-palette-model="floating"
            aria-label={t('flowGraph.paletteCollapse')}
            aria-expanded={true}
            title={t('flowGraph.paletteHide')}
            onClick={handleToggleCollapse}
            className="inline-flex size-5 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="x" className="h-3 w-3" aria-hidden="true" />
          </button>
        </div>

        <FlowPaletteNodesSection
          layout="vertical"
          onAddNodeKind={onAddNodeKind}
          flowClient={flowClient}
          onAddSubFlow={onAddSubFlow}
          openFlowPicker={state.openFlowPicker}
          hideHeader
        />
      </section>

      <section
        {...part('panel')}
        data-testid="flow-palette-floating-agents"
        aria-label={t('palette.agentsAria')}
        className={cn(
          'prometheon-sidebar-scroll pointer-events-auto relative isolate flex max-h-full w-56 shrink-0 flex-col gap-1.5 overflow-y-auto rounded-xl border border-border bg-popover/90 p-2 text-popover-foreground shadow-pop backdrop-blur-md',
          paletteSide === 'right' ? 'order-1' : 'order-2',
        )}
      >
        <FlowPaletteAgentsSection
          layout="vertical"
          state={state}
          onAddAgent={onAddAgent}
        />
      </section>

      <FlowPaletteFlowPickerDialog
        state={state}
        subflowStep={subflowStep}
        onAddSubFlow={onAddSubFlow}
      />
    </div>
  );
}
