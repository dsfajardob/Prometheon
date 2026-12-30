import { useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowId, FlowSummary, ProjectId } from '@prometheon/contracts';
import {
  SIDEBAR_WIDTH_MAX_PX,
  SIDEBAR_WIDTH_MIN_PX,
  createPlanMeterClient,
  useNavigationStore,
} from '@prometheon/domain';
import type { PlanMeterClient, PluginsApiClient, RecoveryClient, Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import { Icon, IconContext, cn, part, useI18n, useThemeSlot } from '@prometheon/ui';
import { resolveApiBaseUrl } from './origin';
import { PlanMeterStrip } from './plans/PlanMeterStrip';
import { NavBrand } from './shell/nav/NavBrand';
import { NavAgentLibrary, NavFlows, NavShowArchived } from './shell/nav/NavFlows';
import { NavFooterActions } from './shell/nav/NavFooterActions';
import { NavPluginPageDialog, NavPluginPages } from './shell/nav/NavPluginPages';
import { NavPrimaryItems } from './shell/nav/NavPrimaryItems';
import { NavProjects, useOpenProject, useProjectTriggers } from './shell/nav/NavProjects';
import { usePluginPageDialog } from './shell/nav/usePluginPageDialog';
import { useStopEverything } from './shell/nav/useStopEverything';

export interface AppSidebarProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly activeFlowId: FlowId;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject?: (projectId: ProjectId | null) => void;
  /** Opens the folder explorer (native OS dialog or FolderPickerModal) to create or open a project. */
  readonly onAddProject?: (() => void) | undefined;
  /** Opens the shell-level New Session modal (used by `AppDock` quick-create). */
  readonly onNewSession?: (() => void) | undefined;
  /** Navigates to Agents and opens the create-agent editor (used by `AppDock` quick-create). */
  readonly onNewAgent?: (() => void) | undefined;
  readonly onOpenAgentLibrary?: () => void;
  readonly spec002Client?: Spec002ApiClient | undefined;
  /** Where Stop everything goes; by default the session store's client, else the daemon here. */
  readonly recoveryClient?: RecoveryClient | undefined;
  /** Reads which plugins are on in the open project, for the plugin pages listed. */
  readonly pluginsClient?: PluginsApiClient | undefined;
  /** The plan windows of the meter strip; by default the daemon here when a daemon client is given. */
  readonly planMeterClient?: PlanMeterClient | null | undefined;
  /** Reads an expanded project's triggers; by default the session store's client. */
  readonly triggersClient?: Pick<Spec003ApiClient, 'listProjectTriggers'> | undefined;
}

const RESIZE_STEP_PX = 16;

/** The sidebar's fold button: `[` folds the sidebar and leaves the focus here, as a click does. */
export const SIDEBAR_TOGGLE_ID = 'app-sidebar-toggle';

/** `[`: folds or opens the sidebar and puts the focus on its fold button. */
export function toggleSidebarFromKeyboard(): void {
  useNavigationStore.getState().toggleSidebar();
  document.getElementById(SIDEBAR_TOGGLE_ID)?.focus();
}

/**
 * The `sidebar` navigation: today's column, resizable and collapsible. It owns only the width,
 * the fold and the resize; what it lists are the sections of `shell/nav/`.
 */
export function AppSidebar(props: AppSidebarProps): ReactElement {
  const {
    savedFlows,
    activeFlowId,
    onSelectFlow,
    onSelectWorkspaceProject,
    onAddProject,
    onOpenAgentLibrary,
    spec002Client,
    recoveryClient,
    pluginsClient,
  } = props;
  const { t } = useI18n();

  const sidebarCollapsed = useNavigationStore(
    (state) => state.sidebarCollapsed,
  );
  // Without a daemon client (tests, an offline page) the strip reads nothing.
  const planMeterClient = useMemo<PlanMeterClient | null>(
    () => props.planMeterClient ?? (spec002Client === undefined ? null : createPlanMeterClient(resolveApiBaseUrl())),
    [props.planMeterClient, spec002Client],
  );
  const pluginPages = usePluginPageDialog(pluginsClient);
  const stop = useStopEverything(recoveryClient);
  const openProject = useOpenProject(onSelectWorkspaceProject, spec002Client);
  const projectTriggers = useProjectTriggers(props.triggersClient);
  // Kept here, not in the list, so a fold and an unfold leave the search as it was.
  const [searchQuery, setSearchQuery] = useState<string>('');
  const sidebarWidthPx = useNavigationStore((state) => state.sidebarWidthPx);
  const navSide = useThemeSlot('nav.side');
  const isRight = navSide === 'right';
  const [dragging, setDragging] = useState(false);

  const layout = { orientation: 'vertical', compact: sidebarCollapsed } as const;
  const listLayout = { orientation: 'vertical', compact: false } as const;
  const projectList = {
    orientation: 'vertical', query: searchQuery, onQueryChange: setSearchQuery, flowCount: savedFlows.length,
    triggers: projectTriggers, onOpenProject: openProject, onAddProject,
    onExpand: (): void => { useNavigationStore.getState().setSidebarCollapsed(false); },
  } as const;

  const drag = useRef<{ readonly startX: number; readonly startWidth: number } | null>(null);
  // A drag saves the width once, when it ends, not at every pointer move.
  const endDrag = (): void => {
    if (drag.current === null) return;
    drag.current = null;
    setDragging(false);
    useNavigationStore.getState().setSidebarWidth(useNavigationStore.getState().sidebarWidthPx);
  };

  return (
    <aside
      {...part('nav', { variant: 'sidebar' })}
      data-testid="app-sidebar"
      data-collapsed={sidebarCollapsed ? 'true' : 'false'}
      data-side={navSide}
      className={cn(
        'flex h-full shrink-0 flex-col border-sidebar-border bg-sidebar text-sidebar-foreground select-none',
        isRight ? 'border-l' : 'border-r',
        sidebarCollapsed ? 'w-14 transition-[width] duration-150' : 'relative',
      )}
      {...(sidebarCollapsed ? {} : { style: { width: `${String(sidebarWidthPx)}px` } })}
    >
      {sidebarCollapsed ? null : (
        <div
          role="separator" aria-orientation="vertical" aria-label={t('shell.sidebar.width')} tabIndex={0} data-testid="sidebar-resize-handle"
          {...part('resize-handle', { variant: 'vertical', state: dragging ? 'dragging' : undefined })}
          aria-valuemin={SIDEBAR_WIDTH_MIN_PX} aria-valuemax={SIDEBAR_WIDTH_MAX_PX} aria-valuenow={sidebarWidthPx}
          onPointerDown={(event): void => {
            drag.current = { startX: event.clientX, startWidth: sidebarWidthPx };
            setDragging(true);
            event.currentTarget.setPointerCapture?.(event.pointerId);
          }}
          onPointerMove={(event): void => {
            const start = drag.current;
            if (start !== null) {
              const delta = isRight ? start.startX - event.clientX : event.clientX - start.startX;
              useNavigationStore.getState().setSidebarWidth(start.startWidth + delta, false);
            }
          }}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          onKeyDown={(event): void => {
            const rawStep = event.key === 'ArrowRight' ? RESIZE_STEP_PX : event.key === 'ArrowLeft' ? -RESIZE_STEP_PX : 0;
            if (rawStep === 0) return;
            event.preventDefault();
            useNavigationStore.getState().setSidebarWidth(sidebarWidthPx + (isRight ? -rawStep : rawStep));
          }}
          className={cn(
            'absolute inset-y-0 z-10 w-2 cursor-col-resize transition-colors hover:bg-ring/20 focus-visible:bg-ring/40 focus-visible:outline-none',
            isRight ? 'left-0' : 'right-0',
          )}
        />
      )}
      {/* Top Header */}
      <IconContext context="nav">
      <div
        {...part('nav-header')}
        className={
          sidebarCollapsed
            ? 'flex h-12 shrink-0 items-center justify-center px-2'
            : isRight
              ? 'flex h-12 shrink-0 flex-row-reverse items-center justify-between pr-3 pl-2'
              : 'flex h-12 shrink-0 items-center justify-between pr-2 pl-3'
        }
      >
        {!sidebarCollapsed ? <NavBrand {...listLayout} /> : null}

        <button
          type="button"
          id={SIDEBAR_TOGGLE_ID}
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          data-testid="sidebar-toggle"
          aria-label={t(sidebarCollapsed ? 'shell.sidebar.expand' : 'shell.sidebar.collapse')}
          title={t(sidebarCollapsed ? 'shell.sidebar.expand' : 'shell.sidebar.collapse')}
          onClick={(): void => {
            useNavigationStore.getState().toggleSidebar();
          }}
          className="inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        >
          {sidebarCollapsed ? (
            <Icon name="panel-left-open" className={cn('h-4 w-4', isRight ? '-scale-x-100' : undefined)} aria-hidden="true" />
          ) : (
            <Icon name="panel-left-close" className={cn('h-4 w-4', isRight ? '-scale-x-100' : undefined)} aria-hidden="true" />
          )}
        </button>
      </div>

      {sidebarCollapsed ? (
        <div
          data-testid="sidebar-collapsed-scroll"
          className="prometheon-sidebar-scroll flex min-h-0 flex-1 flex-col overflow-x-hidden overflow-y-auto"
        >
          {/* Primary Navigation */}
          <nav aria-label={t('shell.sidebar.primary')} className="shrink-0 space-y-px px-2 pt-1 pb-2">
            <NavPrimaryItems {...layout} onOpenProject={openProject} />
            <NavPluginPages {...layout} dialog={pluginPages} />
          </nav>

          {/* Compact project expand button stays inside the scrollable rail so short viewports never collide with PlanMeterStrip. */}
          <section
            data-testid="workspace-project-switcher"
            aria-label={t('shell.sidebar.projectsAndFlows')}
            className="flex shrink-0 flex-col pb-2"
          >
            <NavProjects {...projectList} compact />
          </section>
        </div>
      ) : (
        <>
          {/* Primary Navigation */}
          <nav aria-label={t('shell.sidebar.primary')} className="shrink-0 space-y-px px-2 pt-1 pb-2">
            <NavPrimaryItems {...layout} onOpenProject={openProject} />
            <NavPluginPages {...layout} dialog={pluginPages} />
          </nav>

          {/* One project list: each row opens its project, and expands to its sessions and triggers; flows below. */}
          <section
            data-testid="workspace-project-switcher"
            aria-label={t('shell.sidebar.projectsAndFlows')}
            className="flex min-h-0 flex-1 flex-col"
          >
            <div className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-px overflow-y-auto px-2 pt-3 pb-3">
              <NavProjects {...projectList} compact={false} />
              <NavAgentLibrary {...listLayout} onOpenAgentLibrary={onOpenAgentLibrary} />
              <NavFlows {...listLayout} savedFlows={savedFlows} activeFlowId={activeFlowId} onSelectFlow={onSelectFlow} query={searchQuery} />
              <NavShowArchived {...listLayout} savedFlows={savedFlows} />
            </div>
          </section>
        </>
      )}

      <PlanMeterStrip client={planMeterClient} compact={sidebarCollapsed} />

      {/* Sidebar footer: Stop everything, the local server, Plans, Help, Theme and Settings */}
      <NavFooterActions {...layout} stop={stop} />
      </IconContext>

      <IconContext context="default">
        <NavPluginPageDialog dialog={pluginPages} />
      </IconContext>
    </aside>
  );
}
