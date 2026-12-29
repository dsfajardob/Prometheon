import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { ProjectId } from '@prometheon/contracts';
import { createPlanMeterClient, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { PlanMeterClient, Spec002ApiClient } from '@prometheon/domain';
import { Button, Icon, IconContext, Popover, PopoverContent, PopoverTrigger, part, useI18n } from '@prometheon/ui';
import type { AppSidebarProps } from '../../AppSidebar';
import { SidebarFooter } from '../../SidebarFooter';
import { resolveApiBaseUrl } from '../../origin';
import { PlanMeterStrip } from '../../plans/PlanMeterStrip';
import { NavAgentLibrary, NavFlows, NavShowArchived } from './NavFlows';
import { NavFooterActions } from './NavFooterActions';
import { NavProjects, useOpenProject, useProjectTriggers } from './NavProjects';
import { getNavPageMeta } from './navPageMeta';
import { useStopEverything } from './useStopEverything';

export interface AppContextBarProps extends AppSidebarProps {
  /** Omits Stop everything when paired with a rail that draws Stop everything at its own foot. */
  readonly hideStop?: boolean | undefined;
}

/** Opens the Help menu downward and right-aligned when `NavFooterActions` sits in a top bar. */
export const TOP_FOOTER_WRAP_CLASS: string =
  'flex shrink-0 items-center [&_[data-testid=nav-help-menu-content]]:top-full! [&_[data-testid=nav-help-menu-content]]:bottom-auto! [&_[data-testid=nav-help-menu-content]]:right-0! [&_[data-testid=nav-help-menu-content]]:left-auto! [&_[data-testid=nav-help-menu-content]]:mt-1.5! [&_[data-testid=nav-help-menu-content]]:mb-0!';

export function resolveNavPlanMeterClient(
  planMeterClient: PlanMeterClient | null | undefined,
  spec002Client: Spec002ApiClient | undefined,
): PlanMeterClient | null {
  if (planMeterClient !== undefined) return planMeterClient;
  return spec002Client === undefined ? null : createPlanMeterClient(resolveApiBaseUrl());
}

const noop = (): void => undefined;

/**
 * Top context bar for `rail` and `dock`: screen title, project switcher, saved flows, agent
 * library, compact plan meter, Stop everything and footer actions, using the NAV-01 sections.
 */
export function AppContextBar(props: AppContextBarProps): ReactElement {
  const {
    savedFlows, activeFlowId, onSelectFlow, onSelectWorkspaceProject,
    onOpenAgentLibrary, spec002Client, recoveryClient, hideStop = false,
  } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((s) => s.activePage);
  const activeSessionId = useNavigationStore((s) => s.activeSessionId);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const sessions = useSessionStore((s) => s.sessions);

  const planMeterClient = useMemo<PlanMeterClient | null>(
    () => resolveNavPlanMeterClient(props.planMeterClient, spec002Client),
    [props.planMeterClient, spec002Client],
  );
  const stop = useStopEverything(recoveryClient);
  const openProject = useOpenProject(onSelectWorkspaceProject, spec002Client);
  const projectTriggers = useProjectTriggers(props.triggersClient);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [projectOpen, setProjectOpen] = useState<boolean>(false);
  const [flowsOpen, setFlowsOpen] = useState<boolean>(false);
  const [openedForSession, setOpenedForSession] = useState<string | null>(activeSessionId);
  if (openedForSession !== activeSessionId) {
    setOpenedForSession(activeSessionId);
    if (projectOpen) setProjectOpen(false);
    if (flowsOpen) setFlowsOpen(false);
  }

  const activeProject = useMemo(() => projects.find((p) => p.id === activeProjectId) ?? null, [projects, activeProjectId]);
  const activeSession = useMemo(
    () => (activeSessionId === null ? null : sessions.find((s) => s.id === activeSessionId) ?? null),
    [sessions, activeSessionId],
  );
  const pageLabel = t(getNavPageMeta(activePage).label);
  const screenTitle = activeSession?.title ?? (activePage === 'home' && activeProject !== null ? activeProject.name : pageLabel);
  const projectLabel = activeProject !== null ? activeProject.name : t('shell.contextBar.project');
  const projectTitle = activeProject !== null ? t('shell.contextBar.projectNamed', { name: activeProject.name }) : t('shell.contextBar.noProject');

  const handleOpenProject = (projectId: ProjectId | null): void => { setProjectOpen(false); openProject(projectId); };
  const handleSelectFlow = (flowId: typeof activeFlowId): void => { setFlowsOpen(false); onSelectFlow(flowId); };

  return (
    <header
      {...part('context-bar')}
      data-testid="app-context-bar"
      aria-label={t('shell.contextBar.label')}
      style={{ height: 'var(--nav-bar-height)' }}
      className="relative z-30 isolate flex w-full min-w-0 shrink-0 items-center gap-1.5 border-b border-sidebar-border bg-sidebar px-2 text-sidebar-foreground select-none min-[860px]:gap-2 min-[860px]:px-3"
    >
      <IconContext context="nav">
        <span data-testid="context-bar-title" className="min-w-16 flex-1 truncate text-mid font-semibold tracking-tight text-foreground">
          {screenTitle}
        </span>

        <Popover open={projectOpen} onOpenChange={setProjectOpen} className="shrink-0">
          <PopoverTrigger variant="secondary" testId="context-bar-project-trigger" ariaLabel={projectTitle} className="max-w-28 shrink-0 md:max-w-44">
            <Icon name="folder-git-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">{projectLabel}</span>
            <Icon name="chevron-down" className="h-3 w-3 shrink-0 opacity-70" aria-hidden="true" />
          </PopoverTrigger>
          <PopoverContent align="end" testId="context-bar-project-panel" className="w-80 p-0">
            <section data-testid="workspace-project-switcher" aria-label={t('shell.sidebar.projects')} className="prometheon-sidebar-scroll max-h-[70vh] space-y-px overflow-y-auto p-2 text-sidebar-foreground">
              <NavProjects orientation="vertical" compact={false} query={searchQuery} onQueryChange={setSearchQuery} flowCount={savedFlows.length} triggers={projectTriggers} onOpenProject={handleOpenProject} onExpand={noop} />
              <NavShowArchived orientation="vertical" compact={false} savedFlows={savedFlows} />
            </section>
          </PopoverContent>
        </Popover>

        <Popover open={flowsOpen} onOpenChange={setFlowsOpen} className="shrink-0">
          <PopoverTrigger variant="ghost" testId="context-bar-flows-trigger" ariaLabel={t('shell.contextBar.flows')} className="shrink-0">
            <Icon name="git-branch" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span className="hidden min-[860px]:inline">{t('shell.contextBar.flows')}</span>
            <Icon name="chevron-down" className="h-3 w-3 shrink-0 opacity-70" aria-hidden="true" />
          </PopoverTrigger>
          <PopoverContent align="end" testId="context-bar-flows-panel" className="w-72 p-0">
            <section aria-label={t('shell.contextBar.flows')} className="prometheon-sidebar-scroll max-h-[70vh] space-y-px overflow-y-auto p-2 text-sidebar-foreground">
              {savedFlows.length > 0 ? (
                <NavFlows orientation="vertical" compact={false} savedFlows={savedFlows} activeFlowId={activeFlowId} onSelectFlow={handleSelectFlow} query="" />
              ) : (
                <Button type="button" variant="ghost" size="sm" className="w-full justify-start" onClick={(): void => { setFlowsOpen(false); useNavigationStore.getState().setActivePage('flows'); }}>
                  <Icon name="git-branch" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span>{t('shell.page.flows')}</span>
                </Button>
              )}
              <NavShowArchived orientation="vertical" compact={false} savedFlows={savedFlows} />
            </section>
          </PopoverContent>
        </Popover>

        <div className="shrink-0">
          <NavAgentLibrary orientation="horizontal" compact={false} onOpenAgentLibrary={onOpenAgentLibrary} />
        </div>

        <div className="flex shrink-0 flex-col justify-center [&>button]:mx-0 [&>button]:w-12">
          <PlanMeterStrip client={planMeterClient} compact />
        </div>

        <div className={TOP_FOOTER_WRAP_CLASS}>
          {hideStop ? <SidebarFooter compact={false} /> : <NavFooterActions orientation="horizontal" compact stop={stop} />}
        </div>
      </IconContext>
    </header>
  );
}
