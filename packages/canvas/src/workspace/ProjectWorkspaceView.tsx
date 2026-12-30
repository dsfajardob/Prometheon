import { Suspense, lazy, useDeferredValue, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ChosenBranch,
  AgentProfile,
  FlowGraph,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  Session,
  SessionId,
  SessionViewTab,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import { PROJECT_WORKSPACE_TABS, createRetentionApiClient, useProjectStore } from '@prometheon/domain';
import { ProjectConsumptionNumbers } from '../dashboard/dashboardLinks';
import type {
  ArtDirectionApiClient,
  EstimateApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  LibraryApiClient,
  OverridesApiClient,
  ProjectWorkspaceTab,
  Spec002ApiClient,
  ContextFilesApiClient,
  Spec003ApiClient,
  RetentionApiClient,
} from '@prometheon/domain';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  part,
  useI18n,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { RenameField } from '../settings/RenameField';
import type { AgentsTabProps } from './AgentsTab';
import type { FlowsTabProps } from './FlowsTab';
import { FolderUnavailableNote } from './FolderUnavailableNote';
import type { FoldersTabProps } from './FoldersTab';
import type { InstructionTabProps } from './InstructionTab';
import type { SpecsTabProps } from './SpecsTab';
import { getPrimaryFolder } from './shared';

const loadProjectOverviewTab = () => import('../projects/ProjectOverviewTab').then((m) => ({ default: m.ProjectOverviewTab }));
const loadProjectSessionsTab = () => import('./ProjectSessionsTab').then((m) => ({ default: m.ProjectSessionsTab }));
const loadProjectDashboardTab = () => import('./ProjectDashboardTab').then((m) => ({ default: m.ProjectDashboardTab }));
const loadTriggersTab = () => import('./TriggersTab').then((m) => ({ default: m.TriggersTab }));
const loadFlowsTab = () => import('./FlowsTab').then((m) => ({ default: m.FlowsTab }));
const loadProjectAgentsOverridesView = () => import('./ProjectAgentsOverridesView').then((m) => ({ default: m.ProjectAgentsOverridesView }));
const loadAgentsTab = () => import('./AgentsTab').then((m) => ({ default: m.AgentsTab }));
const loadSpecsTab = () => import('./SpecsTab').then((m) => ({ default: m.SpecsTab }));
const loadInstructionTab = () => import('./InstructionTab').then((m) => ({ default: m.InstructionTab }));
const loadArtDirectionTab = () => import('./ArtDirectionTab').then((m) => ({ default: m.ArtDirectionTab }));
const loadFoldersTab = () => import('./FoldersTab').then((m) => ({ default: m.FoldersTab }));
const loadProjectSettingsTab = () => import('./ProjectSettingsTab').then((m) => ({ default: m.ProjectSettingsTab }));

const LazyProjectOverviewTab = lazy(loadProjectOverviewTab);
const LazyProjectSessionsTab = lazy(loadProjectSessionsTab);
const LazyProjectDashboardTab = lazy(loadProjectDashboardTab);
const LazyTriggersTab = lazy(loadTriggersTab);
const LazyFlowsTab = lazy(loadFlowsTab);
const LazyProjectAgentsOverridesView = lazy(loadProjectAgentsOverridesView);
const LazyAgentsTab = lazy(loadAgentsTab);
const LazySpecsTab = lazy(loadSpecsTab);
const LazyInstructionTab = lazy(loadInstructionTab);
const LazyArtDirectionTab = lazy(loadArtDirectionTab);
const LazyFoldersTab = lazy(loadFoldersTab);
const LazyProjectSettingsTab = lazy(loadProjectSettingsTab);

function preloadWorkspaceTab(tab: ProjectWorkspaceTab): void {
  switch (tab) {
    case 'overview': void loadProjectOverviewTab().catch((): void => undefined); return;
    case 'sessions': void loadProjectSessionsTab().catch((): void => undefined); return;
    case 'dashboard': void loadProjectDashboardTab().catch((): void => undefined); return;
    case 'triggers': void loadTriggersTab().catch((): void => undefined); return;
    case 'flows': void loadFlowsTab().catch((): void => undefined); return;
    case 'agents':
      void loadProjectAgentsOverridesView().catch((): void => undefined);
      void loadAgentsTab().catch((): void => undefined);
      return;
    case 'specs': void loadSpecsTab().catch((): void => undefined); return;
    case 'instruction': void loadInstructionTab().catch((): void => undefined); return;
    case 'art-direction': void loadArtDirectionTab().catch((): void => undefined); return;
    case 'folders': void loadFoldersTab().catch((): void => undefined); return;
    case 'settings': void loadProjectSettingsTab().catch((): void => undefined); return;
    default: tab satisfies never;
  }
}

export interface ProjectWorkspaceViewProps {
  readonly project: Project;
  /** All known projects, enabling the header's quick project switcher when provided. */
  readonly projects?: readonly Project[] | undefined;
  readonly activeTab?: ProjectWorkspaceTab | undefined;
  readonly onSelectTab?: ((tab: ProjectWorkspaceTab) => void) | undefined;
  /** Optional label for the back button (e.g. "All projects"); defaults to "Back to Home". */
  readonly backLabel?: string | undefined;
  readonly onBackToProjects: () => void;
  /** Switches directly to another project from the center-panel header switcher. */
  readonly onSwitchProject?: ((projectId: ProjectId) => void) | undefined;
  /** Opens the folder explorer to add/open another project from the header. */
  readonly onAddProject?: (() => void) | undefined;
  /**
   * Removes the project from the app (its files stay on disk), as Home's project menu does, with
   * the undelivered branches the person ticked; `false` when the daemon refused.
   */
  readonly onRemoveProject?: ((deleteBranches: readonly ChosenBranch[]) => Promise<boolean | void>) | undefined;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly agents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly specs: readonly ProjectSpecSummary[];
  readonly activeSpecDetail: ProjectSpecDetail | null;
  readonly includeArchivedSpecs: boolean;
  readonly loadingWorkspace?: boolean | undefined;
  readonly loadingHarnesses?: boolean | undefined;
  readonly loadingAgents?: boolean | undefined;
  readonly savingProject?: boolean | undefined;
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly agentErrorMessage?: string | null | undefined;
  readonly agentFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onClearProjectErrors?: (() => void) | undefined;
  readonly onClearAgentErrors?: (() => void) | undefined;
  readonly onAssignFlowSlot: FlowsTabProps['onAssignSlot'];
  readonly onRunSingleAgentFlow: FlowsTabProps['onRunSingleAgentFlow'];
  readonly onOpenRun?: FlowsTabProps['onOpenRun'];
  readonly onRefreshHarnesses: AgentsTabProps['onRefreshHarnesses'];
  readonly onCreateAgent: AgentsTabProps['onCreateAgent'];
  readonly onUpdateAgent: AgentsTabProps['onUpdateAgent'];
  readonly onDuplicateAgent: AgentsTabProps['onDuplicateAgent'];
  readonly onDeleteAgent: AgentsTabProps['onDeleteAgent'];
  readonly onToggleIncludeArchivedSpecs: SpecsTabProps['onToggleIncludeArchived'];
  readonly onSelectSpec: SpecsTabProps['onSelectSpec'];
  readonly onCreateSpec: SpecsTabProps['onCreateSpec'];
  readonly onUpdateSpec: SpecsTabProps['onUpdateSpec'];
  readonly onCopySpecToProject: SpecsTabProps['onCopyToProject'];
  readonly onSaveInstruction: InstructionTabProps['onSaveInstruction'];
  readonly onUpdateFolders: FoldersTabProps['onUpdateFolders'];
  readonly onUpdateProject?:
    | ((req: UpdateProjectRequest) => Promise<Project | null | void>)
    | undefined;
  readonly sessions?: readonly Session[] | undefined;
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly onOpenSession?:
    | ((sessionId: SessionId, tab?: SessionViewTab) => void)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
  readonly onBrowseDirectory?: FoldersTabProps['onBrowseDirectory'];
  readonly onCheckDirectory?: FoldersTabProps['onCheckDirectory'];
  readonly onCreateDirectory?: FoldersTabProps['onCreateDirectory'];
  readonly onOpenLibrary?: (() => void) | undefined;
  readonly apiClient?: FlowsTabProps['apiClient'];
  readonly spec003Client?: Spec003ApiClient | undefined;
  /** The daemon client the Dashboard tab reads and writes through. */
  readonly dashboardClient?: Spec002ApiClient | undefined;
  /** The project's context files in the Instruction tab (FTR-FILES). */
  readonly contextFilesClient?: ContextFilesApiClient | undefined;
  /** Reads who Git commits as in each folder; without one nothing is read. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** Reads the pre-run estimate in the Sessions tab's new-session dialog. */
  readonly estimateClient?: EstimateApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly overridesClient?: OverridesApiClient | undefined;
  readonly artDirectionClient?: ArtDirectionApiClient | undefined;
  /** Archive and the delete preview; by default the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
}

function getWorkspaceTabIcon(tab: ProjectWorkspaceTab): { readonly icon: ReactElement } {
  switch (tab) {
    case 'overview':
      return {
        icon: (
          <Icon name="layout-grid" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
      };
    case 'sessions':
      return {
        icon: (
          <Icon name="message-square" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
      };
    case 'dashboard':
      return {
        icon: <Icon name="layout-dashboard" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'triggers':
      return {
        icon: <Icon name="timer" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'flows':
      return {
        icon: <Icon name="workflow" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'agents':
      return {
        icon: <Icon name="bot" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'specs':
      return {
        icon: <Icon name="file-text" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'instruction':
      return {
        icon: <Icon name="sparkles" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'art-direction':
      return {
        icon: <Icon name="palette" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'folders':
      return {
        icon: (
          <Icon name="folder-git-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
      };
    case 'settings':
      return {
        icon: <Icon name="settings" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    default:
      return tab satisfies never;
  }
}

export function ProjectWorkspaceView(
  props: ProjectWorkspaceViewProps,
): ReactElement {
  const {
    project,
    projects: allProjects,
    activeTab: controlledTab,
    onSelectTab,
    backLabel,
    onBackToProjects,
    onSwitchProject,
    onAddProject,
    onRemoveProject,
    projectFlows,
    agents,
    harnesses,
    specs,
    activeSpecDetail,
    includeArchivedSpecs,
    loadingWorkspace,
    loadingHarnesses,
    loadingAgents,
    savingProject,
    projectErrorMessage,
    projectFieldErrors,
    agentErrorMessage,
    agentFieldErrors,
    onClearProjectErrors,
    onClearAgentErrors,
    onAssignFlowSlot,
    onRunSingleAgentFlow,
    onOpenRun,
    onRefreshHarnesses,
    onCreateAgent,
    onUpdateAgent,
    onDuplicateAgent,
    onDeleteAgent,
    onToggleIncludeArchivedSpecs,
    onSelectSpec,
    onCreateSpec,
    onUpdateSpec,
    onCopySpecToProject,
    onSaveInstruction,
    onUpdateFolders,
    onUpdateProject,
    sessions,
    flows,
    onOpenSession,
    onOpenNewSessionModal,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    onOpenLibrary,
    apiClient,
    spec003Client,
    dashboardClient,
    contextFilesClient,
    identityClient,
    estimateClient,
    harnessClient,
    libraryClient,
    overridesClient,
    artDirectionClient,
    retentionClient,
  } = props;

  const [uncontrolledTab, setUncontrolledTab] =
    useState<ProjectWorkspaceTab>('overview');
  const { t } = useI18n();
  const [renaming, setRenaming] = useState<boolean>(false);
  const [deleting, setDeleting] = useState<boolean>(false);
  const [switcherOpen, setSwitcherOpen] = useState<boolean>(false);
  // Tied to the project: the next project shown starts from its own mark.
  const [archivedFlip, setArchivedFlip] = useState<{ readonly id: string; readonly archived: boolean } | null>(null);
  const [menuError, setMenuError] = useState<string | null>(null);
  const retention = useMemo<RetentionApiClient>(() => retentionClient ?? createRetentionApiClient(resolveApiBaseUrl()), [retentionClient]);
  const archived = archivedFlip?.id === project.id ? archivedFlip.archived : project.archived_at_utc_ms != null;
  const switchableProjects = useMemo(
    () => (allProjects ?? []).filter((p) => p.deleted_at_utc_ms == null && p.archived_at_utc_ms == null),
    [allProjects],
  );

  const renameProject = async (name: string): Promise<string | null> => {
    if (onUpdateProject === undefined) return null;
    if ((await onUpdateProject({ name })) !== null) return null;
    const { fieldErrors, errorMessage } = useProjectStore.getState();
    return fieldErrors['name'] ?? errorMessage ?? t('project.renameFailed');
  };
  const toggleArchived = (): void => {
    setMenuError(null);
    retention.setArchived('project', project.id, !archived).then(
      () => { setArchivedFlip({ id: project.id, archived: !archived }); },
      (err: unknown) => { setMenuError(err instanceof Error ? err.message : String(err)); },
    );
  };

  const activeTab: ProjectWorkspaceTab = controlledTab ?? uncontrolledTab;
  // Deferring the rendered tab keeps the active panel interactive while an uncached tab chunk
  // loads (<20 ms) instead of committing a Suspense fallback for React 19's 300 ms throttle.
  const deferredActiveTab = useDeferredValue(activeTab);

  function handleTabChange(nextTab: ProjectWorkspaceTab): void {
    if (controlledTab === undefined) {
      setUncontrolledTab(nextTab);
    }
    onSelectTab?.(nextTab);
  }

  const primaryFolder = getPrimaryFolder(project);
  const gitBranch = primaryFolder?.git_branch ?? null;
  const hasGitBranch = gitBranch !== null && gitBranch.trim().length > 0;

  function renderActiveTabContent(tab: ProjectWorkspaceTab): ReactElement {
    switch (tab) {
      case 'overview':
        return (
          <LazyProjectOverviewTab
            project={project}
            sessions={sessions ?? []}
            agents={agents}
            harnesses={harnesses}
            projectFlows={projectFlows}
            flows={flows}
            onSelectTab={handleTabChange}
            onOpenSession={onOpenSession}
            onStartSession={onOpenNewSessionModal}
          />
        );
      case 'sessions':
        return (
          <LazyProjectSessionsTab
            project={project}
            sessions={sessions ?? []}
            agents={agents}
            flows={flows}
            spec003Client={spec003Client}
            identityClient={identityClient}
            estimateClient={estimateClient}
            onOpenSession={onOpenSession}
            onStartSession={onOpenNewSessionModal}
          />
        );
      case 'dashboard':
        return (
          <div className="space-y-6">
            <ProjectConsumptionNumbers projectId={project.id} />
            <LazyProjectDashboardTab project={project} client={dashboardClient ?? null} />
          </div>
        );
      case 'triggers':
        return (
          <LazyTriggersTab
            project={project}
            flows={flows ?? []}
            spec003Client={spec003Client}
            onOpenSession={onOpenSession}
          />
        );
      case 'flows':
        return (
          <LazyFlowsTab
            project={project}
            projectFlows={projectFlows}
            sessions={sessions}
            agents={agents}
            harnesses={harnesses}
            specs={specs}
            loading={loadingWorkspace}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onAssignSlot={onAssignFlowSlot}
            onRunSingleAgentFlow={onRunSingleAgentFlow}
            onOpenRun={onOpenRun}
            onClearErrors={onClearProjectErrors}
            apiClient={apiClient}
          />
        );
      case 'agents':
        return (
          <div className="prometheon-sidebar-scroll flex min-h-0 flex-1 flex-col overflow-y-auto">
            <LazyProjectAgentsOverridesView
              projectId={project.id}
              projectName={project.name}
              agents={agents}
              harnesses={harnesses}
              projectFlows={projectFlows}
              overridesClient={overridesClient}
              libraryClient={libraryClient}
              onOpenLibrary={onOpenLibrary}
              className="shrink-0"
            />
            <div className="border-t border-border">
              <LazyAgentsTab
                projectId={project.id}
                projectName={project.name}
                agents={agents}
                harnesses={
                  harnesses.length > 0 ||
                  loadingHarnesses === true ||
                  harnessClient === undefined
                    ? harnesses
                    : undefined
                }
                loadingHarnesses={loadingHarnesses}
                loadingAgents={loadingAgents}
                errorMessage={agentErrorMessage}
                fieldErrors={agentFieldErrors}
                onRefreshHarnesses={onRefreshHarnesses}
                onCreateAgent={onCreateAgent}
                onUpdateAgent={onUpdateAgent}
                onDuplicateAgent={onDuplicateAgent}
                onDeleteAgent={onDeleteAgent}
                onClearErrors={onClearAgentErrors}
                onOpenLibrary={onOpenLibrary}
                harnessClient={harnessClient}
                libraryClient={libraryClient}
                hideLibraryPanel={true}
              />
            </div>
          </div>
        );
      case 'specs':
        return (
          <LazySpecsTab
            project={project}
            specs={specs}
            activeSpecDetail={activeSpecDetail}
            includeArchived={includeArchivedSpecs}
            loading={loadingWorkspace}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onToggleIncludeArchived={onToggleIncludeArchivedSpecs}
            onSelectSpec={onSelectSpec}
            onCreateSpec={onCreateSpec}
            onUpdateSpec={onUpdateSpec}
            onCopyToProject={onCopySpecToProject}
            onClearErrors={onClearProjectErrors}
          />
        );
      case 'instruction':
        return (
          <LazyInstructionTab
            project={project}
            saving={savingProject}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onSaveInstruction={onSaveInstruction}
            onClearErrors={onClearProjectErrors}
            contextFilesClient={contextFilesClient}
            spec002Client={dashboardClient ?? null}
          />
        );
      case 'art-direction':
        return (
          <LazyArtDirectionTab
            project={project}
            artDirectionClient={artDirectionClient}
          />
        );
      case 'folders':
        return (
          <LazyFoldersTab
            project={project}
            saving={savingProject}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onUpdateFolders={onUpdateFolders}
            onClearErrors={onClearProjectErrors}
            onBrowseDirectory={onBrowseDirectory}
            onCheckDirectory={onCheckDirectory}
            onCreateDirectory={onCreateDirectory}
            identityClient={identityClient}
            agents={agents}
          />
        );
      case 'settings':
        return (
          <LazyProjectSettingsTab
            project={project}
            saving={savingProject}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onUpdateProject={onUpdateProject ?? onUpdateFolders}
            onClearErrors={onClearProjectErrors}
          />
        );
      default:
        return tab satisfies never;
    }
  }

  return (
    <div
      data-testid="project-workspace-view"
      data-project-id={project.id}
      data-active-tab={activeTab}
      className="flex h-full min-h-0 flex-1 flex-col text-foreground"
    >
      {/* Project Header Bar */}
      <header
        data-testid="project-workspace-header"
        className="shrink-0 border-b border-border"
      >
        <div className="mx-auto flex w-full max-w-7xl flex-col gap-3 px-8 pt-5">
          <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1.5">
            <Button
              variant="ghost"
              size="sm"
              onClick={onBackToProjects}
              testId="back-to-projects-button"
              className="-ml-2.5"
            >
              <Icon name="arrow-left" className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{backLabel ?? t('project.backHome')}</span>
            </Button>

            {renaming ? (
              <RenameField value={project.name} label={t('project.nameLabel')} testId="workspace-project-rename-input" onSave={renameProject} onDone={(): void => { setRenaming(false); }} />
            ) : (
              <h1
                data-testid="workspace-project-name"
                className="truncate text-xl font-semibold tracking-tight text-foreground"
              >
                {project.name}
              </h1>
            )}
            {switchableProjects.length > 1 && onSwitchProject !== undefined ? (
              <Popover open={switcherOpen} onOpenChange={setSwitcherOpen}>
                <PopoverTrigger
                  variant="ghost"
                  testId="project-header-switcher-trigger"
                  ariaLabel={t('project.switchProject')}
                >
                  <Icon name="chevron-down" className="h-3.5 w-3.5" aria-hidden="true" />
                </PopoverTrigger>
                <PopoverContent align="start" testId="project-header-switcher-panel" className="w-64 p-1.5">
                  <div role="menu" aria-label={t('project.switchProject')} className="flex flex-col gap-0.5">
                    {switchableProjects.map((item) => {
                      const isCurrent = item.id === project.id;
                      return (
                        <button
                          key={item.id}
                          type="button"
                          role="menuitem"
                          {...part('menu-item', { tone: 'neutral', state: isCurrent ? 'checked' : undefined })}
                          data-testid={`project-header-switch-${item.id}`}
                          onClick={(): void => {
                            setSwitcherOpen(false);
                            onSwitchProject(item.id);
                          }}
                          className={
                            isCurrent
                              ? 'flex w-full cursor-pointer items-center gap-2 rounded-sm bg-primary/14 px-2 py-1.5 text-left text-xs font-medium text-foreground'
                              : 'flex w-full cursor-pointer items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground'
                          }
                        >
                          <Icon name="folder-git-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                          <span className="min-w-0 flex-1 truncate">{item.name}</span>
                        </button>
                      );
                    })}
                  </div>
                </PopoverContent>
              </Popover>
            ) : null}
            {archived ? <Badge tone="warning" testId="workspace-project-archived">{t('project.archivedBadge')}</Badge> : null}

            <span
              data-testid="workspace-root-path-badge"
              title={project.root_path}
              className="inline-flex min-w-0 max-w-md items-center gap-1.5 font-mono text-2xs text-muted-foreground"
            >
              <Icon name="folder" className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span className="truncate">{project.root_path}</span>
            </span>

            {project.available === false ? (
              <FolderUnavailableNote testId="workspace-project-unavailable" />
            ) : null}

            <span
              data-testid="workspace-git-branch-pill"
              className="inline-flex shrink-0 items-center gap-1 text-2xs text-muted-foreground"
            >
              {hasGitBranch ? (
                <>
                  <Icon name="git-branch" className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span className="font-mono">{gitBranch}</span>
                </>
              ) : (
                <>
                  <Icon name="hard-drive" className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span>{t('shell.sidebar.nonGit')}</span>
                </>
              )}
            </span>

            <div className="ml-auto flex items-center gap-1.5">
              {onAddProject !== undefined ? (
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  testId="project-header-new-project"
                  onClick={onAddProject}
                >
                  <Icon name="folder-plus" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('projectsPage.newProject')}</span>
                </Button>
              ) : null}
              {onOpenNewSessionModal !== undefined ? (
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  testId="project-header-new-session"
                  onClick={onOpenNewSessionModal}
                >
                  <Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('palette.newSession')}</span>
                </Button>
              ) : null}
              <ActionMenu ariaLabel={t('project.moreActions', { name: project.name })} testId="workspace-project-menu">
              {onUpdateProject !== undefined ? (
                <DropdownMenuItem testId="workspace-rename-project" onSelect={(): void => { setRenaming(true); }}>{t('retention.rename')}</DropdownMenuItem>
              ) : null}
              <DropdownMenuItem testId="workspace-archive-project" onSelect={toggleArchived}>{archived ? t('retention.unarchive') : t('retention.archive')}</DropdownMenuItem>
              {onRemoveProject !== undefined ? (
                <>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem destructive testId="workspace-remove-project" onSelect={(): void => { setDeleting(true); }}>
                    <span>{t('retention.delete')}</span>
                    <span className="text-2xs text-muted-foreground">{t('project.filesStay')}</span>
                  </DropdownMenuItem>
                </>
              ) : null}
            </ActionMenu>
            </div>
            {menuError !== null ? <p role="alert" className="w-full text-xs text-status-error">{menuError}</p> : null}
            <DeleteImpactDialog
              target={deleting ? { kind: 'project', id: project.id, name: project.name, folder: project.root_path } : null}
              client={retention}
              onCancel={(): void => { setDeleting(false); }}
              onConfirm={async (branches): Promise<void> => {
                // A refusal stays in the dialog with the daemon's words.
                if ((await onRemoveProject?.(branches.map(({ folder, branch }) => ({ folder, branch })))) === false) {
                  throw new Error(useProjectStore.getState().errorMessage ?? t('project.deleteFailed'));
                }
                setDeleting(false);
              }}
            />
          </div>

          {/* Focused Workspace Tabs */}
          <nav
            role="tablist"
            aria-label={t('project.sections')}
            data-testid="project-workspace-tablist"
            className="-ml-3 flex flex-wrap items-center gap-1"
          >
            {PROJECT_WORKSPACE_TABS.map((tab) => {
              const meta = getWorkspaceTabIcon(tab);
              const isSelected = activeTab === tab;
              return (
                <button
                  key={tab}
                  {...part('tab', { state: isSelected ? 'selected' : undefined })}
                  id={`workspace-tab-${tab}`}
                  type="button"
                  role="tab"
                  aria-selected={isSelected}
                  aria-controls={`workspace-tabpanel-${tab}`}
                  data-testid={`workspace-tab-${tab}`}
                  onPointerEnter={(): void => { preloadWorkspaceTab(tab); }}
                  onFocus={(): void => { preloadWorkspaceTab(tab); }}
                  onClick={(): void => {
                    handleTabChange(tab);
                  }}
                  className={
                    isSelected
                      ? '-mb-px inline-flex cursor-pointer items-center gap-2 border-b-2 border-primary px-3 py-2.5 text-xs font-medium text-foreground transition-colors'
                      : '-mb-px inline-flex cursor-pointer items-center gap-2 border-b-2 border-transparent px-3 py-2.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground'
                  }
                >
                  {meta.icon}
                  <span>{t(`project.tab.${tab}`)}</span>
                </button>
              );
            })}
          </nav>
        </div>
      </header>

      {/* Active Tab Panel */}
      <div
        id={`workspace-tabpanel-${activeTab}`}
        role="tabpanel"
        aria-labelledby={`workspace-tab-${activeTab}`}
        data-testid={`workspace-tabpanel-${activeTab}`}
        className="flex min-h-0 flex-1 flex-col overflow-hidden"
      >
        <Suspense fallback={null}>
          {renderActiveTabContent(deferredActiveTab)}
        </Suspense>
      </div>
    </div>
  );
}
