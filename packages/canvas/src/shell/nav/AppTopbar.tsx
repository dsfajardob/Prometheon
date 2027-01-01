import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { ProjectId } from '@prometheon/contracts';
import {
  APP_PAGES, selectAttentionCount, useAttentionStore, useNavigationStore,
  useProjectStore,
} from '@prometheon/domain';
import type { PlanMeterClient } from '@prometheon/domain';
import {
  Button, DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuSeparator,
  Icon, IconContext, Popover, PopoverContent, PopoverTrigger, cn, part, useI18n,
} from '@prometheon/ui';
import type { AppSidebarProps } from '../../AppSidebar';
import { PlanMeterStrip } from '../../plans/PlanMeterStrip';
import { TOP_FOOTER_WRAP_CLASS, resolveNavPlanMeterClient } from './AppContextBar';
import { NavBrand } from './NavBrand';
import { NavAgentLibrary, NavFlows, NavShowArchived } from './NavFlows';
import { NavFooterActions } from './NavFooterActions';
import { NavPluginPageDialog } from './NavPluginPages';
import { NavProjects, useOpenProject, useProjectTriggers } from './NavProjects';
import { OpenSessionHeading, useOpenSession } from './OpenSessionHeading';
import { getNavPageMeta, goToNavPage, useNavSection, useWorkGoesOn } from './navPageMeta';
import { moveRovingFocus } from './rovingFocus';
import { usePluginPageDialog } from './usePluginPageDialog';
import { useStopEverything } from './useStopEverything';

const TAB_GAP_PX = 4;
const DEFAULT_MORE_WIDTH_PX = 76;

const TAB_BASE =
  'relative isolate inline-flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-mid whitespace-nowrap transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40';
const TAB_ACTIVE = 'bg-primary/14 font-medium text-foreground [&>svg]:text-primary';
const TAB_IDLE = 'text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground';

const noop = (): void => undefined;

/**
 * Pure overflow calculation for the top bar's places. Returns how many leading items fit inside
 * `availableWidth`; when all fit, returns `itemWidths.length` (no "More" trigger needed).
 */
export function computeVisibleNavCount(
  availableWidth: number,
  itemWidths: readonly number[],
  moreWidth: number,
  gapPx: number = TAB_GAP_PX,
): number {
  const total = itemWidths.length;
  if (total === 0 || availableWidth <= 0) return total;
  let allWidth = 0;
  for (let i = 0; i < total; i += 1) allWidth += (i === 0 ? 0 : gapPx) + (itemWidths[i] ?? 0);
  if (allWidth <= availableWidth) return total;

  let used = 0;
  let visible = 0;
  for (let i = 0; i < total; i += 1) {
    const nextUsed = (i === 0 ? 0 : used + gapPx) + (itemWidths[i] ?? 0);
    if (nextUsed + gapPx + moreWidth <= availableWidth) {
      used = nextUsed;
      visible = i + 1;
    } else {
      break;
    }
  }
  return visible;
}

function measureWidth(el: HTMLElement): number {
  const w = el.getBoundingClientRect().width;
  return w > 0 ? Math.ceil(w) : el.offsetWidth;
}

// Isolated subscriber so run telemetry and session updates never re-render the top bar shell.
function TopbarSessionsLiveDot(): ReactElement | null {
  const isRunning = useWorkGoesOn();
  const { t } = useI18n();
  if (!isRunning) return null;
  return (
    <span
      data-testid="nav-sessions-live-dot"
      aria-label={t('shell.sidebar.runActive')}
      className="h-2 w-2 shrink-0 rounded-full bg-status-success animate-pulse"
    />
  );
}

interface TopbarPlace {
  readonly key: string;
  readonly kind: 'page' | 'plugin';
  readonly label: string;
  readonly testId: string;
  readonly icon: ReactElement;
  readonly isActive: boolean;
  readonly attentionCount: number;
  readonly isSessions: boolean;
  readonly onSelect: () => void;
}

/**
 * The `topbar` navigation (`nav.model: topbar`, spec §3.4): brand mark, primary and plugin pages
 * as tabs with a measured "More" overflow menu, the open session (dot, name, live duration), the
 * project/flows/library popover, the compact plan meter, Stop everything and the footer actions.
 */
export function AppTopbar(props: AppSidebarProps): ReactElement {
  const {
    savedFlows, activeFlowId, onSelectFlow, onSelectWorkspaceProject,
    onAddProject, onOpenAgentLibrary, spec002Client, recoveryClient, pluginsClient,
  } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((s) => s.activePage);
  const section = useNavSection();
  const activeSessionId = useNavigationStore((s) => s.activeSessionId);
  const attentionCount = useAttentionStore(selectAttentionCount);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const openSession = useOpenSession();

  const planMeterClient = useMemo<PlanMeterClient | null>(
    () => resolveNavPlanMeterClient(props.planMeterClient, spec002Client),
    [props.planMeterClient, spec002Client],
  );
  const pluginPages = usePluginPageDialog(pluginsClient);
  const stop = useStopEverything(recoveryClient);
  const openProject = useOpenProject(onSelectWorkspaceProject, spec002Client);
  const projectTriggers = useProjectTriggers(props.triggersClient);

  const [searchQuery, setSearchQuery] = useState<string>('');
  const [projectPanelOpen, setProjectPanelOpen] = useState<boolean>(false);
  const [moreOpen, setMoreOpen] = useState<boolean>(false);
  const [openedForNavKey, setOpenedForNavKey] = useState<string>(`${activePage}:${activeSessionId ?? ''}`);
  const currentNavKey = `${activePage}:${activeSessionId ?? ''}`;
  if (openedForNavKey !== currentNavKey) {
    setOpenedForNavKey(currentNavKey);
    if (projectPanelOpen) setProjectPanelOpen(false);
  }

  const activeProject = useMemo(() => projects.find((p) => p.id === activeProjectId) ?? null, [projects, activeProjectId]);

  const places = useMemo<readonly TopbarPlace[]>(() => [
    ...APP_PAGES.map((page): TopbarPlace => {
      const meta = getNavPageMeta(page);
      return {
        key: `page:${page}`, kind: 'page', label: t(meta.label), testId: meta.testId,
        icon: meta.icon, isActive: section === page, attentionCount: page === 'home' ? attentionCount : 0,
        isSessions: page === 'sessions',
        onSelect: (): void => { goToNavPage(page, openProject); },
      };
    }),
    ...pluginPages.pages.map(({ entry, surface }): TopbarPlace => ({
      key: `plugin:${entry.manifest.plugin_id}/${surface.id}`, kind: 'plugin', label: surface.title,
      testId: `nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`,
      icon: <Icon name="puzzle" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      isActive: pluginPages.shown?.entry.manifest.plugin_id === entry.manifest.plugin_id && pluginPages.shown.surface.id === surface.id,
      attentionCount: 0, isSessions: false,
      onSelect: (): void => { pluginPages.open(entry.manifest.plugin_id, surface.id); },
    })),
  ], [section, attentionCount, openProject, pluginPages, t]);

  const navRef = useRef<HTMLElement>(null);
  const measureRowRef = useRef<HTMLDivElement>(null);
  const moreTriggerRef = useRef<HTMLButtonElement>(null);
  const [visibleCount, setVisibleCount] = useState<number>(places.length);

  const recomputeOverflow = useCallback((): void => {
    const navEl = navRef.current;
    const measureRow = measureRowRef.current;
    if (navEl === null || measureRow === null) { setVisibleCount(places.length); return; }
    const available = Math.floor(navEl.getBoundingClientRect().width || navEl.clientWidth);
    const widths = Array.from(measureRow.querySelectorAll<HTMLElement>('[data-topbar-measure-item="true"]')).map(measureWidth);
    if (available <= 0 || widths.every((w) => w <= 0)) { setVisibleCount(places.length); return; }
    const moreEl = measureRow.querySelector<HTMLElement>('[data-topbar-measure-more="true"]');
    const moreW = moreEl !== null ? measureWidth(moreEl) : DEFAULT_MORE_WIDTH_PX;
    const next = computeVisibleNavCount(available, widths, moreW > 0 ? moreW : DEFAULT_MORE_WIDTH_PX, TAB_GAP_PX);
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
    return (): void => { observer?.disconnect(); window.removeEventListener('resize', recomputeOverflow); };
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

  const handleOpenProject = (projectId: ProjectId | null): void => { setProjectPanelOpen(false); openProject(projectId); };
  const handleOpenAllProjects = (): void => {
    setProjectPanelOpen(false);
    openProject(null);
    useNavigationStore.getState().setActivePage('projects');
  };
  const handleAddProject = (): void => {
    setProjectPanelOpen(false);
    if (onAddProject !== undefined) { onAddProject(); return; }
    openProject(null);
  };
  const handleSelectFlow = (flowId: typeof activeFlowId): void => { setProjectPanelOpen(false); onSelectFlow(flowId); };
  const handleOpenLibrary = (): void => {
    setProjectPanelOpen(false);
    if (onOpenAgentLibrary !== undefined) { onOpenAgentLibrary(); return; }
    useNavigationStore.getState().setActivePage('agents');
  };

  const renderOverflowItem = (place: TopbarPlace): ReactElement => (
    <button
      key={place.key} type="button" role="menuitem" data-testid={place.testId}
      {...part('menu-item', { tone: 'neutral', state: place.isActive ? 'checked' : undefined })}
      {...(place.isActive ? { 'aria-current': 'page' as const } : {})}
      onClick={(): void => {
        // Focus the trigger before closing/opening a dialog so focus returns cleanly on close.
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
      {place.isSessions ? <TopbarSessionsLiveDot /> : null}
    </button>
  );

  const projectLabel = activeProject !== null ? activeProject.name : t('shell.contextBar.project');
  const projectTitle = activeProject !== null ? t('shell.contextBar.projectNamed', { name: activeProject.name }) : t('shell.contextBar.noProject');

  return (
    <header
      {...part('nav', { variant: 'topbar' })}
      data-testid="app-topbar"
      style={{ height: 'var(--nav-bar-height)' }}
      className="relative z-30 isolate flex w-full shrink-0 items-center gap-2 border-b border-sidebar-border bg-sidebar px-3 text-sidebar-foreground select-none"
    >
      <IconContext context="nav">
        <div {...part('nav-header')} className="flex shrink-0 items-center pr-1">
          <NavBrand orientation="horizontal" compact={false} />
        </div>

        <nav
          ref={navRef}
          aria-label={t('shell.sidebar.primary')}
          onKeyDown={(e): void => {
            const tabs = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[data-topbar-tab="true"]'));
            moveRovingFocus(e, tabs, 'ArrowRight', 'ArrowLeft', true);
          }}
          className="relative flex min-w-0 flex-1 items-center gap-1"
        >
          {/* Off-screen measurement strip so widening restores overflowed tabs without flicker. */}
          <div ref={measureRowRef} aria-hidden="true" className="pointer-events-none invisible absolute inset-x-0 top-0 flex items-center gap-1 overflow-hidden whitespace-nowrap">
            {places.map((p) => (
              <span key={p.key} data-topbar-measure-item="true" className={TAB_BASE}>
                {p.icon}
                <span>{p.label}</span>
                {p.attentionCount > 0 ? <span className="px-1.5 py-0.5 text-3xs leading-none tabular-nums">{String(p.attentionCount)}</span> : null}
              </span>
            ))}
            <span data-topbar-measure-more="true" className={TAB_BASE}>
              <span>{t('shell.nav.more')}</span>
              <Icon name="chevron-down" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            </span>
          </div>

          {visiblePlaces.map((place) => (
            <button
              key={place.key} type="button" data-topbar-tab="true" data-nav-focus-target="true"
              {...part('nav-item', { variant: 'topbar', state: { current: place.isActive, attention: place.attentionCount > 0 } })}
              data-testid={place.testId} title={place.label} onClick={place.onSelect}
              className={cn(TAB_BASE, place.isActive ? TAB_ACTIVE : TAB_IDLE)}
              {...(place.isActive ? { 'aria-current': 'page' as const } : {})}
            >
              {place.icon}
              <span>{place.label}</span>
              {place.attentionCount > 0 ? (
                <span {...part('badge', { tone: 'warning' })} data-testid="nav-home-attention-count" className="rounded-full bg-status-warning/16 px-1.5 py-0.5 text-3xs leading-none font-medium tabular-nums text-foreground ring-1 ring-inset ring-status-warning/60">
                  {String(place.attentionCount)}
                </span>
              ) : null}
              {place.isSessions ? <TopbarSessionsLiveDot /> : null}
            </button>
          ))}

          {overflowPlaces.length > 0 ? (
            <DropdownMenu open={moreOpen} onOpenChange={handleMoreOpenChange}>
              <button
                ref={moreTriggerRef}
                type="button" data-topbar-tab="true" data-nav-focus-target="true" data-testid="topbar-more-trigger"
                {...(overflowHasActive ? { 'data-has-current': 'true' } : {})}
                {...part('nav-item', { variant: 'topbar', state: { current: overflowHasActive, attention: overflowHasAttention } })}
                aria-haspopup="menu" aria-expanded={moreOpen} aria-label={t('shell.nav.moreLabel')} title={t('shell.nav.moreLabel')}
                onClick={(): void => { setMoreOpen((open) => !open); }}
                className={cn(TAB_BASE, overflowHasActive ? TAB_ACTIVE : TAB_IDLE)}
              >
                <span>{t('shell.nav.more')}</span>
                <Icon name="chevron-down" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              </button>
              <DropdownMenuContent testId="topbar-more-menu" align="end" className="min-w-44">
                <div
                  role="menu" aria-label={t('shell.nav.moreLabel')} className="flex flex-col gap-0.5"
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
                  {overflowPlugins.length > 0 ? (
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

        {openSession !== null ? (
          <OpenSessionHeading session={openSession} testIdPrefix="topbar" className="max-w-64 shrink text-mid font-medium" />
        ) : null}

        <Popover open={projectPanelOpen} onOpenChange={setProjectPanelOpen} className="shrink-0">
          <PopoverTrigger variant="secondary" testId="topbar-project-trigger" ariaLabel={projectTitle} className="max-w-44 shrink-0">
            <Icon name="folder-git-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">{projectLabel}</span>
            <Icon name="chevron-down" className="h-3 w-3 shrink-0 opacity-70" aria-hidden="true" />
          </PopoverTrigger>
          <PopoverContent align="end" testId="topbar-project-panel" className="w-80 p-0">
            <section data-testid="workspace-project-switcher" aria-label={t('shell.sidebar.projectsAndFlows')} className="prometheon-sidebar-scroll max-h-[70vh] space-y-px overflow-y-auto p-2 text-sidebar-foreground">
              <NavProjects orientation="vertical" compact={false} query={searchQuery} onQueryChange={setSearchQuery} flowCount={savedFlows.length} triggers={projectTriggers} onOpenProject={handleOpenProject} onAddProject={handleAddProject} onExpand={noop} />
              <div className="my-1.5 flex items-center gap-1.5 border-y border-border py-1.5">
                <Button type="button" variant="ghost" size="sm" testId="topbar-all-projects-button" className="flex-1 justify-start" onClick={handleOpenAllProjects}>
                  <Icon name="folder-git-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span>{t('shell.contextBar.allProjects')}</span>
                </Button>
                <Button type="button" variant="secondary" size="sm" testId="topbar-new-project-button" onClick={handleAddProject}>
                  <Icon name="folder-plus" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span>{t('shell.contextBar.newProject')}</span>
                </Button>
              </div>
              <NavAgentLibrary orientation="vertical" compact={false} onOpenAgentLibrary={handleOpenLibrary} />
              <NavFlows orientation="vertical" compact={false} savedFlows={savedFlows} activeFlowId={activeFlowId} onSelectFlow={handleSelectFlow} query={searchQuery} />
              <NavShowArchived orientation="vertical" compact={false} savedFlows={savedFlows} />
            </section>
          </PopoverContent>
        </Popover>

        <div className="flex shrink-0 flex-col justify-center [&>button]:mx-0 [&>button]:w-12">
          <PlanMeterStrip client={planMeterClient} compact />
        </div>

        <div className={TOP_FOOTER_WRAP_CLASS}>
          <NavFooterActions orientation="horizontal" compact menuSide="below" stop={stop} />
        </div>
      </IconContext>

      <IconContext context="default">
        <NavPluginPageDialog dialog={pluginPages} />
      </IconContext>
    </header>
  );
}
