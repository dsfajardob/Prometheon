import { useCallback, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { ReactElement } from 'react';
import type { ThemeSlotValues } from '@prometheon/contracts';
import {
  APP_PAGES, selectAttentionCount, useAttentionStore, useNavigationStore, useRunTelemetryStore,
} from '@prometheon/domain';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuSeparator,
  Icon, IconContext, cn, part, useI18n, useThemeSlot,
} from '@prometheon/ui';
import type { AppSidebarProps } from '../../AppSidebar';
import { computeVisibleNavCount } from './AppTopbar';
import { DockQuickCreate } from './DockQuickCreate';
import { NavPluginPageDialog } from './NavPluginPages';
import { useOpenProject } from './NavProjects';
import { getNavPageMeta, goToNavPage, navItemClassName } from './navPageMeta';
import { moveRovingFocus } from './rovingFocus';
import { usePluginPageDialog } from './usePluginPageDialog';

/** Flipped to `true` by NAV-04: `AppDock` renders the floating bottom dock navigation. */
export const APP_DOCK_IMPLEMENTED: boolean = true;

/** Below this viewport width the dock switches from a centred pill to a full-width bottom bar. */
export const DOCK_FULL_WIDTH_BREAKPOINT_PX: number = 1100;

const DOCK_GAP_PX = 4;
const DOCK_PAD_X_PX = 16;
const DOCK_FLOAT_MARGIN_X_PX = 32;
const DEFAULT_MORE_WIDTH_PX = 64;

/** Whether a dock item displays its visible label under the active `dock.labels` slot. */
export function shouldShowDockLabel(mode: ThemeSlotValues['dock.labels'], isActive: boolean): boolean {
  switch (mode) {
    case 'always': return true;
    case 'current': return isActive;
    case 'none': return false;
    default: return mode satisfies never;
  }
}

/** Whether the dock occupies the full viewport width (`< 1100 px`). */
export function isDockFullWidth(viewportWidth: number): boolean {
  return viewportWidth > 0 && viewportWidth < DOCK_FULL_WIDTH_BREAKPOINT_PX;
}

/**
 * Pure overflow calculation for the dock's `APP_PAGES` items.
 * When plugin pages exist, "More" is always shown (holding the plugin pages), so its width is
 * reserved up front; otherwise all `APP_PAGES` stay visible whenever they fit without "More".
 */
export function computeDockVisiblePages(
  availableWidth: number,
  pageWidths: readonly number[],
  moreWidth: number,
  hasPluginPages: boolean,
  gapPx: number = DOCK_GAP_PX,
): number {
  if (pageWidths.length === 0 || availableWidth <= 0) return pageWidths.length;
  if (!hasPluginPages) {
    return computeVisibleNavCount(availableWidth, pageWidths, moreWidth, gapPx);
  }
  const budget = availableWidth - gapPx - moreWidth;
  if (budget <= 0) return 0;
  let used = 0;
  let visible = 0;
  for (let i = 0; i < pageWidths.length; i += 1) {
    const nextUsed = (i === 0 ? 0 : used + gapPx) + (pageWidths[i] ?? 0);
    if (nextUsed <= budget) {
      used = nextUsed;
      visible = i + 1;
    } else {
      break;
    }
  }
  return visible;
}

function subscribeViewportResize(onChange: () => void): () => void {
  if (typeof window === 'undefined') return (): void => undefined;
  window.addEventListener('resize', onChange);
  return (): void => { window.removeEventListener('resize', onChange); };
}

function getViewportWidth(): number {
  return typeof window !== 'undefined' ? window.innerWidth : DOCK_FULL_WIDTH_BREAKPOINT_PX;
}

function measureWidth(el: HTMLElement): number {
  const w = el.getBoundingClientRect().width;
  return w > 0 ? Math.ceil(w) : el.offsetWidth;
}

function measureDockBudget(dockEl: HTMLElement, fullWidth: boolean): number {
  const parentW = dockEl.parentElement !== null ? Math.floor(dockEl.parentElement.getBoundingClientRect().width) : 0;
  if (parentW > 0) {
    return Math.max(0, fullWidth ? parentW - DOCK_PAD_X_PX : parentW - DOCK_FLOAT_MARGIN_X_PX - DOCK_PAD_X_PX);
  }
  const selfW = Math.floor(dockEl.getBoundingClientRect().width || dockEl.clientWidth);
  return selfW > 0 ? Math.max(0, selfW - DOCK_PAD_X_PX) : 0;
}

// Isolated subscriber so 30 Hz run telemetry never re-renders the dock shell.
function DockWatchLiveDot(props: { readonly inline?: boolean | undefined }): ReactElement | null {
  const isRunning = useRunTelemetryStore((s) => s.runStatus === 'Running');
  const { t } = useI18n();
  if (!isRunning) return null;
  return (
    <span
      data-testid="nav-watch-live-dot"
      aria-label={t('shell.sidebar.runActive')}
      className={
        props.inline === true
          ? 'h-2 w-2 shrink-0 rounded-full bg-status-success animate-pulse'
          : 'absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-success animate-pulse ring-2 ring-popover'
      }
    />
  );
}

interface DockPlace {
  readonly key: string;
  readonly kind: 'page' | 'plugin';
  readonly label: string;
  readonly testId: string;
  readonly icon: ReactElement;
  readonly isActive: boolean;
  readonly attentionCount: number;
  readonly isWatch: boolean;
  readonly onSelect: () => void;
}

/**
 * Floating bottom dock navigation (`nav.model: dock`): holds every page of `APP_PAGES`, places
 * plugin pages (and any pages that overflow narrow viewports) inside an upward "More" menu,
 * obeys `dock.labels`, supports roving arrow-key navigation, and becomes a full-width bar under
 * 1100 px.
 */
export function AppDock(props: AppSidebarProps): ReactElement {
  const { onSelectWorkspaceProject, onAddProject, onNewSession, onNewAgent, spec002Client, pluginsClient } = props;
  const { t } = useI18n();
  const dockLabels = useThemeSlot('dock.labels');
  const activePage = useNavigationStore((s) => s.activePage);
  const attentionCount = useAttentionStore(selectAttentionCount);
  const pluginPages = usePluginPageDialog(pluginsClient);
  const openProject = useOpenProject(onSelectWorkspaceProject, spec002Client);

  const [moreOpen, setMoreOpen] = useState<boolean>(false);
  const fullWidth = isDockFullWidth(
    useSyncExternalStore(subscribeViewportResize, getViewportWidth, () => DOCK_FULL_WIDTH_BREAKPOINT_PX),
  );

  const pagePlaces = useMemo<readonly DockPlace[]>(() => APP_PAGES.map((page): DockPlace => {
    const meta = getNavPageMeta(page);
    return {
      key: `page:${page}`,
      kind: 'page',
      label: t(meta.label),
      testId: meta.testId,
      icon: meta.icon,
      isActive: activePage === page,
      attentionCount: page === 'home' ? attentionCount : 0,
      isWatch: page === 'watch',
      onSelect: (): void => { goToNavPage(page, openProject); },
    };
  }), [activePage, attentionCount, openProject, t]);

  const pluginPlaces = useMemo<readonly DockPlace[]>(() => pluginPages.pages.map(({ entry, surface }): DockPlace => ({
    key: `plugin:${entry.manifest.plugin_id}/${surface.id}`,
    kind: 'plugin',
    label: surface.title,
    testId: `nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`,
    icon: <Icon name="puzzle" className="h-4 w-4 shrink-0" aria-hidden="true" />,
    isActive: pluginPages.shown?.entry.manifest.plugin_id === entry.manifest.plugin_id && pluginPages.shown.surface.id === surface.id,
    attentionCount: 0,
    isWatch: false,
    onSelect: (): void => { pluginPages.open(entry.manifest.plugin_id, surface.id); },
  })), [pluginPages]);

  const dockRef = useRef<HTMLElement>(null);
  const measureRowRef = useRef<HTMLDivElement>(null);
  const moreTriggerRef = useRef<HTMLButtonElement>(null);
  const [visiblePageCount, setVisiblePageCount] = useState<number>(pagePlaces.length);

  const recomputeOverflow = useCallback((): void => {
    const dockEl = dockRef.current;
    const measureRow = measureRowRef.current;
    if (dockEl === null || measureRow === null) {
      setVisiblePageCount(pagePlaces.length);
      return;
    }
    const available = measureDockBudget(dockEl, fullWidth);
    const widths = Array.from(measureRow.querySelectorAll<HTMLElement>('[data-dock-measure-item="true"]')).map(measureWidth);
    if (available <= 0 || widths.every((w) => w <= 0)) {
      setVisiblePageCount(pagePlaces.length);
      return;
    }
    const moreEl = measureRow.querySelector<HTMLElement>('[data-dock-measure-more="true"]');
    const moreW = moreEl !== null ? measureWidth(moreEl) : DEFAULT_MORE_WIDTH_PX;
    const quickCreateEl = measureRow.querySelector<HTMLElement>('[data-dock-measure-quick-create="true"]');
    const quickCreateW = quickCreateEl !== null ? measureWidth(quickCreateEl) : 0;
    const pagesBudget = quickCreateW > 0 ? Math.max(0, available - DOCK_GAP_PX - quickCreateW) : available;
    const next = computeDockVisiblePages(
      pagesBudget, widths, moreW > 0 ? moreW : DEFAULT_MORE_WIDTH_PX, pluginPlaces.length > 0, DOCK_GAP_PX,
    );
    setVisiblePageCount((prev) => (prev === next ? prev : next));
  }, [fullWidth, pagePlaces, pluginPlaces.length]);

  useLayoutEffect(() => {
    // Label placement changes item widths in the measurement strip; re-measure whenever it changes.
    if (dockLabels.length > 0) recomputeOverflow();
    const dockEl = dockRef.current;
    let observer: ResizeObserver | null = null;
    if (dockEl !== null && typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(recomputeOverflow);
      observer.observe(dockEl);
      if (dockEl.parentElement !== null) observer.observe(dockEl.parentElement);
    }
    window.addEventListener('resize', recomputeOverflow);
    return (): void => {
      observer?.disconnect();
      window.removeEventListener('resize', recomputeOverflow);
    };
  }, [recomputeOverflow, dockLabels]);

  const clampedVisible = Math.min(visiblePageCount, pagePlaces.length);
  const visiblePages = pagePlaces.slice(0, clampedVisible);
  const overflowPages = pagePlaces.slice(clampedVisible);
  const hasMore = overflowPages.length > 0 || pluginPlaces.length > 0;
  const overflowHasActive = overflowPages.some((p) => p.isActive) || pluginPlaces.some((p) => p.isActive);
  const overflowHasAttention = overflowPages.some((p) => p.attentionCount > 0);
  if (!hasMore && moreOpen) setMoreOpen(false);

  const handleMoreOpenChange = useCallback((nextOpen: boolean): void => {
    if (!nextOpen && moreOpen && dockRef.current?.contains(document.activeElement) === true) {
      moreTriggerRef.current?.focus();
    }
    setMoreOpen(nextOpen);
  }, [moreOpen]);

  const itemClass = (showLabel: boolean, isActive: boolean): string =>
    navItemClassName({ orientation: 'horizontal', compact: !showLabel, labels: showLabel ? 'under' : 'none' }, isActive);

  const renderOverflowItem = (place: DockPlace): ReactElement => (
    <button
      key={place.key}
      type="button"
      role="menuitem"
      data-testid={place.testId}
      {...part('menu-item', { tone: 'neutral', state: place.isActive ? 'checked' : undefined })}
      {...(place.isActive ? { 'aria-current': 'page' as const } : {})}
      onClick={(): void => {
        moreTriggerRef.current?.focus();
        setMoreOpen(false);
        place.onSelect();
      }}
      className={cn(
        'flex w-full cursor-pointer items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40',
        place.isActive ? 'bg-primary/14 font-medium text-foreground [&>svg]:text-primary' : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
      )}
    >
      {place.icon}
      <span className="min-w-0 flex-1 truncate">{place.label}</span>
      {place.attentionCount > 0 ? (
        <span {...part('badge', { tone: 'warning' })} data-testid="nav-home-attention-count" className="ml-auto rounded-full bg-status-warning/16 px-1.5 py-0.5 text-3xs leading-none font-medium tabular-nums text-foreground ring-1 ring-inset ring-status-warning/60">
          {String(place.attentionCount)}
        </span>
      ) : null}
      {place.isWatch ? <DockWatchLiveDot inline /> : null}
    </button>
  );

  const moreShowLabel = shouldShowDockLabel(dockLabels, overflowHasActive);

  return (
    <>
      <nav
        ref={dockRef}
        {...part('dock')}
        data-testid="app-dock"
        data-labels={dockLabels}
        data-full-width={fullWidth ? 'true' : 'false'}
        aria-label={t('shell.sidebar.primary')}
        onKeyDown={(e): void => {
          const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[data-dock-item="true"]'));
          moveRovingFocus(e, items, 'ArrowRight', 'ArrowLeft', true);
        }}
        className={cn(
          'pointer-events-auto relative isolate flex items-center justify-center gap-1 border-border bg-popover/90 px-2 py-1 text-popover-foreground shadow-pop backdrop-blur-md select-none',
          fullWidth
            ? 'w-full rounded-none border-t'
            : 'mb-2 max-w-[calc(100vw-2rem)] rounded-2xl border',
        )}
      >
        <IconContext context="nav">
          {/* Off-screen measurement strip so widening restores overflowed dock items without flicker. */}
          <div ref={measureRowRef} aria-hidden="true" className="pointer-events-none invisible fixed top-0 left-0 flex max-w-full items-center gap-1 overflow-hidden whitespace-nowrap">
            {pagePlaces.map((p) => {
              const show = shouldShowDockLabel(dockLabels, p.isActive);
              return (
                <span key={p.key} data-dock-measure-item="true" className={itemClass(show, p.isActive)}>
                  {p.icon}
                  {show ? <span>{p.label}</span> : null}
                </span>
              );
            })}
            <span data-dock-measure-more="true" className={itemClass(moreShowLabel, overflowHasActive)}>
              <Icon name="chevron-up" className="h-4 w-4 shrink-0" aria-hidden="true" />
              {moreShowLabel ? <span>{t('shell.nav.more')}</span> : null}
            </span>
            <span data-dock-measure-quick-create="true" className="inline-flex shrink-0 items-center gap-1">
              <span className="mx-0.5 h-5 w-px shrink-0" />
              <span className="inline-flex size-9 shrink-0" />
            </span>
          </div>

          {visiblePages.map((place) => {
            const showLabel = shouldShowDockLabel(dockLabels, place.isActive);
            return (
              <button
                key={place.key}
                type="button"
                data-dock-item="true"
                data-nav-focus-target="true"
                data-testid={place.testId}
                title={place.label}
                {...(!showLabel ? { 'aria-label': place.label } : {})}
                {...(place.isActive ? { 'aria-current': 'page' as const } : {})}
                {...part('nav-item', { variant: 'dock', state: { current: place.isActive, attention: place.attentionCount > 0 } })}
                onClick={place.onSelect}
                className={itemClass(showLabel, place.isActive)}
              >
                {place.icon}
                {showLabel ? <span className="max-w-full truncate">{place.label}</span> : null}
                {place.attentionCount > 0 ? (
                  <span {...part('badge', { tone: 'warning' })}
                    data-testid="nav-home-attention-count"
                    aria-label={t('shell.sidebar.needYou', { count: place.attentionCount })}
                    className="absolute top-1 right-1 rounded-full bg-status-warning/16 px-1 py-0.5 text-4xs leading-none font-medium tabular-nums text-foreground ring-1 ring-inset ring-status-warning/60"
                  >
                    {String(place.attentionCount)}
                  </span>
                ) : null}
                {place.isWatch ? <DockWatchLiveDot /> : null}
              </button>
            );
          })}

          {hasMore ? (
            <DropdownMenu open={moreOpen} onOpenChange={handleMoreOpenChange} className="shrink-0">
              <button
                ref={moreTriggerRef}
                type="button"
                data-dock-item="true"
                data-nav-focus-target="true"
                data-testid="dock-more-trigger"
                {...(overflowHasActive ? { 'data-has-current': 'true' } : {})}
                {...part('nav-item', { variant: 'dock', state: { current: overflowHasActive, attention: overflowHasAttention } })}
                aria-haspopup="menu"
                aria-expanded={moreOpen}
                aria-label={t('shell.nav.moreLabel')}
                title={t('shell.nav.moreLabel')}
                onClick={(): void => { setMoreOpen((open) => !open); }}
                onKeyDown={(e): void => {
                  if (e.key === 'ArrowUp' && !moreOpen) {
                    e.preventDefault();
                    setMoreOpen(true);
                  }
                }}
                className={itemClass(moreShowLabel, overflowHasActive)}
              >
                <Icon name="chevron-up" className="h-4 w-4 shrink-0" aria-hidden="true" />
                {moreShowLabel ? <span className="max-w-full truncate">{t('shell.nav.more')}</span> : null}
                {overflowHasAttention ? (
                  <span className="absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-warning ring-2 ring-popover" />
                ) : null}
              </button>
              <DropdownMenuContent testId="dock-more-menu" side="above" align="end" className="min-w-44">
                <div
                  role="menu"
                  aria-label={t('shell.nav.moreLabel')}
                  className="flex flex-col gap-0.5"
                  onKeyDown={(e): void => {
                    if (e.key === 'Escape') {
                      e.preventDefault();
                      setMoreOpen(false);
                      moreTriggerRef.current?.focus();
                      return;
                    }
                    const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
                    moveRovingFocus(e, items, 'ArrowDown', 'ArrowUp', false);
                  }}
                >
                  {overflowPages.map(renderOverflowItem)}
                  {overflowPages.length > 0 && pluginPlaces.length > 0 ? <DropdownMenuSeparator /> : null}
                  {pluginPlaces.length > 0 ? (
                    <>
                      <DropdownMenuLabel>{t('shell.nav.pluginPages')}</DropdownMenuLabel>
                      {pluginPlaces.map(renderOverflowItem)}
                    </>
                  ) : null}
                </div>
              </DropdownMenuContent>
            </DropdownMenu>
          ) : null}

          <span
            aria-hidden="true"
            className="mx-0.5 h-5 w-px shrink-0 bg-border/80"
          />
          <DockQuickCreate
            onAddProject={(): void => {
              if (onAddProject !== undefined) {
                onAddProject();
                return;
              }
              openProject(null);
            }}
            onNewSession={(): void => {
              onNewSession?.();
            }}
            onNewAgent={(): void => {
              if (onNewAgent !== undefined) {
                onNewAgent();
                return;
              }
              useNavigationStore.getState().setActivePage('agents');
            }}
          />
        </IconContext>
      </nav>

      <IconContext context="default">
        <NavPluginPageDialog dialog={pluginPages} />
      </IconContext>
    </>
  );
}
