import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import {
  APP_PAGES, selectAttentionCount, useAttentionStore, useNavigationStore, useRunTelemetryStore,
} from '@prometheon/domain';
import {
  Button, DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuSeparator,
  Icon, IconContext, Protected, Tooltip, TooltipContent, TooltipTrigger,
  cn, part, useI18n, useThemeSlot,
} from '@prometheon/ui';
import type { AppSidebarProps } from '../../AppSidebar';
import { computeVisibleNavCount } from './AppTopbar';
import { NavBrand } from './NavBrand';
import { NavStopAlert, NavStopButton } from './NavFooterActions';
import { NavPluginPageDialog } from './NavPluginPages';
import { useOpenProject } from './NavProjects';
import { getNavPageMeta, navItemClassName } from './navPageMeta';
import { usePluginPageDialog } from './usePluginPageDialog';
import { useStopEverything } from './useStopEverything';

/** Flipped to `true` by NAV-05: `AppRail` renders the vertical side rail navigation. */
export const APP_RAIL_IMPLEMENTED: boolean = true;

const RAIL_GAP_PX = 4;
const DEFAULT_MORE_HEIGHT_PX = 44;

function measureHeight(el: HTMLElement): number {
  const h = el.getBoundingClientRect().height;
  return h > 0 ? Math.ceil(h) : el.offsetHeight;
}

function moveRovingFocus(
  event: KeyboardEvent<HTMLElement>,
  items: readonly HTMLButtonElement[],
  nextKey: string,
  prevKey: string,
  requireFocusedMember: boolean,
): void {
  if (event.key !== nextKey && event.key !== prevKey && event.key !== 'Home' && event.key !== 'End') return;
  if (items.length === 0) return;
  const idx = items.findIndex((el) => el === document.activeElement);
  if (requireFocusedMember && idx < 0) return;
  event.preventDefault();
  const next =
    event.key === 'Home' ? 0
      : event.key === 'End' ? items.length - 1
        : event.key === nextKey ? (idx < 0 ? 0 : (idx + 1) % items.length)
          : idx < 0 ? items.length - 1 : (idx - 1 + items.length) % items.length;
  items[next]?.focus();
}

// Isolated subscriber so 30 Hz run telemetry never re-renders the rail shell.
function RailWatchLiveDot(props: { readonly inline?: boolean | undefined }): ReactElement | null {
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
          : 'absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-success animate-pulse ring-2 ring-sidebar'
      }
    />
  );
}

interface RailPlace {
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
 * Vertical rail navigation (`nav.model: rail`): a fixed-width column (`--nav-rail-width`) of
 * icon-over-label keys on the side `nav.side` names, with measured height overflow into a "More"
 * menu and a guarded Stop everything button at the foot obeying `stop.model`.
 */
export function AppRail(props: AppSidebarProps): ReactElement {
  const { onSelectWorkspaceProject, spec002Client, recoveryClient, pluginsClient } = props;
  const { t } = useI18n();
  const navSide = useThemeSlot('nav.side');
  // Read outside `<Protected>` so a theme requesting `stop.model: round` styles the rail footer trigger.
  const stopModel = useThemeSlot('stop.model');
  const activePage = useNavigationStore((s) => s.activePage);
  const attentionCount = useAttentionStore(selectAttentionCount);
  const pluginPages = usePluginPageDialog(pluginsClient);
  const stop = useStopEverything(recoveryClient);
  const openProject = useOpenProject(onSelectWorkspaceProject, spec002Client);

  const [moreOpen, setMoreOpen] = useState<boolean>(false);

  const places = useMemo<readonly RailPlace[]>(() => [
    ...APP_PAGES.map((page): RailPlace => {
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
        onSelect: (): void => {
          useNavigationStore.getState().setActivePage(page);
          if (page === 'home' && useNavigationStore.getState().activePage === 'home') openProject(null);
        },
      };
    }),
    ...pluginPages.pages.map(({ entry, surface }): RailPlace => ({
      key: `plugin:${entry.manifest.plugin_id}/${surface.id}`,
      kind: 'plugin',
      label: surface.title,
      testId: `nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`,
      icon: <Icon name="puzzle" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      isActive: pluginPages.shown?.entry.manifest.plugin_id === entry.manifest.plugin_id && pluginPages.shown.surface.id === surface.id,
      attentionCount: 0,
      isWatch: false,
      onSelect: (): void => { pluginPages.open(entry.manifest.plugin_id, surface.id); },
    })),
  ], [activePage, attentionCount, openProject, pluginPages, t]);

  const navRef = useRef<HTMLElement>(null);
  const measureColRef = useRef<HTMLDivElement>(null);
  const moreTriggerRef = useRef<HTMLButtonElement>(null);
  const [visibleCount, setVisibleCount] = useState<number>(places.length);

  const recomputeOverflow = useCallback((): void => {
    const navEl = navRef.current;
    const measureCol = measureColRef.current;
    if (navEl === null || measureCol === null) {
      setVisibleCount(places.length);
      return;
    }
    const available = Math.floor(navEl.getBoundingClientRect().height || navEl.clientHeight);
    const heights = Array.from(measureCol.querySelectorAll<HTMLElement>('[data-rail-measure-item="true"]')).map(measureHeight);
    if (available <= 0 || heights.every((h) => h <= 0)) {
      setVisibleCount(places.length);
      return;
    }
    const moreEl = measureCol.querySelector<HTMLElement>('[data-rail-measure-more="true"]');
    const moreH = moreEl !== null ? measureHeight(moreEl) : DEFAULT_MORE_HEIGHT_PX;
    const next = computeVisibleNavCount(available, heights, moreH > 0 ? moreH : DEFAULT_MORE_HEIGHT_PX, RAIL_GAP_PX);
    setVisibleCount((prev) => (prev === next ? prev : next));
  }, [places]);

  useLayoutEffect(() => {
    recomputeOverflow();
    const navEl = navRef.current;
    let observer: ResizeObserver | null = null;
    if (navEl !== null && typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(recomputeOverflow);
      observer.observe(navEl);
    }
    window.addEventListener('resize', recomputeOverflow);
    return (): void => {
      observer?.disconnect();
      window.removeEventListener('resize', recomputeOverflow);
    };
  }, [recomputeOverflow]);

  const clampedVisible = Math.min(visibleCount, places.length);
  const visiblePlaces = places.slice(0, clampedVisible);
  const overflowPlaces = places.slice(clampedVisible);
  const overflowHasActive = overflowPlaces.some((p) => p.isActive);
  const overflowHasAttention = overflowPlaces.some((p) => p.attentionCount > 0);
  const overflowRegular = overflowPlaces.filter((p) => p.kind === 'page');
  const overflowPlugins = overflowPlaces.filter((p) => p.kind === 'plugin');
  if (overflowPlaces.length === 0 && moreOpen) setMoreOpen(false);

  const handleMoreOpenChange = useCallback((nextOpen: boolean): void => {
    if (!nextOpen && moreOpen && navRef.current?.contains(document.activeElement) === true) {
      moreTriggerRef.current?.focus();
    }
    setMoreOpen(nextOpen);
  }, [moreOpen]);

  const itemClass = (isActive: boolean): string =>
    navItemClassName({ orientation: 'vertical', compact: false, labels: 'under' }, isActive);

  const menuOpenKey = navSide === 'right' ? 'ArrowLeft' : 'ArrowRight';
  const menuPositionClass = navSide === 'right'
    ? 'right-full! left-auto! top-auto! bottom-0! mt-0! mr-2! min-w-44'
    : 'left-full! right-auto! top-auto! bottom-0! mt-0! ml-2! min-w-44';

  const renderOverflowItem = (place: RailPlace): ReactElement => (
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
        <span data-testid="nav-home-attention-count" className="ml-auto rounded-full bg-status-warning/16 px-1.5 py-0.5 text-3xs leading-none font-medium tabular-nums text-status-warning">
          {String(place.attentionCount)}
        </span>
      ) : null}
      {place.isWatch ? <RailWatchLiveDot inline /> : null}
    </button>
  );

  const stopTooltipText = stop.stopping
    ? t('shell.sidebar.stopping')
    : stop.error !== null
      ? stop.hint
      : t('shell.sidebar.stopEverythingHint', { hint: stop.hint });

  return (
    <>
      <aside
        {...part('rail')}
        data-testid="app-rail"
        data-side={navSide}
        data-stop-model={stopModel}
        style={{ width: 'var(--nav-rail-width)' }}
        className={cn(
          'relative z-30 flex h-full shrink-0 flex-col items-center gap-2 border-sidebar-border bg-sidebar py-2 text-sidebar-foreground select-none',
          navSide === 'right' ? 'border-l' : 'border-r',
        )}
      >
        <IconContext context="nav">
          <div {...part('nav-header')} className="flex shrink-0 items-center justify-center pb-1">
            <NavBrand orientation="vertical" compact />
          </div>

          <nav
            ref={navRef}
            aria-label={t('shell.sidebar.primary')}
            onKeyDown={(e): void => {
              const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[data-rail-item="true"]'));
              moveRovingFocus(e, items, 'ArrowDown', 'ArrowUp', true);
            }}
            className="relative flex min-h-0 w-full flex-1 flex-col items-center gap-1 px-1.5"
          >
            {/* Off-screen measurement column so growing height restores overflowed rail items without flicker. */}
            <div ref={measureColRef} aria-hidden="true" className="pointer-events-none invisible absolute inset-x-1.5 top-0 flex flex-col items-center gap-1 overflow-hidden">
              {places.map((p) => (
                <span key={p.key} data-rail-measure-item="true" className={itemClass(p.isActive)}>
                  {p.icon}
                  <span className="max-w-full truncate text-center">{p.label}</span>
                </span>
              ))}
              <span data-rail-measure-more="true" className={itemClass(overflowHasActive)}>
                <Icon name={navSide === 'right' ? 'chevron-left' : 'chevron-right'} className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span className="max-w-full truncate text-center">{t('shell.nav.more')}</span>
              </span>
            </div>

            {visiblePlaces.map((place) => (
              <button
                key={place.key}
                type="button"
                data-rail-item="true"
                data-nav-focus-target="true"
                data-testid={place.testId}
                title={place.label}
                {...(place.isActive ? { 'aria-current': 'page' as const } : {})}
                {...part('nav-item', { variant: 'rail', state: { current: place.isActive, attention: place.attentionCount > 0 } })}
                onClick={place.onSelect}
                className={itemClass(place.isActive)}
              >
                {place.icon}
                <span className="max-w-full truncate text-center">{place.label}</span>
                {place.attentionCount > 0 ? (
                  <span
                    data-testid="nav-home-attention-count"
                    aria-label={t('shell.sidebar.needYou', { count: place.attentionCount })}
                    className="absolute top-1 right-1 rounded-full bg-status-warning/16 px-1 py-0.5 text-4xs leading-none font-medium tabular-nums text-status-warning"
                  >
                    {String(place.attentionCount)}
                  </span>
                ) : null}
                {place.isWatch ? <RailWatchLiveDot /> : null}
              </button>
            ))}

            {overflowPlaces.length > 0 ? (
              <DropdownMenu open={moreOpen} onOpenChange={handleMoreOpenChange} className="w-full shrink-0">
                <button
                  ref={moreTriggerRef}
                  type="button"
                  data-rail-item="true"
                  data-nav-focus-target="true"
                  data-testid="rail-more-trigger"
                  {...(overflowHasActive ? { 'data-has-current': 'true' } : {})}
                  {...part('nav-item', { variant: 'rail', state: { current: overflowHasActive, attention: overflowHasAttention } })}
                  aria-haspopup="menu"
                  aria-expanded={moreOpen}
                  aria-label={t('shell.nav.moreLabel')}
                  title={t('shell.nav.moreLabel')}
                  onClick={(): void => { setMoreOpen((open) => !open); }}
                  onKeyDown={(e): void => {
                    if (e.key === menuOpenKey && !moreOpen) {
                      e.preventDefault();
                      setMoreOpen(true);
                    }
                  }}
                  className={itemClass(overflowHasActive)}
                >
                  <Icon name={navSide === 'right' ? 'chevron-left' : 'chevron-right'} className="h-4 w-4 shrink-0" aria-hidden="true" />
                  <span className="max-w-full truncate text-center">{t('shell.nav.more')}</span>
                  {overflowHasAttention ? (
                    <span className="absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-warning ring-2 ring-sidebar" />
                  ) : null}
                </button>
                <DropdownMenuContent testId="rail-more-menu" align={navSide === 'right' ? 'end' : 'start'} className={menuPositionClass}>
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
                    {overflowRegular.map(renderOverflowItem)}
                    {overflowRegular.length > 0 && overflowPlugins.length > 0 ? <DropdownMenuSeparator /> : null}
                    {pluginPages.pages.length > 0 && overflowPlugins.length > 0 ? (
                      <>
                        <DropdownMenuLabel>{t('shell.nav.pluginPages')}</DropdownMenuLabel>
                        {overflowPlugins.map(renderOverflowItem)}
                      </>
                    ) : null}
                  </div>
                </DropdownMenuContent>
              </DropdownMenu>
            ) : null}
          </nav>

          <div className="mt-auto flex w-full shrink-0 flex-col items-center gap-1 border-t border-sidebar-border px-1.5 pt-2">
            <NavStopAlert orientation="vertical" compact stop={stop} />
            {stopModel === 'round' ? (
              <Protected level="guarded" as="span">
                <span className="flex w-full flex-col items-center gap-1">
                  <Tooltip>
                    <TooltipTrigger>
                      <Button
                        type="button"
                        variant="destructive"
                        size="icon"
                        testId="sidebar-stop-everything"
                        ariaLabel={t('shell.sidebar.stopEverything')}
                        ariaBusy={stop.stopping}
                        disabled={stop.stopping}
                        onClick={stop.stop}
                        className="relative size-11 rounded-full bg-destructive text-destructive-foreground shadow-sm hover:bg-destructive/90 active:bg-destructive/80"
                      >
                        <Icon name="octagon-x" className="h-5 w-5" aria-hidden="true" />
                        {stop.error !== null ? (
                          <span
                            data-testid="sidebar-stop-everything-error-dot"
                            aria-hidden="true"
                            className="absolute top-1.5 right-1.5 size-2 rounded-full bg-destructive-foreground ring-2 ring-destructive"
                          />
                        ) : null}
                      </Button>
                    </TooltipTrigger>
                    <TooltipContent side="top">{stopTooltipText}</TooltipContent>
                  </Tooltip>
                  <span aria-hidden="true" className="max-w-full truncate text-center text-4xs leading-tight font-medium text-destructive">
                    {t('shell.sidebar.stopEverything')}
                  </span>
                </span>
              </Protected>
            ) : (
              <span className="flex w-full flex-col items-center gap-0.5">
                <NavStopButton orientation="vertical" compact stop={stop} />
                <span aria-hidden="true" className="max-w-full truncate text-center text-4xs leading-tight font-medium text-status-error">
                  {t('shell.sidebar.stopEverything')}
                </span>
              </span>
            )}
          </div>
        </IconContext>
      </aside>

      <IconContext context="default">
        <NavPluginPageDialog dialog={pluginPages} />
      </IconContext>
    </>
  );
}
