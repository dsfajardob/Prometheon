import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ChosenBranch,
  AgentProfile,
  FlowGraph,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectSpecDetail,
  ProjectSpecSummary,
  Session,
  SessionId,
  SessionViewTab,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import { PROJECT_WORKSPACE_TABS, createRetentionApiClient, useProjectStore } from '@prometheon/domain';
import { ProjectDashboardTab } from './ProjectDashboardTab';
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
import { ActionMenu, Badge, Button, DropdownMenuItem, DropdownMenuSeparator } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { RenameField } from '../settings/RenameField';
import {
  ArrowLeft,
  Bot,
  FileText,
  Folder,
  FolderGit2,
  GitBranch,
  HardDrive,
  LayoutDashboard,
  MessageSquare,
  Palette,
  Settings,
  Sparkles,
  Timer,
  Workflow,
} from 'lucide-react';
import { AgentsTab } from './AgentsTab';
import type { AgentsTabProps } from './AgentsTab';
import { ArtDirectionTab } from './ArtDirectionTab';
import { FlowsTab } from './FlowsTab';
import type { FlowsTabProps } from './FlowsTab';
import { FolderUnavailableNote } from './FolderUnavailableNote';
import { FoldersTab } from './FoldersTab';
import type { FoldersTabProps } from './FoldersTab';
import { InstructionTab } from './InstructionTab';
import type { InstructionTabProps } from './InstructionTab';
import { ProjectAgentsOverridesView } from './ProjectAgentsOverridesView';
import { ProjectSessionsTab } from './ProjectSessionsTab';
import { ProjectSettingsTab } from './ProjectSettingsTab';
import { SpecsTab } from './SpecsTab';
import { TriggersTab } from './TriggersTab';
import type { SpecsTabProps } from './SpecsTab';
import { getPrimaryFolder } from './shared';

export interface ProjectWorkspaceViewProps {
  readonly project: Project;
  readonly activeTab?: ProjectWorkspaceTab | undefined;
  readonly onSelectTab?: ((tab: ProjectWorkspaceTab) => void) | undefined;
  readonly onBackToProjects: () => void;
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

interface WorkspaceTabMeta {
  readonly label: string;
  readonly icon: ReactElement;
}

function getWorkspaceTabMeta(tab: ProjectWorkspaceTab): WorkspaceTabMeta {
  switch (tab) {
    case 'sessions':
      return {
        label: 'Sessions',
        icon: (
          <MessageSquare className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
      };
    case 'dashboard':
      return {
        label: 'Dashboard',
        icon: <LayoutDashboard className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'triggers':
      return {
        label: 'Triggers',
        icon: <Timer className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'flows':
      return {
        label: 'Flows',
        icon: <Workflow className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'agents':
      return {
        label: 'Agents',
        icon: <Bot className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'specs':
      return {
        label: 'Specs',
        icon: <FileText className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'instruction':
      return {
        label: 'Instruction',
        icon: <Sparkles className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'art-direction':
      return {
        label: 'Art direction',
        icon: <Palette className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
      };
    case 'folders':
      return {
        label: 'Folders',
        icon: (
          <FolderGit2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
      };
    case 'settings':
      return {
        label: 'Settings',
        icon: <Settings className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />,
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
    activeTab: controlledTab,
    onSelectTab,
    onBackToProjects,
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
    useState<ProjectWorkspaceTab>('flows');
  const [renaming, setRenaming] = useState<boolean>(false);
  const [deleting, setDeleting] = useState<boolean>(false);
  // Tied to the project: the next project shown starts from its own mark.
  const [archivedFlip, setArchivedFlip] = useState<{ readonly id: string; readonly archived: boolean } | null>(null);
  const [menuError, setMenuError] = useState<string | null>(null);
  const retention = useMemo<RetentionApiClient>(() => retentionClient ?? createRetentionApiClient(resolveApiBaseUrl()), [retentionClient]);
  const archived = archivedFlip?.id === project.id ? archivedFlip.archived : project.archived_at_utc_ms != null;

  const renameProject = async (name: string): Promise<string | null> => {
    if (onUpdateProject === undefined) return null;
    if ((await onUpdateProject({ name })) !== null) return null;
    const { fieldErrors, errorMessage } = useProjectStore.getState();
    return fieldErrors['name'] ?? errorMessage ?? 'The name was not saved.';
  };
  const toggleArchived = (): void => {
    setMenuError(null);
    retention.setArchived('project', project.id, !archived).then(
      () => { setArchivedFlip({ id: project.id, archived: !archived }); },
      (err: unknown) => { setMenuError(err instanceof Error ? err.message : String(err)); },
    );
  };

  const activeTab: ProjectWorkspaceTab = controlledTab ?? uncontrolledTab;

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
      case 'sessions':
        return (
          <ProjectSessionsTab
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
            <ProjectDashboardTab project={project} client={dashboardClient ?? null} />
          </div>
        );
      case 'triggers':
        return (
          <TriggersTab
            project={project}
            flows={flows ?? []}
            spec003Client={spec003Client}
            onOpenSession={onOpenSession}
          />
        );
      case 'flows':
        return (
          <FlowsTab
            project={project}
            projectFlows={projectFlows}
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
            <ProjectAgentsOverridesView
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
              <AgentsTab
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
          <SpecsTab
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
          <InstructionTab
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
          <ArtDirectionTab
            project={project}
            artDirectionClient={artDirectionClient}
          />
        );
      case 'folders':
        return (
          <FoldersTab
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
          <ProjectSettingsTab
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
              <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Back to Home</span>
            </Button>

            {renaming ? (
              <RenameField value={project.name} label="Project name" testId="workspace-project-rename-input" onSave={renameProject} onDone={(): void => { setRenaming(false); }} />
            ) : (
              <h1
                data-testid="workspace-project-name"
                className="truncate text-xl font-semibold tracking-tight text-foreground"
              >
                {project.name}
              </h1>
            )}
            {archived ? <Badge tone="warning" testId="workspace-project-archived">Archived</Badge> : null}

            <span
              data-testid="workspace-root-path-badge"
              title={project.root_path}
              className="inline-flex min-w-0 max-w-md items-center gap-1.5 font-mono text-[11px] text-muted-foreground"
            >
              <Folder className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span className="truncate">{project.root_path}</span>
            </span>

            {project.available === false ? (
              <FolderUnavailableNote testId="workspace-project-unavailable" />
            ) : null}

            <span
              data-testid="workspace-git-branch-pill"
              className="inline-flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground"
            >
              {hasGitBranch ? (
                <>
                  <GitBranch className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span className="font-mono">{gitBranch}</span>
                </>
              ) : (
                <>
                  <HardDrive className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span>Non-Git</span>
                </>
              )}
            </span>

            <ActionMenu ariaLabel={`More actions for ${project.name}`} testId="workspace-project-menu" className="ml-auto">
              {onUpdateProject !== undefined ? (
                <DropdownMenuItem testId="workspace-rename-project" onSelect={(): void => { setRenaming(true); }}>Rename</DropdownMenuItem>
              ) : null}
              <DropdownMenuItem testId="workspace-archive-project" onSelect={toggleArchived}>{archived ? 'Unarchive' : 'Archive'}</DropdownMenuItem>
              {onRemoveProject !== undefined ? (
                <>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem destructive testId="workspace-remove-project" onSelect={(): void => { setDeleting(true); }}>
                    <span>Delete</span>
                    <span className="text-[11px] text-muted-foreground">Files stay on disk</span>
                  </DropdownMenuItem>
                </>
              ) : null}
            </ActionMenu>
            {menuError !== null ? <p role="alert" className="w-full text-xs text-status-error">{menuError}</p> : null}
            <DeleteImpactDialog
              target={deleting ? { kind: 'project', id: project.id, name: project.name, folder: project.root_path } : null}
              client={retention}
              onCancel={(): void => { setDeleting(false); }}
              onConfirm={async (branches): Promise<void> => {
                // A refusal stays in the dialog with the daemon's words.
                if ((await onRemoveProject?.(branches.map(({ folder, branch }) => ({ folder, branch })))) === false) {
                  throw new Error(useProjectStore.getState().errorMessage ?? 'The project was not deleted.');
                }
                setDeleting(false);
              }}
            />
          </div>

          {/* Focused Workspace Tabs */}
          <nav
            role="tablist"
            aria-label="Project workspace sections"
            data-testid="project-workspace-tablist"
            className="-ml-3 flex flex-wrap items-center gap-1"
          >
            {PROJECT_WORKSPACE_TABS.map((tab) => {
              const meta = getWorkspaceTabMeta(tab);
              const isSelected = activeTab === tab;
              return (
                <button
                  key={tab}
                  id={`workspace-tab-${tab}`}
                  type="button"
                  role="tab"
                  aria-selected={isSelected}
                  aria-controls={`workspace-tabpanel-${tab}`}
                  data-testid={`workspace-tab-${tab}`}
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
                  <span>{meta.label}</span>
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
        {renderActiveTabContent(activeTab)}
      </div>
    </div>
  );
}
