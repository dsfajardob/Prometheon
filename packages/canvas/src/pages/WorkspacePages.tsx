import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FlowId,
  FlowSummary,
  FlowTemplateId,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  RunId,
  RunSingleAgentFlowRequest,
  SpecId,
  StartRunResponse,
  UpdateAgentProfileRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  formatBreakReason,
  selectActiveProjectRecord,
  useAgentRosterStore,
  useProjectStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  AppPage,
  ProjectEntry,
  ProjectWorkspaceTab,
  Spec002ApiClient,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  NodeStatusBadge,
  Panel,
  RunStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import {
  Activity,
  ArrowRight,
  BookOpen,
  Boxes,
  Eye,
  FolderGit2,
  GitBranch,
  Layers,
  LayoutDashboard,
  Repeat,
  Terminal,
  Workflow,
} from 'lucide-react';
import {
  AgentsTab,
  ProjectHomePage,
  ProjectWorkspaceView,
} from '../workspace';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly spec002Client: Spec002ApiClient;
  readonly onOpenFlows: () => void;
  readonly onOpenWatch: () => void;
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunSingleAgentFlowRequest,
  ) => Promise<StartRunResponse>;
}

function HomePage(props: {
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly spec002Client: Spec002ApiClient;
  readonly onOpenFlows: () => void;
  readonly onOpenWatch: () => void;
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunSingleAgentFlowRequest,
  ) => Promise<StartRunResponse>;
}): ReactElement {
  const {
    activeProject,
    savedFlows,
    spec002Client,
    onOpenFlows,
    onOpenWatch,
    onLoadTemplate,
    onSelectFlow,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
  } = props;

  const projects = useProjectStore((state) => state.projects);
  const activeBackendProjectId = useProjectStore(
    (state) => state.activeProjectId,
  );
  const activeBackendProject = useProjectStore(selectActiveProjectRecord);
  const activeTab = useProjectStore((state) => state.activeTab);
  const specs = useProjectStore((state) => state.specs);
  const activeSpecDetail = useProjectStore((state) => state.activeSpecDetail);
  const includeArchivedSpecs = useProjectStore(
    (state) => state.includeArchivedSpecs,
  );
  const projectFlows = useProjectStore((state) => state.projectFlows);
  const loadingProjects = useProjectStore((state) => state.loadingProjects);
  const loadingWorkspace = useProjectStore((state) => state.loadingWorkspace);
  const projectErrorMessage = useProjectStore((state) => state.errorMessage);
  const projectFieldErrors = useProjectStore((state) => state.fieldErrors);

  const agents = useAgentRosterStore((state) => state.agents);
  const providers = useAgentRosterStore((state) => state.providers);
  const loadingProviders = useAgentRosterStore(
    (state) => state.loadingProviders,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const agentErrorMessage = useAgentRosterStore((state) => state.errorMessage);
  const agentFieldErrors = useAgentRosterStore((state) => state.fieldErrors);

  const [savingProject, setSavingProject] = useState<boolean>(false);

  const handleSelectTab = (tab: ProjectWorkspaceTab): void => {
    useProjectStore.getState().clearErrors();
    useAgentRosterStore.getState().clearErrors();
    useProjectStore.getState().setActiveTab(tab);
  };

  const handleCreateProject = (
    req: CreateProjectRequest,
  ): Promise<Project | null> =>
    useProjectStore.getState().createProject(spec002Client, req);

  const handleDeleteProject = (projectId: ProjectId): Promise<boolean> =>
    useProjectStore.getState().deleteProject(spec002Client, projectId);

  const handleClearProjectErrors = (): void => {
    useProjectStore.getState().clearErrors();
  };

  const handleClearAgentErrors = (): void => {
    useAgentRosterStore.getState().clearErrors();
  };

  const handleRefreshProviders = (): Promise<readonly unknown[]> =>
    useAgentRosterStore.getState().loadProviders(spec002Client, true);

  const handleCreateAgent = (
    req: CreateAgentProfileRequest,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().createAgent(spec002Client, req);

  const handleUpdateAgent = (
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().updateAgent(spec002Client, id, req);

  const handleDuplicateAgent = (
    agent: AgentProfile,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().duplicateAgent(spec002Client, agent);

  const handleDeleteAgent = (id: AgentId): Promise<boolean> =>
    useAgentRosterStore.getState().deleteAgent(spec002Client, id);

  if (activeBackendProject !== null) {
    const projectId = activeBackendProject.id;

    const handleAssignFlowSlot = (
      flowTemplateId: FlowTemplateId,
      _slotKey: string,
      _agentId: AgentId | null,
      nextAssignments: Record<string, AgentId>,
    ): Promise<ProjectFlowView | null> =>
      useProjectStore
        .getState()
        .updateFlowBinding(
          spec002Client,
          projectId,
          flowTemplateId,
          nextAssignments,
        );

    const handleRunSingleAgent = (
      req: RunSingleAgentFlowRequest,
    ): Promise<StartRunResponse> => onRunSingleAgentFlow(projectId, req);

    const handleOpenRun = (_runId: RunId): void => {
      onOpenWatch();
    };

    const handleToggleIncludeArchivedSpecs = (include: boolean): Promise<void> =>
      useProjectStore
        .getState()
        .setIncludeArchivedSpecs(spec002Client, include);

    const handleSelectSpec = (
      specId: SpecId,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().selectSpec(spec002Client, specId);

    const handleCreateSpec = (
      req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().createSpec(spec002Client, projectId, req);

    const handleUpdateSpec = (
      specId: SpecId,
      req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().updateSpec(spec002Client, specId, req);

    const handleCopySpecToProject = (
      specId: SpecId,
      version?: number,
    ): Promise<CopySpecToProjectResponse | null> =>
      useProjectStore
        .getState()
        .copySpecToProject(spec002Client, specId, version);

    const handleSaveInstruction = async (
      coreInstruction: string,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore
          .getState()
          .updateProject(spec002Client, projectId, {
            core_instruction: coreInstruction,
          });
      } finally {
        setSavingProject(false);
      }
    };

    const handleUpdateFolders = async (
      req: UpdateProjectRequest,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore
          .getState()
          .updateProject(spec002Client, projectId, req);
      } finally {
        setSavingProject(false);
      }
    };

    return (
      <div
        data-testid="page-home"
        className="flex min-h-0 flex-1 flex-col overflow-hidden bg-slate-950"
      >
        <ProjectWorkspaceView
          project={activeBackendProject}
          activeTab={activeTab}
          onSelectTab={handleSelectTab}
          onBackToProjects={(): void => {
            onSelectWorkspaceProject(null);
          }}
          projectFlows={projectFlows}
          agents={agents}
          providers={providers}
          specs={specs}
          activeSpecDetail={activeSpecDetail}
          includeArchivedSpecs={includeArchivedSpecs}
          loadingWorkspace={loadingWorkspace}
          loadingProviders={loadingProviders}
          loadingAgents={loadingAgents}
          savingProject={savingProject}
          projectErrorMessage={projectErrorMessage}
          projectFieldErrors={projectFieldErrors}
          agentErrorMessage={agentErrorMessage}
          agentFieldErrors={agentFieldErrors}
          onClearProjectErrors={handleClearProjectErrors}
          onClearAgentErrors={handleClearAgentErrors}
          onAssignFlowSlot={handleAssignFlowSlot}
          onRunSingleAgentFlow={handleRunSingleAgent}
          onOpenRun={handleOpenRun}
          onRefreshProviders={(): Promise<void> =>
            handleRefreshProviders().then((): void => undefined)
          }
          onCreateAgent={handleCreateAgent}
          onUpdateAgent={handleUpdateAgent}
          onDuplicateAgent={handleDuplicateAgent}
          onDeleteAgent={handleDeleteAgent}
          onToggleIncludeArchivedSpecs={handleToggleIncludeArchivedSpecs}
          onSelectSpec={handleSelectSpec}
          onCreateSpec={handleCreateSpec}
          onUpdateSpec={handleUpdateSpec}
          onCopySpecToProject={handleCopySpecToProject}
          onSaveInstruction={handleSaveInstruction}
          onUpdateFolders={handleUpdateFolders}
        />
      </div>
    );
  }

  return (
    <div
      data-testid="page-home"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-slate-950"
    >
      <ProjectHomePage
        projects={projects}
        activeProjectId={activeBackendProjectId}
        loading={loadingProjects}
        errorMessage={projectErrorMessage}
        fieldErrors={projectFieldErrors}
        onOpenProject={onSelectWorkspaceProject}
        onCreateProject={handleCreateProject}
        onDeleteProject={handleDeleteProject}
        onClearErrors={handleClearProjectErrors}
      />

      <footer
        data-testid="home-quick-actions"
        className="shrink-0 border-t border-slate-800/80 bg-slate-900/75 px-8 py-3"
      >
        <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 flex-wrap items-center gap-2 text-xs text-slate-400">
            <span className="inline-flex items-center gap-1.5 font-medium text-slate-300">
              <FolderGit2
                className="h-3.5 w-3.5 text-cyan-400"
                aria-hidden="true"
              />
              <span>{activeProject?.name ?? 'Current Workspace'}</span>
            </span>
            <code className="max-w-xs truncate rounded border border-slate-800 bg-slate-950 px-1.5 py-0.5 font-mono text-[11px] text-cyan-300/90">
              {activeProject?.repoPath ?? '.'}
            </code>
            {savedFlows.slice(0, 3).map((flow) => (
              <button
                key={flow.id}
                type="button"
                data-testid={`home-open-flow-${flow.id}`}
                onClick={(): void => {
                  onSelectFlow(flow.id);
                }}
                className="inline-flex cursor-pointer items-center gap-1 rounded border border-slate-700 bg-slate-950/90 px-2 py-0.5 text-[11px] text-slate-300 transition-colors hover:border-cyan-500/50 hover:text-cyan-200"
              >
                <GitBranch className="h-3 w-3 text-slate-500" aria-hidden="true" />
                <span className="max-w-[140px] truncate">{flow.name}</span>
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onLoadTemplate('parallel');
              }}
              testId="home-template-parallel"
            >
              <GitBranch
                className="h-3.5 w-3.5 text-sky-400"
                aria-hidden="true"
              />
              <span>Parallel Fan-Out</span>
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onLoadTemplate('loop');
              }}
              testId="home-template-loop"
            >
              <Repeat
                className="h-3.5 w-3.5 text-violet-400"
                aria-hidden="true"
              />
              <span>Bounded Loop</span>
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={onOpenFlows}
              testId="home-open-flows"
            >
              <Workflow className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Flow Editor</span>
              <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
            </Button>
          </div>
        </div>
      </footer>
    </div>
  );
}

function DashboardActiveRunCard(props: {
  readonly onOpenFlows: () => void;
}): ReactElement | null {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);

  if (activeRunId === null) {
    return null;
  }

  return (
    <Panel title="Active Run Telemetry" testId="dashboard-active-run">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="font-mono text-xs text-slate-300">
            {activeRunId}
          </span>
          {runStatus !== null ? <RunStatusBadge status={runStatus} /> : null}
          <TokenChip
            inputTokens={totalTokens.input_tokens}
            outputTokens={totalTokens.output_tokens}
          />
        </div>
        <Button variant="primary" size="sm" onClick={props.onOpenFlows}>
          <span>Inspect in Flows</span>
          <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </div>
    </Panel>
  );
}

function DashboardPage(props: {
  readonly onOpenFlows: () => void;
}): ReactElement {
  return (
    <main
      data-testid="page-dashboard"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <LayoutDashboard className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Dashboard
              </h1>
              <Badge tone="accent">Coming Soon</Badge>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Cross-run analytics for token budget burn, deterministic loop
              break reasons, and local CLI subscription quota health.
            </p>
          </div>
          <Button variant="secondary" onClick={props.onOpenFlows}>
            <span>Open Flows</span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />

        <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
          <Panel title="Token Budget Burn">
            <p className="text-xs leading-relaxed text-slate-400">
              Aggregated input/output token tracking per flow run and per loop
              iteration cap.
            </p>
          </Panel>
          <Panel title="Loop Break Reasons">
            <p className="text-xs leading-relaxed text-slate-400">
              Historical distribution of data predicates, iteration caps,
              wall-clock timeouts, and rollback snapshots.
            </p>
          </Panel>
          <Panel title="Subscription Quota Health">
            <p className="text-xs leading-relaxed text-slate-400">
              Real-time warnings and backoff metrics parsed directly from host
              CLI harness streams.
            </p>
          </Panel>
        </div>
      </div>
    </main>
  );
}

function WatchPage(props: { readonly onOpenFlows: () => void }): ReactElement {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const nodesById = useRunTelemetryStore((state) => state.nodesById);
  const logsByNodeId = useRunTelemetryStore((state) => state.logsByNodeId);
  const wsState = useRunTelemetryStore((state) => state.wsState);

  const nodeSnapshots = Object.values(nodesById);
  const logEntries = Object.entries(logsByNodeId).flatMap(([nodeId, lines]) =>
    lines.map((line, index) => ({
      key: `${nodeId}-${String(line.timestampUnixMs)}-${String(index)}`,
      nodeId,
      stream: line.stream,
      text: line.text,
    })),
  );

  return (
    <main
      data-testid="page-watch"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <Eye className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Watch
              </h1>
              {activeRunId !== null ? (
                <Badge tone="info">Live Run</Badge>
              ) : (
                <Badge tone="accent">Coming Soon</Badge>
              )}
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Live execution monitor for active node telemetry, loop iterations,
              and host CLI session streams.
            </p>
          </div>
          <Button variant="primary" onClick={props.onOpenFlows}>
            <span>
              {activeRunId !== null ? 'Inspect in Flows' : 'Go to Flows'}
            </span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        {activeRunId !== null ? (
          <div className="space-y-4">
            <Panel title="Active Run Summary" testId="watch-active-run">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2.5">
                  <Activity
                    className="h-4 w-4 text-cyan-400"
                    aria-hidden="true"
                  />
                  <span className="font-mono text-xs text-slate-200">
                    {activeRunId}
                  </span>
                  {runStatus !== null ? (
                    <RunStatusBadge status={runStatus} />
                  ) : null}
                  <Badge tone="neutral">{`WS: ${wsState}`}</Badge>
                </div>
                <TokenChip
                  inputTokens={totalTokens.input_tokens}
                  outputTokens={totalTokens.output_tokens}
                />
              </div>
            </Panel>

            <Panel title="Per-Node Runtime Status">
              {nodeSnapshots.length === 0 ? (
                <p className="text-xs text-slate-400">
                  Waiting for node execution events...
                </p>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-slate-800 text-[10px] uppercase tracking-wider text-slate-400">
                        <th className="py-2 pr-4 font-semibold">Node</th>
                        <th className="py-2 pr-4 font-semibold">Status</th>
                        <th className="py-2 pr-4 font-semibold">Iteration</th>
                        <th className="py-2 pr-4 font-semibold">Tokens</th>
                        <th className="py-2 font-semibold">Break Reason</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-800/70">
                      {nodeSnapshots.map((snapshot) => (
                        <tr key={snapshot.nodeId}>
                          <td className="py-2 pr-4 font-mono text-slate-200">
                            {snapshot.nodeId}
                          </td>
                          <td className="py-2 pr-4">
                            <NodeStatusBadge status={snapshot.status} />
                          </td>
                          <td className="py-2 pr-4 font-mono tabular-nums text-slate-300">
                            {String(snapshot.iteration)}
                          </td>
                          <td className="py-2 pr-4">
                            <TokenChip
                              inputTokens={snapshot.tokenUsage.input_tokens}
                              outputTokens={snapshot.tokenUsage.output_tokens}
                              compact
                            />
                          </td>
                          <td className="py-2 text-slate-400">
                            {snapshot.breakReason !== null
                              ? formatBreakReason(snapshot.breakReason)
                              : '—'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Panel>

            {logEntries.length > 0 ? (
              <Panel title="Live Stream Logs" testId="watch-live-logs">
                <div className="max-h-64 space-y-1 overflow-y-auto rounded-md border border-slate-800 bg-slate-950 p-3 font-mono text-[11px] leading-relaxed text-slate-200">
                  {logEntries.map((entry) => (
                    <div key={entry.key} className="flex items-start gap-2">
                      <Terminal
                        className="mt-0.5 h-3 w-3 shrink-0 text-cyan-400"
                        aria-hidden="true"
                      />
                      <span className="shrink-0 text-slate-500">
                        {`[${entry.nodeId}]`}
                      </span>
                      <span
                        className={
                          entry.stream === 'Stderr'
                            ? 'text-amber-300'
                            : 'text-slate-200'
                        }
                      >
                        {entry.text}
                      </span>
                    </div>
                  ))}
                </div>
              </Panel>
            ) : null}
          </div>
        ) : (
          <Panel title="Multi-Run Watch Stream" testId="watch-idle-placeholder">
            <div className="flex flex-col items-start gap-3 py-2">
              <p className="text-xs leading-relaxed text-slate-400">
                No run is currently active. Start a flow from a Project
                Workspace or the Flows editor to monitor live status, token
                usage, logs, and per-node loop iterations here.
              </p>
              <Button variant="secondary" size="sm" onClick={props.onOpenFlows}>
                <span>Go to Flows</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </Panel>
        )}
      </div>
    </main>
  );
}

function AgentsPage(props: {
  readonly spec002Client: Spec002ApiClient;
}): ReactElement {
  const { spec002Client } = props;

  const agents = useAgentRosterStore((state) => state.agents);
  const providers = useAgentRosterStore((state) => state.providers);
  const loadingProviders = useAgentRosterStore(
    (state) => state.loadingProviders,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const errorMessage = useAgentRosterStore((state) => state.errorMessage);
  const fieldErrors = useAgentRosterStore((state) => state.fieldErrors);

  return (
    <div
      data-testid="page-agents"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-slate-950"
    >
      <AgentsTab
        projectId={null}
        agents={agents}
        providers={providers}
        loadingProviders={loadingProviders}
        loadingAgents={loadingAgents}
        errorMessage={errorMessage}
        fieldErrors={fieldErrors}
        onRefreshProviders={(): Promise<void> =>
          useAgentRosterStore
            .getState()
            .loadProviders(spec002Client, true)
            .then((): void => undefined)
        }
        onCreateAgent={(
          req: CreateAgentProfileRequest,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore.getState().createAgent(spec002Client, req)
        }
        onUpdateAgent={(
          id: AgentId,
          req: UpdateAgentProfileRequest,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore.getState().updateAgent(spec002Client, id, req)
        }
        onDuplicateAgent={(
          agent: AgentProfile,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore
            .getState()
            .duplicateAgent(spec002Client, agent, null)
        }
        onDeleteAgent={(id: AgentId): Promise<boolean> =>
          useAgentRosterStore.getState().deleteAgent(spec002Client, id)
        }
        onClearErrors={(): void => {
          useAgentRosterStore.getState().clearErrors();
        }}
      />
    </div>
  );
}

function LibraryPage(props: {
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
}): ReactElement {
  return (
    <main
      data-testid="page-library"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <BookOpen className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Library
              </h1>
              <Badge tone="accent">Coming Soon</Badge>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Starter flow templates ready to launch into the Flows workbench,
              plus upcoming reusable subflows and BLAKE3 CAS asset catalogs.
            </p>
          </div>
        </header>

        <Panel title="Starter Flow Templates">
          <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
            <div className="flex flex-col justify-between gap-4 rounded-lg border border-slate-800 bg-slate-950/75 p-4">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-slate-100">
                    <GitBranch
                      className="h-4 w-4 text-sky-400"
                      aria-hidden="true"
                    />
                    <span>Parallel Fan-Out</span>
                  </span>
                  <Badge tone="info">DAG</Badge>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Fans a local Git Workspace out to two parallel Harness nodes
                  running in isolated git worktrees.
                </p>
              </div>
              <Button
                variant="primary"
                size="sm"
                onClick={(): void => {
                  props.onLoadTemplate('parallel');
                }}
                testId="library-load-parallel"
                className="self-start"
              >
                <span>Load Parallel Fan-Out</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>

            <div className="flex flex-col justify-between gap-4 rounded-lg border border-violet-500/35 bg-slate-950/75 p-4">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-slate-100">
                    <Repeat
                      className="h-4 w-4 text-violet-400"
                      aria-hidden="true"
                    />
                    <span>Bounded Loop</span>
                  </span>
                  <Badge tone="accent">Loop Package Grid</Badge>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Packages iterative Harness steps inside a snap-to-grid Loop
                  Execution Package with iteration caps, data predicates, and
                  quota-safe rollback refs.
                </p>
              </div>
              <Button
                variant="primary"
                size="sm"
                onClick={(): void => {
                  props.onLoadTemplate('loop');
                }}
                testId="library-load-loop"
                className="self-start"
              >
                <span>Load Bounded Loop</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </div>
        </Panel>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <Panel title="Reusable Subflows">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-slate-400">
                Save and share parameterized loop packages and verification
                pipelines across local projects.
              </p>
              <Layers
                className="h-4 w-4 shrink-0 text-slate-600"
                aria-hidden="true"
              />
            </div>
          </Panel>
          <Panel title="CAS Asset Catalog">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-slate-400">
                Browse content-addressed diffs, logs, images, and 3D models
                produced by prior runs.
              </p>
              <Boxes
                className="h-4 w-4 shrink-0 text-slate-600"
                aria-hidden="true"
              />
            </div>
          </Panel>
        </div>
      </div>
    </main>
  );
}

export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const {
    activePage,
    activeProject,
    savedFlows,
    spec002Client,
    onOpenFlows,
    onOpenWatch,
    onLoadTemplate,
    onSelectFlow,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
  } = props;

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          activeProject={activeProject}
          savedFlows={savedFlows}
          spec002Client={spec002Client}
          onOpenFlows={onOpenFlows}
          onOpenWatch={onOpenWatch}
          onLoadTemplate={onLoadTemplate}
          onSelectFlow={onSelectFlow}
          onSelectWorkspaceProject={onSelectWorkspaceProject}
          onRunSingleAgentFlow={onRunSingleAgentFlow}
        />
      );
    case 'dashboard':
      return <DashboardPage onOpenFlows={onOpenFlows} />;
    case 'watch':
      return <WatchPage onOpenFlows={onOpenFlows} />;
    case 'agents':
      return <AgentsPage spec002Client={spec002Client} />;
    case 'library':
      return <LibraryPage onLoadTemplate={onLoadTemplate} />;
    default:
      return activePage satisfies never;
  }
}
