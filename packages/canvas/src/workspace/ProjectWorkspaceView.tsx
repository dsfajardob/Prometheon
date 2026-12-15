import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  DetectedProvider,
  Project,
  ProjectFlowView,
  ProjectSpecDetail,
  ProjectSpecSummary,
} from '@prometheon/contracts';
import { PROJECT_WORKSPACE_TABS } from '@prometheon/domain';
import type {
  HarnessConfigApiClient,
  ProjectWorkspaceTab,
} from '@prometheon/domain';
import { Button } from '@prometheon/ui';
import {
  ArrowLeft,
  Bot,
  FileText,
  Folder,
  FolderGit2,
  GitBranch,
  HardDrive,
  Sparkles,
  Workflow,
} from 'lucide-react';
import { AgentsTab } from './AgentsTab';
import type { AgentsTabProps } from './AgentsTab';
import { FlowsTab } from './FlowsTab';
import type { FlowsTabProps } from './FlowsTab';
import { FoldersTab } from './FoldersTab';
import type { FoldersTabProps } from './FoldersTab';
import { InstructionTab } from './InstructionTab';
import type { InstructionTabProps } from './InstructionTab';
import { SpecsTab } from './SpecsTab';
import type { SpecsTabProps } from './SpecsTab';
import { getPrimaryFolder } from './shared';

export interface ProjectWorkspaceViewProps {
  readonly project: Project;
  readonly activeTab?: ProjectWorkspaceTab | undefined;
  readonly onSelectTab?: ((tab: ProjectWorkspaceTab) => void) | undefined;
  readonly onBackToProjects: () => void;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly agents: readonly AgentProfile[];
  readonly providers: readonly DetectedProvider[];
  readonly specs: readonly ProjectSpecSummary[];
  readonly activeSpecDetail: ProjectSpecDetail | null;
  readonly includeArchivedSpecs: boolean;
  readonly loadingWorkspace?: boolean | undefined;
  readonly loadingProviders?: boolean | undefined;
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
  readonly onRefreshProviders: AgentsTabProps['onRefreshProviders'];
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
  readonly onBrowseDirectory?: FoldersTabProps['onBrowseDirectory'];
  readonly onCheckDirectory?: FoldersTabProps['onCheckDirectory'];
  readonly onCreateDirectory?: FoldersTabProps['onCreateDirectory'];
  readonly onOpenLibrary?: (() => void) | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
}

interface WorkspaceTabMeta {
  readonly label: string;
  readonly icon: ReactElement;
}

function getWorkspaceTabMeta(tab: ProjectWorkspaceTab): WorkspaceTabMeta {
  switch (tab) {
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
    case 'folders':
      return {
        label: 'Folders',
        icon: (
          <FolderGit2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        ),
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
    projectFlows,
    agents,
    providers,
    specs,
    activeSpecDetail,
    includeArchivedSpecs,
    loadingWorkspace,
    loadingProviders,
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
    onRefreshProviders,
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
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    onOpenLibrary,
    harnessClient,
  } = props;

  const [uncontrolledTab, setUncontrolledTab] =
    useState<ProjectWorkspaceTab>('flows');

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
      case 'flows':
        return (
          <FlowsTab
            project={project}
            projectFlows={projectFlows}
            agents={agents}
            providers={providers}
            specs={specs}
            loading={loadingWorkspace}
            errorMessage={projectErrorMessage}
            fieldErrors={projectFieldErrors}
            onAssignSlot={onAssignFlowSlot}
            onRunSingleAgentFlow={onRunSingleAgentFlow}
            onOpenRun={onOpenRun}
            onClearErrors={onClearProjectErrors}
          />
        );
      case 'agents':
        return (
          <AgentsTab
            projectId={project.id}
            projectName={project.name}
            agents={agents}
            providers={providers}
            loadingProviders={loadingProviders}
            loadingAgents={loadingAgents}
            errorMessage={agentErrorMessage}
            fieldErrors={agentFieldErrors}
            onRefreshProviders={onRefreshProviders}
            onCreateAgent={onCreateAgent}
            onUpdateAgent={onUpdateAgent}
            onDuplicateAgent={onDuplicateAgent}
            onDeleteAgent={onDeleteAgent}
            onClearErrors={onClearAgentErrors}
            onOpenLibrary={onOpenLibrary}
            harnessClient={harnessClient}
          />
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
      className="flex h-full min-h-0 flex-1 flex-col bg-background text-foreground"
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

            <h1
              data-testid="workspace-project-name"
              className="truncate text-xl font-semibold tracking-tight text-foreground"
            >
              {project.name}
            </h1>

            <span
              data-testid="workspace-root-path-badge"
              title={project.root_path}
              className="inline-flex min-w-0 max-w-md items-center gap-1.5 font-mono text-[11px] text-muted-foreground"
            >
              <Folder className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span className="truncate">{project.root_path}</span>
            </span>

            {project.available === false ? (
              <span
                data-testid="workspace-project-unavailable"
                className="text-xs text-muted-foreground"
              >
                Folder unavailable
              </span>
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
          </div>

          {/* 5 Focused Workspace Tabs */}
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
