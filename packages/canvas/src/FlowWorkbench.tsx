import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  DetectedProvider,
  EdgeKind,
  FlowId,
  FlowNode,
  FlowSummary,
  NodeId,
  NodeKindTag,
  NodePosition,
  PluginRegistry,
  Project,
  ProjectId,
  RunEvent,
  RunSingleAgentFlowRequest,
  Session,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  FlowApiError,
  createBoundedLoopFlow,
  createFlowApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  formatValidationError,
  selectActiveProject,
  useAgentRosterStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  ProjectEntry,
  Spec002ApiClient,
  Spec003ApiClient,
  WebSocketConnectionState,
} from '@prometheon/domain';
import { ErrorBanner } from '@prometheon/ui';
import { AppSidebar } from './AppSidebar';
import { FlowCanvas } from './FlowCanvas';
import { LazyInspectorHost } from './LazyInspectorHost';
import { WorkbenchToolbar } from './WorkbenchToolbar';
import { resolveApiBaseUrl } from './origin';
import { WorkspacePages } from './pages/WorkspacePages';
import { createDefaultPluginRegistry } from './registry';
import { NewSessionModal, SessionWorkspace } from './session';

export interface FlowWorkbenchProps {
  readonly apiBaseUrl?: string;
  readonly apiClient?: FlowApiClient;
  readonly spec002Client?: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly registry?: PluginRegistry;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
}

function formatApiErrorMessages(err: unknown, fallback: string): string[] {
  if (err instanceof FlowApiError) {
    if (err.validationErrors.length > 0) {
      const formatted = err.validationErrors.map((validationErr) =>
        formatValidationError(validationErr),
      );
      if (err.message.trim().length > 0) {
        return [err.message, ...formatted];
      }
      return formatted;
    }
    return [err.message.trim().length > 0 ? err.message : fallback];
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return [err.message];
  }
  return [fallback];
}

function getNodeIdPrefix(kind: NodeKindTag): string {
  switch (kind) {
    case 'Input':
      return 'input';
    case 'Harness':
      return 'harness';
    case 'LoopController':
      return 'loop';
    default:
      return kind satisfies never;
  }
}

function allocateNodeId(
  existingNodes: readonly FlowNode[],
  kind: NodeKindTag,
): NodeId {
  const existingIds = new Set<string>(existingNodes.map((node) => node.id));
  const prefix = getNodeIdPrefix(kind);
  let index = existingNodes.length + 1;
  while (existingIds.has(`${prefix}-${String(index)}`)) {
    index += 1;
  }
  return `${prefix}-${String(index)}`;
}

function allocateNodePosition(existingCount: number): NodePosition {
  const col = existingCount % 4;
  const row = Math.floor(existingCount / 4) % 4;
  return {
    x: 120 + col * 140,
    y: 120 + row * 120,
  };
}

export function FlowWorkbench(props: FlowWorkbenchProps): ReactElement {
  const {
    apiBaseUrl,
    apiClient,
    spec002Client,
    spec003Client,
    registry,
    renderSessionWorkspace,
    onOpenNewSessionModal,
  } = props;

  const resolvedApiBaseUrl = useMemo<string>(
    () => apiBaseUrl ?? resolveApiBaseUrl(),
    [apiBaseUrl],
  );

  const resolvedApiClient = useMemo<FlowApiClient>(
    () => apiClient ?? createFlowApiClient(resolvedApiBaseUrl),
    [apiClient, resolvedApiBaseUrl],
  );

  const resolvedSpec002Client = useMemo<Spec002ApiClient>(
    () => spec002Client ?? createSpec002ApiClient(resolvedApiBaseUrl),
    [spec002Client, resolvedApiBaseUrl],
  );

  const resolvedSpec003Client = useMemo<Spec003ApiClient>(
    () => spec003Client ?? createSpec003ApiClient(resolvedApiBaseUrl),
    [spec003Client, resolvedApiBaseUrl],
  );

  const resolvedRegistry = useMemo<PluginRegistry>(
    () => registry ?? createDefaultPluginRegistry(),
    [registry],
  );

  const activePage = useNavigationStore((state) => state.activePage);
  const activeSessionTab = useNavigationStore(
    (state) => state.activeSessionTab,
  );
  const activeProject = useNavigationStore(selectActiveProject);
  const setActivePage = useNavigationStore((state) => state.setActivePage);
  const setActiveSessionTab = useNavigationStore(
    (state) => state.setActiveSessionTab,
  );
  const closeSession = useNavigationStore((state) => state.closeSession);
  const openSession = useNavigationStore((state) => state.openSession);
  const activeBackendProjectId = useProjectStore(
    (state) => state.activeProjectId,
  );
  const workspaceProjects = useProjectStore((state) => state.projects);
  const rosterAgents = useAgentRosterStore((state) => state.agents);

  const flowId = useFlowGraphStore((state) => state.flowId);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const validationErrors = useFlowGraphStore((state) => state.validationErrors);
  const lastConnectionError = useFlowGraphStore(
    (state) => state.lastConnectionError,
  );
  const clearConnectionError = useFlowGraphStore(
    (state) => state.clearConnectionError,
  );
  const loadFlow = useFlowGraphStore((state) => state.loadFlow);
  const addNode = useFlowGraphStore((state) => state.addNode);
  const updateNode = useFlowGraphStore((state) => state.updateNode);
  const removeNode = useFlowGraphStore((state) => state.removeNode);
  const selectNode = useFlowGraphStore((state) => state.selectNode);

  const [edgeMode, setEdgeMode] = useState<EdgeKind>('Forward');
  const [savedFlows, setSavedFlows] = useState<readonly FlowSummary[]>([]);
  const [isSaving, setIsSaving] = useState<boolean>(false);
  const [isStartingRun, setIsStartingRun] = useState<boolean>(false);
  const [isCancellingRun, setIsCancellingRun] = useState<boolean>(false);
  const [isLoadingFlow, setIsLoadingFlow] = useState<boolean>(false);
  const [apiErrors, setApiErrors] = useState<readonly string[]>([]);
  const [isNewSessionModalOpen, setIsNewSessionModalOpen] =
    useState<boolean>(false);

  const unsubscribeStreamRef = useRef<(() => void) | null>(null);
  const lastWorkspaceLoadRef = useRef<{
    readonly client: Spec002ApiClient;
    readonly projectId: ProjectId;
  } | null>(null);

  const disconnectRunStream = useCallback((): void => {
    const activeUnsub = unsubscribeStreamRef.current;
    if (activeUnsub !== null) {
      unsubscribeStreamRef.current = null;
      activeUnsub();
    }
  }, []);

  const attachRunStream = useCallback(
    (started: StartRunResponse): void => {
      disconnectRunStream();
      const telemetry = useRunTelemetryStore.getState();
      telemetry.beginRun(started.run_id);
      if (started.status !== 'Queued') {
        telemetry.applyRunEvent({
          RunStateChanged: {
            run_id: started.run_id,
            status: started.status,
            timestamp_unix_ms: Date.now(),
            error: null,
          },
        });
      }
      const unsubscribe = resolvedApiClient.connectRunEvents(started.run_id, {
        onEvent: (event: RunEvent): void => {
          useRunTelemetryStore.getState().applyRunEvent(event);
        },
        onStateChange: (wsState: WebSocketConnectionState): void => {
          useRunTelemetryStore.getState().setWsState(wsState);
        },
      });
      unsubscribeStreamRef.current = unsubscribe;
    },
    [disconnectRunStream, resolvedApiClient],
  );

  useEffect(() => {
    return (): void => {
      disconnectRunStream();
    };
  }, [disconnectRunStream]);

  useEffect(() => {
    let cancelled = false;
    void resolvedApiClient
      .listFlows()
      .then((flows) => {
        if (!cancelled) {
          setSavedFlows(flows);
        }
      })
      .catch((): void => {
        // Silent on initial boot if daemon is offline; users can retry via refresh.
      });
    return (): void => {
      cancelled = true;
    };
  }, [resolvedApiClient]);

  useEffect(() => {
    void useSessionStore
      .getState()
      .loadSessions(resolvedSpec003Client)
      .catch((): void => {
        // Silent fallback on boot; store seeds starter sessions when offline.
      });
  }, [resolvedSpec003Client]);

  useEffect(() => {
    let projectsBootError: string | null = null;
    const silentProjectsClient: Spec002ApiClient = {
      ...resolvedSpec002Client,
      listProjects: async (): Promise<Project[]> => {
        try {
          return await resolvedSpec002Client.listProjects();
        } catch (err: unknown) {
          projectsBootError =
            err instanceof Error
              ? err.message
              : 'An unexpected error occurred.';
          throw err;
        }
      },
    };

    void useProjectStore
      .getState()
      .loadProjects(silentProjectsClient)
      .then(() => {
        if (
          projectsBootError !== null &&
          useProjectStore.getState().errorMessage === projectsBootError &&
          Object.keys(useProjectStore.getState().fieldErrors).length === 0
        ) {
          useProjectStore.getState().clearErrors();
        }
      })
      .catch((): void => {
        // Silent on initial boot if daemon is offline.
      });

    let providersBootError: string | null = null;
    let agentsBootError: string | null = null;
    const silentAgentsClient: Spec002ApiClient = {
      ...resolvedSpec002Client,
      getProviders: async (refresh?: boolean): Promise<DetectedProvider[]> => {
        try {
          return await resolvedSpec002Client.getProviders(refresh);
        } catch (err: unknown) {
          providersBootError =
            err instanceof Error
              ? err.message
              : 'An unexpected error occurred.';
          throw err;
        }
      },
      listAgents: async (projectId?: ProjectId): Promise<AgentProfile[]> => {
        try {
          return await resolvedSpec002Client.listAgents(projectId);
        } catch (err: unknown) {
          agentsBootError =
            err instanceof Error
              ? err.message
              : 'An unexpected error occurred.';
          throw err;
        }
      },
    };

    void Promise.all([
      useAgentRosterStore.getState().loadProviders(silentAgentsClient),
      useAgentRosterStore.getState().loadAgents(silentAgentsClient),
    ])
      .then(() => {
        const currentError = useAgentRosterStore.getState().errorMessage;
        if (
          currentError !== null &&
          (currentError === providersBootError ||
            currentError === agentsBootError) &&
          Object.keys(useAgentRosterStore.getState().fieldErrors).length === 0
        ) {
          useAgentRosterStore.getState().clearErrors();
        }
      })
      .catch((): void => {
        // Silent on initial boot if daemon is offline.
      });
  }, [resolvedSpec002Client]);

  useEffect(() => {
    if (activeBackendProjectId === null) {
      const previous = lastWorkspaceLoadRef.current;
      lastWorkspaceLoadRef.current = null;
      if (previous !== null) {
        void useAgentRosterStore
          .getState()
          .loadAgents(resolvedSpec002Client)
          .catch((): void => {
            // Silent fallback if daemon is unavailable.
          });
      }
      return;
    }

    const alreadyLoaded =
      lastWorkspaceLoadRef.current !== null &&
      lastWorkspaceLoadRef.current.client === resolvedSpec002Client &&
      lastWorkspaceLoadRef.current.projectId === activeBackendProjectId;
    if (alreadyLoaded) {
      return;
    }

    lastWorkspaceLoadRef.current = {
      client: resolvedSpec002Client,
      projectId: activeBackendProjectId,
    };

    void useProjectStore
      .getState()
      .loadProjectWorkspace(resolvedSpec002Client, activeBackendProjectId)
      .catch((): void => {
        // Store surfaces workspace errors inline.
      });
    void useAgentRosterStore
      .getState()
      .loadAgents(resolvedSpec002Client, activeBackendProjectId)
      .catch((): void => {
        // Store surfaces roster errors inline.
      });
  }, [activeBackendProjectId, resolvedSpec002Client]);

  const handleRefreshSavedFlows = useCallback((): void => {
    void resolvedApiClient
      .listFlows()
      .then((flows) => {
        setSavedFlows(flows);
      })
      .catch((err: unknown) => {
        setApiErrors(
          formatApiErrorMessages(err, 'Failed to fetch saved flows.'),
        );
      });
  }, [resolvedApiClient]);

  const handleSelectSavedFlow = useCallback(
    (targetFlowId: FlowId): void => {
      setActivePage('flows');
      setIsLoadingFlow(true);
      setApiErrors([]);
      void resolvedApiClient
        .getFlow(targetFlowId)
        .then((graph) => {
          disconnectRunStream();
          useRunTelemetryStore.getState().reset();
          loadFlow(graph);
        })
        .catch((err: unknown) => {
          setApiErrors(formatApiErrorMessages(err, 'Failed to load flow.'));
        })
        .finally(() => {
          setIsLoadingFlow(false);
        });
    },
    [disconnectRunStream, loadFlow, resolvedApiClient, setActivePage],
  );

  const handleApplyProjectRepo = useCallback(
    (project: ProjectEntry): void => {
      useFlowGraphStore.getState().applyProjectRepoPath(project.repoPath);
      setActivePage('flows');
    },
    [setActivePage],
  );

  const handleCreateNewFlowForProject = useCallback(
    (project: ProjectEntry): void => {
      disconnectRunStream();
      useRunTelemetryStore.getState().reset();
      setApiErrors([]);
      loadFlow(createBoundedLoopFlow(project.repoPath));
      setActivePage('flows');
    },
    [disconnectRunStream, loadFlow, setActivePage],
  );

  const handleOpenFlows = useCallback((): void => {
    setActivePage('flows');
  }, [setActivePage]);

  const handleOpenWatch = useCallback((): void => {
    setActivePage('watch');
  }, [setActivePage]);

  const handleOpenAgentLibrary = useCallback((): void => {
    setActivePage('agents');
  }, [setActivePage]);

  const handleSelectWorkspaceProject = useCallback(
    (projectId: ProjectId | null): void => {
      useNavigationStore.getState().closeSession();
      if (projectId === null) {
        lastWorkspaceLoadRef.current = null;
        void useProjectStore
          .getState()
          .selectProject(resolvedSpec002Client, null);
        void useAgentRosterStore
          .getState()
          .loadAgents(resolvedSpec002Client);
        setActivePage('home');
        return;
      }

      lastWorkspaceLoadRef.current = {
        client: resolvedSpec002Client,
        projectId,
      };
      setActivePage('home');
      void useProjectStore
        .getState()
        .selectProject(resolvedSpec002Client, projectId);
      void useAgentRosterStore
        .getState()
        .loadAgents(resolvedSpec002Client, projectId);
    },
    [resolvedSpec002Client, setActivePage],
  );

  const handleBrowseDirectory = useCallback(
    (
      path?: string,
      includeHidden?: boolean,
    ): Promise<BrowseDirectoryResponse> =>
      resolvedSpec003Client.browseDirectory(path, includeHidden),
    [resolvedSpec003Client],
  );

  const handleCreateDirectory = useCallback(
    (parentPath: string, dirName: string): Promise<BrowseDirectoryResponse> =>
      resolvedSpec003Client.createDirectory({
        parent_path: parentPath,
        name: dirName,
      }),
    [resolvedSpec003Client],
  );

  const handleRunSingleAgentFlow = useCallback(
    async (
      projectId: ProjectId,
      req: RunSingleAgentFlowRequest,
    ): Promise<StartRunResponse> => {
      const started = await resolvedSpec002Client.runSingleAgentFlow(
        projectId,
        req,
      );
      attachRunStream(started);
      return started;
    },
    [attachRunStream, resolvedSpec002Client],
  );

  const handleAddNodeKind = useCallback(
    (kind: NodeKindTag): void => {
      const currentNodes = useFlowGraphStore.getState().nodes;
      const plugin = resolvedRegistry.nodes[kind];
      const nextId = allocateNodeId(currentNodes, kind);
      const nextPos = allocateNodePosition(currentNodes.length);
      const createdNode = plugin.createDefaultNode(nextId, nextPos);
      addNode(createdNode);
    },
    [addNode, resolvedRegistry],
  );

  const handleSave = useCallback((): void => {
    const graph = useFlowGraphStore.getState().toFlowGraph();
    const previouslySelected = useFlowGraphStore.getState().selectedNodeId;
    setIsSaving(true);
    setApiErrors([]);
    void resolvedApiClient
      .saveFlow(graph)
      .then((saved) => {
        loadFlow(saved);
        if (
          previouslySelected !== null &&
          saved.nodes.some((node) => node.id === previouslySelected)
        ) {
          selectNode(previouslySelected);
        }
        return resolvedApiClient
          .listFlows()
          .then((flows) => {
            setSavedFlows(flows);
          })
          .catch((): void => {
            // Save succeeded; ignore optional list refresh errors.
          });
      })
      .catch((err: unknown) => {
        setApiErrors(formatApiErrorMessages(err, 'Failed to save flow.'));
      })
      .finally(() => {
        setIsSaving(false);
      });
  }, [loadFlow, resolvedApiClient, selectNode]);

  const handleRun = useCallback((): void => {
    const graphState = useFlowGraphStore.getState();
    if (graphState.validationErrors.length > 0) {
      setApiErrors(
        graphState.validationErrors.map((err) => formatValidationError(err)),
      );
      return;
    }

    disconnectRunStream();
    setIsStartingRun(true);
    setApiErrors([]);

    void resolvedApiClient
      .startRun(graphState.flowId)
      .then((started) => {
        attachRunStream(started);
      })
      .catch((err: unknown) => {
        setApiErrors(formatApiErrorMessages(err, 'Failed to start flow run.'));
      })
      .finally(() => {
        setIsStartingRun(false);
      });
  }, [attachRunStream, disconnectRunStream, resolvedApiClient]);

  const handleCancel = useCallback((): void => {
    const activeRunId = useRunTelemetryStore.getState().activeRunId;
    if (activeRunId === null) {
      return;
    }
    setIsCancellingRun(true);
    setApiErrors([]);
    void resolvedApiClient
      .cancelRun(activeRunId)
      .then((response) => {
        if (response.cancelled) {
          const current = useRunTelemetryStore.getState();
          if (
            current.activeRunId === response.run_id &&
            (current.runStatus === 'Queued' || current.runStatus === 'Running')
          ) {
            current.applyRunEvent({
              RunStateChanged: {
                run_id: response.run_id,
                status: 'Cancelled',
                timestamp_unix_ms: Date.now(),
                error: null,
              },
            });
          }
        }
      })
      .catch((err: unknown) => {
        setApiErrors(formatApiErrorMessages(err, 'Failed to cancel run.'));
      })
      .finally(() => {
        setIsCancellingRun(false);
      });
  }, [resolvedApiClient]);

  const handleCloseInspector = useCallback((): void => {
    selectNode(null);
  }, [selectNode]);

  const handleDismissBanner = useCallback((): void => {
    clearConnectionError();
    setApiErrors([]);
  }, [clearConnectionError]);

  const selectedNode: FlowNode | null = useMemo(
    () =>
      selectedNodeId !== null
        ? (nodes.find((node) => node.id === selectedNodeId) ?? null)
        : null,
    [nodes, selectedNodeId],
  );

  const bannerMessages = useMemo<readonly string[]>(() => {
    const messages: string[] = [];
    if (lastConnectionError !== null && lastConnectionError.length > 0) {
      messages.push(lastConnectionError);
    }
    for (const validationError of validationErrors) {
      messages.push(formatValidationError(validationError));
    }
    for (const apiError of apiErrors) {
      messages.push(apiError);
    }
    return messages;
  }, [lastConnectionError, validationErrors, apiErrors]);

  const bannerTitle =
    lastConnectionError !== null
      ? 'Connection Rejected'
      : apiErrors.length > 0
        ? 'API / Validation Error'
        : 'Graph Validation Error';

  const canDismissBanner = lastConnectionError !== null || apiErrors.length > 0;

  const defaultOpenNewSessionModal = useCallback((): void => {
    setIsNewSessionModalOpen(true);
  }, []);

  const effectiveOpenNewSessionModal =
    onOpenNewSessionModal ?? defaultOpenNewSessionModal;

  const defaultRenderSessionWorkspace = useCallback(
    (session: Session): ReactElement => (
      <SessionWorkspace
        session={session}
        activeTab={activeSessionTab}
        agents={rosterAgents}
        spec003Client={resolvedSpec003Client}
        onChangeTab={setActiveSessionTab}
        onBackToHome={closeSession}
        onOpenGlobalDashboard={(): void => {
          closeSession();
          setActivePage('dashboard');
        }}
      />
    ),
    [
      activeSessionTab,
      closeSession,
      resolvedSpec003Client,
      rosterAgents,
      setActivePage,
      setActiveSessionTab,
    ],
  );

  const effectiveRenderSessionWorkspace =
    renderSessionWorkspace ?? defaultRenderSessionWorkspace;

  return (
    <div
      data-testid="flow-workbench"
      className="flex h-screen w-screen overflow-hidden bg-[#0b0b0d] text-zinc-100"
    >
      <AppSidebar
        savedFlows={savedFlows}
        activeFlowId={flowId}
        flowNodeCount={nodes.length}
        onSelectFlow={handleSelectSavedFlow}
        onCreateNewFlowForProject={handleCreateNewFlowForProject}
        onApplyProjectRepo={handleApplyProjectRepo}
        onSelectWorkspaceProject={handleSelectWorkspaceProject}
        onOpenAgentLibrary={handleOpenAgentLibrary}
        onBrowseDirectory={handleBrowseDirectory}
        onCreateDirectory={handleCreateDirectory}
      />

      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        {activePage === 'flows' ? (
          <>
            <WorkbenchToolbar
              edgeMode={edgeMode}
              savedFlows={savedFlows}
              isSaving={isSaving}
              isStartingRun={isStartingRun}
              isCancellingRun={isCancellingRun}
              isLoadingFlow={isLoadingFlow}
              onChangeEdgeMode={setEdgeMode}
              onSelectSavedFlow={handleSelectSavedFlow}
              onRefreshSavedFlows={handleRefreshSavedFlows}
              onAddNodeKind={handleAddNodeKind}
              onSave={handleSave}
              onRun={handleRun}
              onCancel={handleCancel}
            />

            {bannerMessages.length > 0 ? (
              <div className="shrink-0 border-b border-zinc-800 bg-[#0b0b0d] px-3 py-2">
                <ErrorBanner
                  title={bannerTitle}
                  messages={bannerMessages}
                  testId="workbench-error-banner"
                  {...(canDismissBanner
                    ? { onDismiss: handleDismissBanner }
                    : {})}
                />
              </div>
            ) : null}

            <main className="relative flex min-h-0 flex-1 overflow-hidden">
              <div className="h-full min-w-0 flex-1">
                <FlowCanvas registry={resolvedRegistry} edgeMode={edgeMode} />
              </div>

              {selectedNode !== null ? (
                <LazyInspectorHost
                  node={selectedNode}
                  registry={resolvedRegistry}
                  apiBaseUrl={resolvedApiBaseUrl}
                  onClose={handleCloseInspector}
                  onUpdateNode={updateNode}
                  onDeleteNode={removeNode}
                />
              ) : null}
            </main>
          </>
        ) : (
          <WorkspacePages
            activePage={activePage}
            activeProject={activeProject}
            savedFlows={savedFlows}
            spec002Client={resolvedSpec002Client}
            spec003Client={resolvedSpec003Client}
            onOpenFlows={handleOpenFlows}
            onOpenWatch={handleOpenWatch}
            onSelectFlow={handleSelectSavedFlow}
            onSelectWorkspaceProject={handleSelectWorkspaceProject}
            onRunSingleAgentFlow={handleRunSingleAgentFlow}
            onBrowseDirectory={handleBrowseDirectory}
            onCreateDirectory={handleCreateDirectory}
            renderSessionWorkspace={effectiveRenderSessionWorkspace}
            onOpenNewSessionModal={effectiveOpenNewSessionModal}
          />
        )}
      </div>

      <NewSessionModal
        isOpen={isNewSessionModalOpen}
        projects={workspaceProjects}
        defaultProjectId={activeBackendProjectId}
        agents={rosterAgents}
        spec003Client={resolvedSpec003Client}
        onClose={(): void => {
          setIsNewSessionModalOpen(false);
        }}
        onCreated={(created): void => {
          setIsNewSessionModalOpen(false);
          openSession(created.id, 'graph');
        }}
      />
    </div>
  );
}
