import { Suspense, useCallback, useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  EdgeInteraction,
  EdgeKind,
  FlowConfigFile,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  FlowTemplateId,
  HarnessOverview,
  InstantiateTemplateResponse,
  InvocationRecord,
  PluginRegistry,
  Project,
  ProjectId,
  RecentlyDeletedItem,
  RunEvent,
  RunProjectFlowRequest,
  RunStatus,
  SearchHit,
  Session,
  StartRunResponse,
  TurnStatus,
} from '@prometheon/contracts';
import { PlanWindowsContext } from '@prometheon/contracts';
import { usePlanMeterView } from './plans/PlanMeterStrip';
import { DashboardClientContext } from './dashboard/dashboardClientContext';
import {
  FlowApiError,
  createBlankTurnAwareFlow,
  createChatApiClient,
  createDisclaimerApiClient,
  createDashboardApiClient,
  createEnvironmentApiClient,
  createEstimateApiClient,
  createFlowApiClient,
  createGitDeliveryApiClient,
  createTakeBackApiClient,
  createHarnessConfigApiClient,
  createLanguagesApiClient,
  createSettingsApiClient,
  createSpec002ApiClient,
  createSearchApiClient,
  createSpec003ApiClient,
  createVersionsApiClient,
  extractConcurrencyConflict,
  instantiateFlowFromTemplate,
  selectActiveProjectRecord,
  selectAttentionCount,
  sessionHasEnded,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useAppSettingsStore,
  useAttentionStore,
  useCatalogStore,
  useConnectionStore,
  useDisclaimerStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useRunningLinesStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  CatalogApiClient,
  ArtifactsApiClient,
  AttentionStoreState,
  DisclaimerApiClient,
  EnvironmentApiClient,
  InvocationsApiClient,
  LimitsApiClient,
  FlowApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  LanguagesApiClient,
  SettingsApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  StorageApiClient,
  ThemesApiClient,
  VersionsApiClient,
  WebSocketConnectionState,
  WorkerApiClient,
} from '@prometheon/domain';
import { LimitHoldsProvider, NodeHarnessesProvider } from '@prometheon/nodes';
import {
  AgentAvatarUrlsContext, ErrorBoundary, GlossaryNavigationProvider, I18nProvider, LiveAnnouncer, MAIN_CONTENT_ID, SkipToContentLink, ThemeProvider, Toaster,
  TooltipProvider, glossaryTerms, translate, useAnnounceTransition, useI18n, useThemeSlot,
} from '@prometheon/ui';
import type { CreateFolderOptions, GlossaryTermId } from '@prometheon/ui';
import { TryExampleHost } from './examples/TryExampleHost';
import { ConnectionStatusStrip, readBuildVersion } from './ConnectionStatusStrip';
import { NotificationPrompt } from './NotificationPrompt';
import { connectionErrorText } from './connectionErrorText';
import { validationErrorText } from './flows/validationWords';
import { LimitHoldStrip } from './components/LimitHoldStrip';
import { RecoveryBannerStrip } from './RecoveryBannerStrip';
import { StartupWarningStrip } from './workspace/StartupWarningStrip';
import { SafeThemeBanner } from './settings/SafeThemeBanner';
import { ThemeKeepBar } from './settings/ThemeKeepBar';
import { useThemesClient } from './settings/ThemePackProvider';
import { enterSafeTheme } from './settings/themeRuntimeHost';
import { shouldAutoOpenSetupWizard, useSetupWizardStore } from './onboarding/setupWizardStore';
import { ExecutionDisclaimerDialog } from './trust/ExecutionDisclaimerPanel';
import { triggerNavFromKeyboard, useAppNavRegions } from './shell/nav/AppNav';
import { ShellLayout } from './shell/ShellLayout';
import type { DedicatedFlowGraphViewProps } from './flows/DedicatedFlowGraphView';
import type { FlowsOverviewPageProps } from './flows/FlowsOverviewPage';
import type { FlowsStartWith } from './flows/FlowRunFacts';
import {
  LazyDedicatedFlowGraphView,
  LazyFirstRunSetupWizard,
  LazyFlowsOverviewPage,
  LazyGlobalCommandPalette,
  LazyNewSessionModal,
  LazySessionWorkspace,
} from './lazyRoutes';
import { resolveApiBaseUrl } from './origin';
import { AddProjectModalHost, useProjectEditor } from './home/NewProjectForm';
import { WorkspacePages } from './pages/WorkspacePages';
import { createShellPluginRegistry } from './shellRegistry';
import type { GlobalCommandPaletteProps, PaletteEntry } from './search/GlobalCommandPalette';
import { KeyboardShortcutsModal } from './search/KeyboardShortcutsModal';
import { openNextNeedsYou, useAppShortcuts, useOpenKeyboardShortcutsRequest } from './search/appShortcuts';
import { useThisSessionCommands } from './search/sessionCommands';
import { daemonAgentAvatarUrls } from './agentAvatarUrls';
import type { NewSessionModalProps } from './session/NewSessionModal';
import { useCreatedFlowGraphs } from './session/newSession/useCreatedFlowGraphs';
import type { CreatedFlowReader } from './session/newSession/useCreatedFlowGraphs';
import type { SessionWorkspaceProps } from './session/SessionWorkspace';
import { VersionRecoveryOverlay } from './versions/UndoBanner';
import type { ConflictState, UndoActionState } from './versions/UndoBanner';

export interface FlowWorkbenchProps {
  readonly apiBaseUrl?: string;
  readonly apiClient?: FlowApiClient;
  readonly spec002Client?: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  /** Reads who Git commits as (`/api/git/identity`). */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly disclaimerClient?: DisclaimerApiClient | undefined;
  /** The model catalog client, injected by `main.tsx`. Without one the catalog is never fetched. */
  readonly catalogClient?: CatalogApiClient | null | undefined;
  /** The settings client, injected by `main.tsx`. Without one the local model server is never checked at start. */
  readonly workerClient?: WorkerApiClient | null | undefined;
  /** Storage usage, backup, restore and daily backup settings (`/api/storage`), injected by `main.tsx`. */
  readonly storageClient?: StorageApiClient | null | undefined;
  /** Session artifacts, injected by `main.tsx`. Without one nothing is fetched. */
  readonly artifactsClient?: ArtifactsApiClient | null | undefined;
  /** Reads invocations' tool calls, injected by `main.tsx`. Without one nothing is fetched. */
  readonly invocationsClient?: InvocationsApiClient | null | undefined;
  /** Held CLIs (`/api/limits`), injected by `main.tsx`. Without one no hold is shown. */
  readonly limitsClient?: LimitsApiClient | null | undefined;
  /** Installed theme packs (`/api/themes`), injected by `main.tsx` or `ThemePackProvider`. */
  readonly themesClient?: ThemesApiClient | null | undefined;
  /** Installed language packs (`/api/languages`), injected by `main.tsx`. */
  readonly languagesClient?: LanguagesApiClient | null | undefined;
  /** Session orchestrator settings (`/api/settings/orchestrator`), optional override for tests. */
  readonly settingsApiClient?: SettingsApiClient | null | undefined;
  /** Enables first-run auto-open of the guided setup wizard; `main.tsx` enables it, defaults to false for tests. */
  readonly enableFirstRunWizard?: boolean | undefined;
  readonly registry?: PluginRegistry;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
  /** Reads the daemon's version (`GET /api/health`); defaults to the daemon at `apiBaseUrl`. */
  readonly healthClient?: Pick<EnvironmentApiClient, 'getHealth'> | undefined;
  /** The version this page was built as; defaults to the build's own. */
  readonly clientVersion?: string | null | undefined;
}

type FlowsSubView = 'directory' | 'graph';

function formatApiErrorMessages(
  err: unknown,
  fallback: string,
  graph?: FlowGraph | null,
): string[] {
  if (err instanceof FlowApiError) {
    if (err.validationErrors.length > 0) {
      const formatted = err.validationErrors.map((validationErr) =>
        validationErrorText(validationErr, graph),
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

function normalizeLoadedFlowLayout(graph: FlowGraph): FlowGraph {
  const withAnchors =
    (graph.ui_meta?.turns.length ?? 0) > 0
      ? turnRoundFlowEngine.ensureStartAndEndNodes(graph)
      : graph;
  if (
    (withAnchors.ui_meta?.turns.length ?? 0) > 0 &&
    turnRoundFlowEngine.hasNodeCardOverlap(withAnchors)
  ) {
    return turnRoundFlowEngine.autoLayoutFlowGraph(withAnchors);
  }
  return withAnchors;
}

const RUN_WORDS: Readonly<Record<RunStatus, string>> = {
  Queued: 'is queued', Running: 'is running', Succeeded: 'finished', Failed: 'failed', Cancelled: 'was stopped', Interrupted: 'was interrupted',
};
const TURN_WORDS: Readonly<Record<TurnStatus, string>> = {
  Pending: 'is waiting to start', Running: 'is running', WaitingForYou: 'is waiting for you', Done: 'is done', Skipped: 'was skipped', Failed: 'failed',
};

/**
 * What the live region says: a run's, the open session's turn's and the connection's state when it
 * changes. Only states are read, never a clock or a stream line, so nothing is said each second.
 */
export function ShellAnnouncements(): null {
  const { locale } = useI18n();
  const runId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  useAnnounceTransition(`${runId ?? ''}:${runStatus ?? ''}`, runStatus === null ? '' : `The run ${RUN_WORDS[runStatus]}.`);
  const sessionId = useNavigationStore((state) => state.activeSessionId);
  const turnAnnouncement = useSessionStore((state) => {
    if (sessionId === null) return '';
    const session = state.sessions.find((s) => s.id === sessionId);
    if (session === undefined || session.active_turn_id === null) return '';
    const turn = session.turns.find((t) => t.id === session.active_turn_id);
    return turn === undefined
      ? ''
      : `${turn.id}:${turn.status}\0Turn “${turn.title}” ${TURN_WORDS[turn.status]}.`;
  });
  const sep = turnAnnouncement.indexOf('\0');
  const turnKey = sep < 0 ? '' : turnAnnouncement.slice(0, sep);
  const turnText = sep < 0 ? '' : turnAnnouncement.slice(sep + 1);
  useAnnounceTransition(turnKey, turnText, sessionId ?? '');
  const offline = useConnectionStore((state) => state.reach === 'offline');
  // "Back online" is said by its toast, which is read out: said once, never twice.
  useAnnounceTransition(offline ? 'offline' : 'reachable', offline ? translate(locale, 'connection.offline') : '');
  return null;
}

/** A term's Learn more and its palette row: the Glossary page at that term. */
function openGlossaryTerm(term: GlossaryTermId): void {
  useNavigationStore.getState().openGlossary(term);
}

/** Isolates the 60s plan-meter clock so minute ticks never re-render the root workbench shell. */
function PlanWindowsProvider(props: { readonly children: ReactNode }): ReactElement {
  const planWindows = usePlanMeterView();
  return (
    <PlanWindowsContext.Provider value={planWindows}>
      {props.children}
    </PlanWindowsContext.Provider>
  );
}

/** The served CLIs for flow nodes (their names and Multi-agent ways), read in a leaf so the root stays still. */
function ConnectedNodeHarnessesProvider(props: { readonly children: ReactNode }): ReactElement {
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  return <NodeHarnessesProvider harnesses={harnesses}>{props.children}</NodeHarnessesProvider>;
}

/** Isolates limit-hold telemetry updates so telemetry changes never re-render the root workbench. */
function ConnectedLimitHoldsProvider(props: {
  readonly loadInvocation: ((invocationId: string) => Promise<InvocationRecord>) | null;
  readonly children: ReactNode;
}): ReactElement {
  const limitHolds = useRunTelemetryStore((state) => state.limitHolds);
  return (
    <LimitHoldsProvider holds={limitHolds} loadInvocation={props.loadInvocation}>
      {props.children}
    </LimitHoldsProvider>
  );
}

function ConnectedLimitHoldStrip(props: {
  readonly client: LimitsApiClient | null | undefined;
}): ReactElement {
  const rosterHarnesses = useAgentRosterStore((state) => state.harnesses);
  const rosterAgents = useAgentRosterStore((state) => state.agents);
  const savedCatalog = useCatalogStore((state) => state.saved);
  return (
    <LimitHoldStrip
      client={props.client}
      harnesses={rosterHarnesses}
      agents={rosterAgents}
      catalog={savedCatalog}
    />
  );
}

/** Reads the live flow graph inside leaf views only, keeping root FlowWorkbench free of 60 Hz graph churn. */
function useActiveFlowGraph(): FlowGraph {
  const { flowId, name, description, nodes, edges, flowUiMeta } = useFlowGraphStore(
    useShallow((state) => ({
      flowId: state.flowId,
      name: state.name,
      description: state.description,
      nodes: state.nodes,
      edges: state.edges,
      flowUiMeta: state.flowUiMeta,
    })),
  );
  return useMemo<FlowGraph>(
    () => ({
      id: flowId,
      name,
      description,
      nodes: [...nodes],
      edges: [...edges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    }),
    [flowId, name, description, nodes, edges, flowUiMeta],
  );
}

function mergeKnownFlows(
  flowTemplates: readonly FlowGraph[],
  createdFlows: readonly FlowGraph[],
  activeFlowGraph: FlowGraph,
): readonly FlowGraph[] {
  const byId = new Map<FlowId, FlowGraph>();
  for (const flow of flowTemplates) {
    byId.set(flow.id, flow);
  }
  for (const flow of createdFlows) {
    byId.set(flow.id, flow);
  }
  byId.set(activeFlowGraph.id, activeFlowGraph);
  return [...byId.values()];
}

function ConnectedFlowsOverviewPage(
  props: Omit<FlowsOverviewPageProps, 'activeFlowGraph'>,
): ReactElement {
  const activeFlowGraph = useActiveFlowGraph();
  return <LazyFlowsOverviewPage {...props} activeFlowGraph={activeFlowGraph} />;
}

interface ConnectedDedicatedFlowGraphViewProps
  extends Omit<
    DedicatedFlowGraphViewProps,
    | 'rosterAgents'
    | 'selectedNode'
    | 'bannerTitle'
    | 'bannerMessages'
    | 'canDismissBanner'
    | 'onUpdateNode'
    | 'onDeleteNode'
  > {
  readonly apiErrors: readonly string[];
}

const EMPTY_BANNER_MESSAGES: readonly string[] = [];

function ConnectedDedicatedFlowGraphView(
  props: ConnectedDedicatedFlowGraphViewProps,
): ReactElement {
  const { apiErrors, ...viewProps } = props;
  const rosterAgents = useAgentRosterStore((state) => state.agents);
  const selectedNode = useFlowGraphStore((state) =>
    state.selectedNodeId === null
      ? null
      : (state.nodes.find((node) => node.id === state.selectedNodeId) ?? null),
  );
  const { lastConnectionError, lastConnectionErrorNote } = useFlowGraphStore(
    useShallow((state) => ({
      lastConnectionError: state.lastConnectionError,
      lastConnectionErrorNote: state.lastConnectionErrorNote,
    })),
  );
  const validationMessages = useFlowGraphStore(
    useShallow((state) => {
      if (state.validationErrors.length === 0) return EMPTY_BANNER_MESSAGES;
      const snapshotGraph = state.toFlowGraph();
      return state.validationErrors.map((validationError) =>
        validationErrorText(validationError, snapshotGraph),
      );
    }),
  );
  const { locale: bannerLocale } = useI18n();
  const handleUpdateNode = useCallback((updated: FlowNode): void => {
    useFlowGraphStore.getState().updateNode(updated);
  }, []);
  const handleDeleteNode = useCallback((nodeId: string): void => {
    useFlowGraphStore.getState().removeNode(nodeId);
  }, []);

  // Re-evaluated whenever locale changes so banner strings immediately follow language switches.
  const shownConnectionError =
    lastConnectionError === null
      ? null
      : connectionErrorText(lastConnectionError, lastConnectionErrorNote);
  const bannerMessages = useMemo<readonly string[]>(() => {
    const messages: string[] = [];
    if (shownConnectionError !== null && shownConnectionError.length > 0) {
      messages.push(shownConnectionError);
    }
    for (const msg of validationMessages) {
      messages.push(msg);
    }
    for (const apiError of apiErrors) {
      messages.push(apiError);
    }
    return messages;
  }, [shownConnectionError, validationMessages, apiErrors]);

  const bannerTitle = translate(
    bannerLocale,
    lastConnectionError !== null
      ? 'flowWorkbench.banner.connection'
      : apiErrors.length > 0
        ? 'flowWorkbench.banner.api'
        : 'flowWorkbench.banner.graph',
  );
  const canDismissBanner = lastConnectionError !== null || apiErrors.length > 0;

  return (
    <LazyDedicatedFlowGraphView
      {...viewProps}
      rosterAgents={rosterAgents}
      selectedNode={selectedNode}
      bannerTitle={bannerTitle}
      bannerMessages={bannerMessages}
      canDismissBanner={canDismissBanner}
      onUpdateNode={handleUpdateNode}
      onDeleteNode={handleDeleteNode}
    />
  );
}

interface ConnectedNewSessionModalProps
  extends Omit<NewSessionModalProps, 'projects' | 'agents' | 'flows'> {
  readonly flowTemplates: readonly FlowGraph[];
  readonly createdFlows: readonly FlowGraph[];
  /** The person's own flows the daemon lists (`GET /api/flows`); each graph is read when the form opens. */
  readonly savedFlows: readonly FlowSummary[];
  readonly flowClient: CreatedFlowReader;
}

function OpenNewSessionModal(
  props: Omit<ConnectedNewSessionModalProps, 'isOpen'>,
): ReactElement {
  const { flowTemplates, createdFlows, savedFlows, flowClient, defaultProjectId, ...modalProps } = props;
  const workspaceProjects = useProjectStore((state) => state.projects);
  const rosterAgents = useAgentRosterStore((state) => state.agents);
  const activeFlowGraph = useActiveFlowGraph();
  const listedFlows = useCreatedFlowGraphs(savedFlows, flowClient);
  // The flows made in this window win over their listed copies; the open flow wins over both.
  const ownFlows = useMemo(
    () => [...createdFlows, ...listedFlows.filter((f) => !createdFlows.some((c) => c.id === f.id))],
    [createdFlows, listedFlows],
  );
  const knownFlows = useMemo(
    () => mergeKnownFlows(flowTemplates, ownFlows, activeFlowGraph),
    [flowTemplates, ownFlows, activeFlowGraph],
  );
  const projects = useMemo(
    () =>
      workspaceProjects.filter(
        (p) => p.archived_at_utc_ms == null || p.id === defaultProjectId,
      ),
    [workspaceProjects, defaultProjectId],
  );
  const agents = useMemo(
    () => rosterAgents.filter((a) => a.ui_meta?.archived !== true),
    [rosterAgents],
  );
  return (
    <Suspense fallback={null}>
      <LazyNewSessionModal
        {...modalProps}
        isOpen
        projects={projects}
        defaultProjectId={defaultProjectId}
        agents={agents}
        flows={knownFlows}
      />
    </Suspense>
  );
}

function ConnectedNewSessionModal(
  props: ConnectedNewSessionModalProps,
): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) return null;
  return <OpenNewSessionModal {...rest} />;
}

interface ConnectedAddProjectHostProps {
  readonly openExplorerRef: { current: (() => void) | null };
  readonly spec002Client: Spec002ApiClient;
  readonly onOpenProject: (projectId: ProjectId) => void;
  readonly onBrowseDirectory: (
    path?: string,
    includeHidden?: boolean,
  ) => Promise<BrowseDirectoryResponse>;
  readonly onCheckDirectory: (path: string) => Promise<CheckDirectoryResponse>;
  readonly onCreateDirectory: (
    parentPath: string,
    name: string,
    options?: CreateFolderOptions,
  ) => Promise<BrowseDirectoryResponse>;
}

/** Isolates shell-level Add/Open Project explorer and dialog state from root FlowWorkbench renders. */
function ConnectedAddProjectHost(
  props: ConnectedAddProjectHostProps,
): ReactElement {
  const {
    openExplorerRef,
    spec002Client,
    onOpenProject,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
  } = props;
  const projectErrorMessage = useProjectStore((state) => state.errorMessage);
  const projectFieldErrors = useProjectStore((state) => state.fieldErrors);

  const handleCreateProject = useCallback(
    async (req: CreateProjectRequest): Promise<Project | null> => {
      const created = await useProjectStore
        .getState()
        .createProject(spec002Client, req);
      if (created !== null) {
        onOpenProject(created.id);
      }
      return created;
    },
    [onOpenProject, spec002Client],
  );

  const handleClearErrors = useCallback((): void => {
    useProjectStore.getState().clearErrors();
  }, []);

  const handleDeleteNoop = useCallback(
    (): Promise<boolean> => Promise.resolve(false),
    [],
  );

  const editor = useProjectEditor({
    projectErrorMessage,
    projectFieldErrors,
    onOpenProject,
    onCreateProject: handleCreateProject,
    onDeleteProject: handleDeleteNoop,
    onClearProjectErrors: handleClearErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
  });

  useLayoutEffect(() => {
    openExplorerRef.current = editor.openExplorer;
    return (): void => {
      if (openExplorerRef.current === editor.openExplorer) {
        openExplorerRef.current = null;
      }
    };
  }, [editor.openExplorer, openExplorerRef]);

  return (
    <AddProjectModalHost
      editor={editor}
      onBrowseDirectory={onBrowseDirectory}
      onCheckDirectory={onCheckDirectory}
      onCreateDirectory={onCreateDirectory}
    />
  );
}

interface ConnectedSessionWorkspaceProps
  extends Omit<
    SessionWorkspaceProps,
    'activeTab' | 'agents' | 'flows' | 'onChangeTab' | 'onBackToHome'
  > {
  readonly flowTemplates: readonly FlowGraph[];
  readonly createdFlows: readonly FlowGraph[];
}

function ConnectedSessionWorkspace(
  props: ConnectedSessionWorkspaceProps,
): ReactElement {
  const { flowTemplates, createdFlows, ...workspaceProps } = props;
  const activeSessionTab = useNavigationStore((state) => state.activeSessionTab);
  const rosterAgents = useAgentRosterStore((state) => state.agents);
  const activeFlowGraph = useActiveFlowGraph();
  const knownFlows = useMemo(
    () => mergeKnownFlows(flowTemplates, createdFlows, activeFlowGraph),
    [flowTemplates, createdFlows, activeFlowGraph],
  );
  const handleChangeTab = useCallback(
    (tab: SessionWorkspaceProps['activeTab']): void => {
      useNavigationStore.getState().setActiveSessionTab(tab);
    },
    [],
  );
  // Back to the page the session was opened from (Sessions, a project, Home...).
  const handleBackToHome = useCallback((): void => {
    useNavigationStore.getState().leaveSession();
  }, []);
  return (
    <LazySessionWorkspace
      {...workspaceProps}
      activeTab={activeSessionTab}
      agents={rosterAgents}
      flows={knownFlows}
      onChangeTab={handleChangeTab}
      onBackToHome={handleBackToHome}
    />
  );
}

interface ConnectedGlobalCommandPaletteProps
  extends Omit<GlobalCommandPaletteProps, 'needsYou' | 'entries' | 'thisSession'> {
  readonly flowTemplates: readonly FlowGraph[];
  readonly createdFlows: readonly FlowGraph[];
  readonly registry: PluginRegistry;
  readonly onUseFlowTemplate: (template: FlowGraph) => void;
}

function ConnectedGlobalCommandPalette(
  props: ConnectedGlobalCommandPaletteProps,
): ReactElement | null {
  const commandModel = useThemeSlot('command.model');
  if (!props.open && commandModel !== 'line') {
    return null;
  }
  return <MountedGlobalCommandPalette {...props} />;
}

function MountedGlobalCommandPalette(
  props: ConnectedGlobalCommandPaletteProps,
): ReactElement {
  const { flowTemplates, createdFlows, registry, onUseFlowTemplate, onGoTo, ...paletteProps } = props;
  const thisSession = useThisSessionCommands({ open: paletteProps.open, registry, flowTemplates, createdFlows, mergeFlows: mergeKnownFlows });
  const needsYou = useAttentionStore((state) => state.items);
  const rosterHarnesses = useAgentRosterStore((state) => state.harnesses);
  const { locale } = useI18n();
  // What the daemon's search does not index: templates (used as their card's Use does) and harness screens.
  const paletteEntries = useMemo<readonly PaletteEntry[]>(() => [
    ...flowTemplates.map((template): PaletteEntry => ({
      id: `template-${template.id}`,
      group: translate(locale, 'palette.templates'),
      label: template.name,
      keywords: [template.name, 'template'],
      hint: translate(locale, 'palette.useTemplate'),
      onSelect: (): void => {
        onUseFlowTemplate(template);
        onGoTo('flows');
      },
    })),
    ...rosterHarnesses.map(({ descriptor }): PaletteEntry => ({
      id: `harness-${descriptor.harness_id}`,
      group: translate(locale, 'palette.harnessScreens'),
      label: descriptor.display_name,
      keywords: [descriptor.display_name, descriptor.harness_id, descriptor.binary_name, 'harness'],
      hint: translate(locale, 'palette.openScreen'),
      onSelect: (): void => {
        useNavigationStore.getState().openHarness(descriptor.harness_id);
      },
    })),
    // Each glossary term opens where its hint's Learn more goes.
    ...Object.values(glossaryTerms(locale)).map((term): PaletteEntry => ({
      id: `glossary-${term.id}`,
      group: translate(locale, 'shell.page.glossary'),
      label: translate(locale, 'palette.glossaryTerm', { term: term.label }),
      keywords: [term.label, 'glossary'],
      hint: translate(locale, 'palette.explain'),
      onSelect: (): void => {
        openGlossaryTerm(term.id);
      },
    })),
  ], [flowTemplates, rosterHarnesses, onUseFlowTemplate, onGoTo, locale]);

  return (
    <Suspense fallback={null}>
      <LazyGlobalCommandPalette
        {...paletteProps}
        needsYou={needsYou}
        onGoTo={onGoTo}
        entries={paletteEntries}
        thisSession={thisSession}
      />
    </Suspense>
  );
}

function SetupWizardHost(props: {
  readonly enabled: boolean;
  readonly apiBaseUrl: string;
  readonly workerClient: WorkerApiClient | null;
  readonly themesClient: ThemesApiClient | null;
  readonly harnessClient: HarnessConfigApiClient;
  readonly settingsApiClient?: SettingsApiClient | null | undefined;
  readonly languagesClient?: LanguagesApiClient | null | undefined;
}): ReactElement | null {
  const { enabled, apiBaseUrl, workerClient, themesClient, harnessClient, settingsApiClient, languagesClient } = props;
  const isOpen = useSetupWizardStore((state) => state.isOpen);
  const settings = useAppSettingsStore((state) => state.settings);
  const effective = useAppSettingsStore((state) => state.effective);

  useEffect(() => {
    if (!enabled || effective === null || useSetupWizardStore.getState().autoOpenHandled) return;
    if (shouldAutoOpenSetupWizard({ enabled, settings, effective })) {
      useSetupWizardStore.getState().openForFirstRun();
    } else {
      useSetupWizardStore.getState().markAutoOpenEvaluated();
    }
  }, [enabled, settings, effective]);

  const resolvedSettingsApiClient = useMemo(
    () => settingsApiClient ?? (workerClient !== null ? createSettingsApiClient(apiBaseUrl) : null),
    [settingsApiClient, workerClient, apiBaseUrl],
  );
  const resolvedLanguagesClient = useMemo(
    () => languagesClient ?? (workerClient !== null ? createLanguagesApiClient(apiBaseUrl) : null),
    [languagesClient, workerClient, apiBaseUrl],
  );

  if (!isOpen) return null;

  return (
    <Suspense fallback={null}>
      <LazyFirstRunSetupWizard
        open={isOpen}
        onClose={(): void => { useSetupWizardStore.getState().close(); }}
        workerClient={workerClient}
        themesClient={themesClient}
        harnessClient={harnessClient}
        settingsApiClient={resolvedSettingsApiClient}
        languagesClient={resolvedLanguagesClient}
      />
    </Suspense>
  );
}

export function FlowWorkbench(props: FlowWorkbenchProps): ReactElement {
  const {
    apiBaseUrl,
    apiClient,
    spec002Client,
    spec003Client,
    harnessClient,
    versionsClient,
    identityClient,
    disclaimerClient,
    catalogClient,
    workerClient,
    storageClient,
    artifactsClient,
    invocationsClient,
    limitsClient,
    themesClient,
    languagesClient,
    settingsApiClient,
    enableFirstRunWizard = false,
    registry,
    renderSessionWorkspace,
    onOpenNewSessionModal,
    healthClient,
    clientVersion,
  } = props;
  const contextThemesClient = useThemesClient();
  const resolvedThemesClient = themesClient ?? contextThemesClient;

  const resolvedApiBaseUrl = useMemo<string>(
    () => apiBaseUrl ?? resolveApiBaseUrl(),
    [apiBaseUrl],
  );
  const agentAvatarUrls = useMemo(() => daemonAgentAvatarUrls(resolvedApiBaseUrl), [resolvedApiBaseUrl]);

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

  const resolvedHarnessClient = useMemo<HarnessConfigApiClient>(
    () => harnessClient ?? createHarnessConfigApiClient(resolvedApiBaseUrl),
    [harnessClient, resolvedApiBaseUrl],
  );

  const resolvedVersionsClient = useMemo<VersionsApiClient>(
    () => versionsClient ?? createVersionsApiClient(resolvedApiBaseUrl),
    [versionsClient, resolvedApiBaseUrl],
  );

  const resolvedIdentityClient = useMemo<GitDeliveryApiClient>(
    () => identityClient ?? createGitDeliveryApiClient(resolvedApiBaseUrl),
    [identityClient, resolvedApiBaseUrl],
  );

  const estimateClient = useMemo(() => createEstimateApiClient(resolvedApiBaseUrl), [resolvedApiBaseUrl]);
  const consumptionClient = useMemo(() => createDashboardApiClient(resolvedApiBaseUrl), [resolvedApiBaseUrl]);
  const chatClient = useMemo(() => createChatApiClient(resolvedApiBaseUrl), [resolvedApiBaseUrl]);
  const chatStreamClient = useMemo(() => resolvedApiClient.eventStreamClient?.() ?? null, [resolvedApiClient]);

  const resolvedArtifactsClient = artifactsClient ?? null;

  const resolvedRegistry = useMemo<PluginRegistry>(
    () => registry ?? createShellPluginRegistry(),
    [registry],
  );

  const activePage = useNavigationStore((state) => state.activePage);
  const activeProject = useProjectStore(selectActiveProjectRecord);
  const setActivePage = useNavigationStore((state) => state.setActivePage);
  const openSession = useNavigationStore((state) => state.openSession);
  const activeBackendProjectId = useProjectStore(
    (state) => state.activeProjectId,
  );
  // Subscribe only to flowId (changes on flow switch, never on 60 Hz node drags/edits/selection).
  const flowId = useFlowGraphStore((state) => state.flowId);
  const clearConnectionError = useFlowGraphStore(
    (state) => state.clearConnectionError,
  );
  const loadFlow = useFlowGraphStore((state) => state.loadFlow);
  const selectNode = useFlowGraphStore((state) => state.selectNode);

  const [flowsSubView, setFlowsSubView] = useState<FlowsSubView>('directory');
  // Deferring the rendered page & subview keeps the current route interactive while a lazy route
  // chunk loads (<20 ms) instead of committing a Suspense fallback for React 19's 300 ms throttle.
  const deferredActivePage = useDeferredValue(activePage);
  const deferredFlowsSubView = useDeferredValue(flowsSubView);
  const [edgeMode, setEdgeMode] = useState<EdgeKind>('Forward');
  const [edgeInteraction, setEdgeInteraction] =
    useState<EdgeInteraction>('OutputHandoff');
  const [hideTalkLines, setHideTalkLines] = useState<boolean>(false);
  const [activeTurnFilter, setActiveTurnFilter] = useState<string | null>(null);
  const [createdFlows, setCreatedFlows] = useState<readonly FlowGraph[]>([]);
  const [deletedFlowIds, setDeletedFlowIds] = useState<ReadonlySet<FlowId>>(
    () => new Set<FlowId>(),
  );
  const [flowTemplates, setFlowTemplates] = useState<readonly FlowGraph[]>([]);
  const [savedFlows, setSavedFlows] = useState<readonly FlowSummary[]>([]);
  const [isSaving, setIsSaving] = useState<boolean>(false);
  const [isStartingRun, setIsStartingRun] = useState<boolean>(false);
  const [isCancellingRun, setIsCancellingRun] = useState<boolean>(false);
  const [apiErrors, setApiErrors] = useState<readonly string[]>([]);
  const [flowConflict, setFlowConflict] = useState<ConflictState<FlowGraph> | null>(null);
  const [flowUndo, setFlowUndo] = useState<UndoActionState | null>(null);
  const [isNewSessionModalOpen, setIsNewSessionModalOpen] =
    useState<boolean>(false);

  const unsubscribeStreamRef = useRef<(() => void) | null>(null);
  const openProjectExplorerRef = useRef<(() => void) | null>(null);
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

  const [flowsStartWith, setFlowsStartWith] = useState<FlowsStartWith | null>(null);
  const [createAgentRequestSeq, setCreateAgentRequestSeq] = useState<number>(0);
  useEffect(() => {
    return useNavigationStore.subscribe((state, prevState) => {
      // Left, or its nav item pressed again from inside a flow: Flows opens on its list.
      const flowsReselected = state.activePage === 'flows' && state.pageReselectSeq !== prevState.pageReselectSeq;
      if ((prevState.activePage === 'flows' && state.activePage !== 'flows') || flowsReselected) {
        setFlowsSubView('directory');
        setFlowsStartWith(null);
      }
      if (prevState.activePage === 'agents' && state.activePage !== 'agents') {
        setCreateAgentRequestSeq(0);
      }
    });
  }, []);

  useEffect(() => {
    return (): void => {
      disconnectRunStream();
    };
  }, [disconnectRunStream]);

  useEffect(() => {
    let cancelled = false;
    void resolvedApiClient
      .listFlows({ includeArchived: true })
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
    let cancelled = false;
    void resolvedHarnessClient
      .listFlowGraphTemplates()
      .then((templates) => {
        if (!cancelled) {
          setFlowTemplates(templates.map(normalizeLoadedFlowLayout));
        }
      })
      .catch((err: unknown): void => {
        if (!cancelled) {
          setFlowTemplates([]);
          setApiErrors(
            formatApiErrorMessages(err, 'Failed to load flow templates.'),
          );
        }
      });
    return (): void => {
      cancelled = true;
    };
  }, [resolvedHarnessClient]);

  useEffect(() => {
    const client = disclaimerClient ?? createDisclaimerApiClient(resolvedApiBaseUrl);
    useDisclaimerStore.getState().setClient(client);
    return (): void => {
      if (useDisclaimerStore.getState().client === client) useDisclaimerStore.getState().setClient(null);
    };
  }, [disclaimerClient, resolvedApiBaseUrl]);

  useEffect(() => {
    const takeBack = createTakeBackApiClient(resolvedApiBaseUrl);
    useSessionStore.getState().setTakeBackClient(takeBack);
    return (): void => {
      if (useSessionStore.getState().takeBackClient === takeBack) useSessionStore.getState().setTakeBackClient(null);
    };
  }, [resolvedApiBaseUrl]);

  useEffect(() => {
    // The live views (follows, running invocations, session sockets) read the store's stream client.
    const resolvedEventStreamClient = resolvedApiClient.eventStreamClient?.() ?? null;
    useSessionStore.getState().setClient(resolvedSpec003Client);
    useSessionStore.getState().setArtifactsClient(resolvedArtifactsClient);
    useSessionStore.getState().setEventStreamClient(resolvedEventStreamClient);
    void useSessionStore
      .getState()
      .loadSessions(resolvedSpec003Client)
      .catch((): void => {
        // loadSessions records errorMessage and leaves sessions empty when the daemon is unreachable.
      });
    return (): void => {
      if (useSessionStore.getState().client === resolvedSpec003Client) {
        useSessionStore.getState().setClient(null);
      }
      if (useSessionStore.getState().artifactsClient === resolvedArtifactsClient) {
        useSessionStore.getState().setArtifactsClient(null);
      }
      if (useSessionStore.getState().eventStreamClient === resolvedEventStreamClient) {
        useSessionStore.getState().setEventStreamClient(null);
      }
    };
  }, [resolvedApiClient, resolvedSpec003Client, resolvedArtifactsClient]);

  // What waits for the person, kept current for the app's whole life on its one global socket.
  useEffect(
    () => useAttentionStore.getState().watch(resolvedSpec003Client, resolvedApiClient.eventStreamClient?.() ?? null),
    [resolvedSpec003Client, resolvedApiClient],
  );
  // Every session's list stays current on the same socket: a session that ends, starts from a
  // trigger or changes while it is not open shows so on Home and Sessions without a reload. It
  // follows the store's stream client, set just above.
  useEffect(() => (resolvedApiClient.eventStreamClient === undefined ? undefined : useSessionStore.getState().watchGlobalSessions()), [resolvedApiClient]);
  // The agents at work, read app-wide while a session goes on: Home's running lines and the
  // Sessions live dot (which lights only while an agent really works) read them.
  const sessionsGoOn = useSessionStore((state) => state.sessions.some((session) => session.deleted_at_utc_ms == null && !sessionHasEnded(session.status)));
  useEffect(() => {
    const stream = resolvedApiClient.eventStreamClient?.() ?? null;
    const getWatchActive = resolvedSpec003Client.getWatchActive;
    if (!sessionsGoOn || stream === null || getWatchActive === undefined) return undefined;
    return useRunningLinesStore.getState().start({ getWatchActive }, stream);
  }, [sessionsGoOn, resolvedSpec003Client, resolvedApiClient]);
  // Offline, catch-up and version prompts follow the same global socket's reconnects.
  useEffect(() => {
    const health = healthClient ?? createEnvironmentApiClient(resolvedApiBaseUrl);
    return useConnectionStore.getState().watch({
      stream: resolvedApiClient.eventStreamClient?.() ?? null,
      readHealth: () => health.getHealth(),
      clientVersion: clientVersion === undefined ? readBuildVersion() : clientVersion,
    });
  }, [healthClient, resolvedApiBaseUrl, resolvedApiClient, clientVersion]);
  const offline = useConnectionStore((state) => state.reach === 'offline');
  // From 1024 to 1199px the sidebar is its icon rail; it opens again when the window grows back.
  // Only crossing 1200px folds or unfolds it, as view state: the person's own toggle wins in between.
  useEffect(() => {
    let wasNarrow: boolean | null = null;
    const fit = (): void => {
      const narrow = window.innerWidth < 1200;
      if (narrow === wasNarrow) return;
      wasNarrow = narrow;
      useNavigationStore.getState().fitSidebarToWindow(narrow);
    };
    fit();
    window.addEventListener('resize', fit);
    return (): void => { window.removeEventListener('resize', fit); };
  }, []);
  // The tab counts it as the sidebar does, without rendering the app again.
  useEffect(() => {
    const showCount = (state: AttentionStoreState): void => {
      const count = selectAttentionCount(state);
      document.title = count > 0 ? `(${String(count)}) Prometheon` : 'Prometheon';
    };
    showCount(useAttentionStore.getState());
    const stop = useAttentionStore.subscribe(showCount);
    return (): void => { stop(); document.title = 'Prometheon'; };
  }, []);

  useEffect(() => {
    let projectsBootError: string | null = null;
    const silentProjectsClient: Spec002ApiClient = {
      ...resolvedSpec002Client,
      listProjects: async (opts): Promise<Project[]> => {
        try {
          return await resolvedSpec002Client.listProjects(opts);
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

    let harnessesBootError: string | null = null;
    let agentsBootError: string | null = null;
    const silentHarnessClient: HarnessConfigApiClient = {
      ...resolvedHarnessClient,
      listHarnesses: async (): Promise<HarnessOverview[]> => {
        try {
          return await resolvedHarnessClient.listHarnesses();
        } catch (err: unknown) {
          harnessesBootError =
            err instanceof Error
              ? err.message
              : 'An unexpected error occurred.';
          throw err;
        }
      },
    };
    const silentAgentsClient: Spec002ApiClient = {
      ...resolvedSpec002Client,
      listAgents: async (projectId, opts): Promise<AgentProfile[]> => {
        try {
          return await resolvedSpec002Client.listAgents(projectId, opts);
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
      useAgentRosterStore.getState().loadHarnesses(silentHarnessClient),
      useAgentRosterStore.getState().loadAgents(silentAgentsClient),
    ])
      .then(async () => {
        const currentError = useAgentRosterStore.getState().errorMessage;
        if (
          currentError !== null &&
          (currentError === harnessesBootError ||
            currentError === agentsBootError) &&
          Object.keys(useAgentRosterStore.getState().fieldErrors).length === 0
        ) {
          useAgentRosterStore.getState().clearErrors();
        }
        if (
          spec002Client === undefined &&
          useAgentRosterStore.getState().agents.length === 0
        ) {
          try {
            const seeded = await resolvedHarnessClient.seedDefaultAgents();
            useAgentRosterStore.setState({
              agents: seeded,
              errorMessage: null,
              fieldErrors: {},
            });
          } catch (err: unknown) {
            const message =
              err instanceof Error && err.message.trim().length > 0
                ? err.message
                : 'Failed to load starter agents.';
            useAgentRosterStore.setState({
              errorMessage: message,
              fieldErrors: {},
            });
          }
        }
      })
      .catch((): void => {
        // Silent on initial boot if daemon is offline.
      });
  }, [resolvedSpec002Client, resolvedHarnessClient, spec002Client]);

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
      .listFlows({ includeArchived: true })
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
      const open = (): void => {
        setActivePage('flows');
        if (useNavigationStore.getState().activePage !== 'flows') {
          return;
        }
        setFlowsSubView('graph');
        setApiErrors([]);
        void resolvedApiClient
          .getFlow(targetFlowId)
          .then((graph) => {
            disconnectRunStream();
            useRunTelemetryStore.getState().reset();
            setActiveTurnFilter(null);
            loadFlow(
              normalizeLoadedFlowLayout(graph),
              resolvedApiClient.getFlowRevision?.(graph.id) ?? null,
            );
          })
          .catch((err: unknown) => {
            setApiErrors(formatApiErrorMessages(err, 'Failed to load flow.'));
          });
      };
      const { beforeLeaveGuard } = useNavigationStore.getState();
      if (
        beforeLeaveGuard !== null &&
        !beforeLeaveGuard(() => {
          useNavigationStore.getState().setBeforeLeaveGuard(null);
          open();
        })
      ) {
        return;
      }
      open();
    },
    [disconnectRunStream, loadFlow, resolvedApiClient, setActivePage],
  );

  const handleOpenActiveGraph = useCallback((): void => {
    setFlowsSubView('graph');
    setActivePage('flows');
  }, [setActivePage]);

  const handleBackToFlows = useCallback((): void => {
    setFlowsStartWith(null);
    setFlowsSubView('directory');
  }, []);

  const handleCreateNewBlankFlow = useCallback((): void => {
    disconnectRunStream();
    useRunTelemetryStore.getState().reset();
    setApiErrors([]);
    const created = createBlankTurnAwareFlow();
    setCreatedFlows((prev) => [
      created,
      ...prev.filter((flow) => flow.id !== created.id),
    ]);
    setActiveTurnFilter(null);
    loadFlow(created);
    setFlowsSubView('graph');
  }, [disconnectRunStream, loadFlow]);

  const handleOpenCreatedFlow = useCallback(
    (flow: FlowGraph): void => {
      if (flow.id === flowId && (flow.ui_meta?.turns.length ?? 0) === 0) {
        setFlowsSubView('graph');
        return;
      }
      disconnectRunStream();
      useRunTelemetryStore.getState().reset();
      setApiErrors([]);
      setActiveTurnFilter(null);
      loadFlow(normalizeLoadedFlowLayout(flow));
      setFlowsSubView('graph');
    },
    [disconnectRunStream, flowId, loadFlow],
  );

  const handleDuplicateFlow = useCallback(
    async (flow: FlowGraph | null, targetFlowId: FlowId): Promise<void> => {
      setApiErrors([]);
      let duplicated: FlowGraph | null = null;

      if (flow === null && resolvedHarnessClient.duplicateFlow !== undefined) {
        try {
          duplicated = await resolvedHarnessClient.duplicateFlow(targetFlowId);
        } catch {
          duplicated = null;
        }
      }

      if (duplicated === null) {
        let sourceGraph = flow;
        if (sourceGraph === null) {
          try {
            sourceGraph = await resolvedApiClient.getFlow(targetFlowId);
          } catch {
            sourceGraph = null;
          }
        }
        if (sourceGraph !== null) {
          try {
            duplicated = turnRoundFlowEngine.duplicateFlowGraph(sourceGraph, {
              asTemplate: false,
            });
          } catch (err: unknown) {
            setApiErrors([err instanceof Error ? err.message : String(err)]);
            duplicated = null;
          }
        }
      }

      if (duplicated !== null) {
        const nextCopy = duplicated;
        setCreatedFlows((prev) => [nextCopy, ...prev]);
      }
    },
    [resolvedApiClient, resolvedHarnessClient],
  );

  const handleDeleteFlow = useCallback(
    async (targetFlowId: FlowId): Promise<void> => {
      const targetName =
        createdFlows.find((item) => item.id === targetFlowId)?.name ??
        savedFlows.find((item) => item.id === targetFlowId)?.name ??
        targetFlowId;
      // A delete the daemon refuses offers no Undo (the banner restores the daemon's copy): a
      // flow the daemon has stays and its error shows; a flow only this window knows still goes.
      const onDaemon = savedFlows.some((item) => item.id === targetFlowId);
      let refused = false;
      if (resolvedHarnessClient.deleteFlow !== undefined) {
        try {
          await resolvedHarnessClient.deleteFlow(targetFlowId);
        } catch (err: unknown) {
          if (onDaemon) {
            setApiErrors(formatApiErrorMessages(err, `Failed to delete ${targetName}.`));
            return;
          }
          refused = true;
        }
      }
      setDeletedFlowIds((prev) => {
        const next = new Set(prev);
        next.add(targetFlowId);
        return next;
      });
      setCreatedFlows((prev) => prev.filter((item) => item.id !== targetFlowId));
      setSavedFlows((prev) => prev.filter((item) => item.id !== targetFlowId));
      if (!refused) setFlowUndo({ kind: 'delete', id: targetFlowId, name: targetName });
    },
    [createdFlows, resolvedHarnessClient, savedFlows],
  );

  const handleUseFlowTemplate = useCallback(
    (template: FlowGraph): void => {
      let instantiated: FlowGraph;
      try {
        instantiated = normalizeLoadedFlowLayout(
          instantiateFlowFromTemplate(template),
        );
      } catch (err: unknown) {
        setApiErrors([err instanceof Error ? err.message : String(err)]);
        return;
      }
      disconnectRunStream();
      useRunTelemetryStore.getState().reset();
      setApiErrors([]);
      setCreatedFlows((prev) => [instantiated, ...prev]);
      setActiveTurnFilter(null);
      loadFlow(instantiated);
      setFlowsSubView('graph');
    },
    [disconnectRunStream, loadFlow],
  );

  const handleDuplicateTemplate = useCallback(
    async (template: FlowGraph): Promise<void> => {
      let duplicated: FlowGraph | null = null;
      if (resolvedHarnessClient.duplicateFlowTemplate !== undefined) {
        try {
          duplicated = await resolvedHarnessClient.duplicateFlowTemplate(
            template.id,
          );
        } catch {
          duplicated = null;
        }
      }
      if (duplicated === null) {
        try {
          duplicated = turnRoundFlowEngine.duplicateFlowGraph(template, {
            asTemplate: true,
          });
        } catch (err: unknown) {
          setApiErrors([err instanceof Error ? err.message : String(err)]);
          duplicated = null;
        }
      }
      if (duplicated !== null) {
        const nextTemplate = duplicated;
        setFlowTemplates((prev) => [...prev, nextTemplate]);
      }
    },
    [resolvedHarnessClient],
  );

  const handleReloadTemplates = useCallback(async (): Promise<void> => {
    setFlowTemplates((await resolvedHarnessClient.listFlowGraphTemplates()).map(normalizeLoadedFlowLayout));
  }, [resolvedHarnessClient]);

  // A flow made from a template on the daemon may come with new agents: the roster reads them.
  const handleTemplateInstantiated = useCallback(async (result: InstantiateTemplateResponse): Promise<void> => {
    if (result.created_agents.length > 0) await useAgentRosterStore.getState().loadAgents(resolvedSpec002Client);
  }, [resolvedSpec002Client]);

  const handleDeleteTemplate = useCallback(
    async (templateId: FlowId): Promise<void> => {
      if (resolvedHarnessClient.deleteFlowTemplate !== undefined) {
        try {
          await resolvedHarnessClient.deleteFlowTemplate(templateId);
        } catch {
          // Ignore offline network error when removing local template item.
        }
      }
      setFlowTemplates((prev) =>
        prev.filter((template) => template.id !== templateId),
      );
    },
    [resolvedHarnessClient],
  );

  // The Flows page has already imported the file through the harness client: this only lists it,
  // and opens it unless `open` is false (a flow held for review is listed before it is opened).
  const handleImportFlow = useCallback(
    (
      _config: FlowConfigFile,
      persistedGraph: FlowGraph,
      asTemplate: boolean,
      open: boolean = true,
    ): void => {
      const normalizedGraph =
        (persistedGraph.ui_meta?.turns.length ?? 0) > 0
          ? turnRoundFlowEngine.ensureStartAndEndNodes(persistedGraph)
          : persistedGraph;

      if (asTemplate) {
        setFlowTemplates((prev) => [
          ...prev.filter((tpl) => tpl.id !== normalizedGraph.id),
          normalizedGraph,
        ]);
        return;
      }

      setDeletedFlowIds((prev) => {
        if (!prev.has(normalizedGraph.id)) {
          return prev;
        }
        const next = new Set(prev);
        next.delete(normalizedGraph.id);
        return next;
      });
      setCreatedFlows((prev) => [
        normalizedGraph,
        ...prev.filter((flow) => flow.id !== normalizedGraph.id),
      ]);
      if (!open) {
        return;
      }
      disconnectRunStream();
      useRunTelemetryStore.getState().reset();
      setApiErrors([]);
      setActiveTurnFilter(null);
      loadFlow(normalizedGraph);
      setFlowsSubView('graph');
    },
    [disconnectRunStream, loadFlow],
  );

  const handleOpenFlows = useCallback((): void => {
    setFlowsSubView('directory');
    setActivePage('flows');
  }, [setActivePage]);
  // The dialog Home asked Flows to open; the page reads it once as it mounts, and leaving Flows forgets it.
  const handleOpenFlowsWith = useCallback((startWith: FlowsStartWith): void => {
    setFlowsStartWith(startWith);
    handleOpenFlows();
  }, [handleOpenFlows]);

  const handleOpenSessions = useCallback((): void => {
    setActivePage('sessions');
  }, [setActivePage]);

  const handleOpenAgentLibrary = useCallback((): void => {
    setActivePage('agents');
  }, [setActivePage]);

  const handleBackToProjectsDirectory = useCallback((): void => {
    useNavigationStore.getState().closeSession();
    const hadActiveProject = useProjectStore.getState().activeProjectId !== null;
    lastWorkspaceLoadRef.current = null;
    void useProjectStore.getState().selectProject(resolvedSpec002Client, null);
    if (hadActiveProject) {
      void useAgentRosterStore
        .getState()
        .loadAgents(resolvedSpec002Client)
        .catch((): void => {
          // Silent fallback if daemon is unavailable.
        });
    }
    setActivePage('projects');
  }, [resolvedSpec002Client, setActivePage]);

  const handleSelectWorkspaceProject = useCallback(
    (projectId: ProjectId | null): void => {
      useNavigationStore.getState().closeSession();
      if (projectId === null) {
        const hadActiveProject =
          useProjectStore.getState().activeProjectId !== null;
        lastWorkspaceLoadRef.current = null;
        void useProjectStore
          .getState()
          .selectProject(resolvedSpec002Client, null);
        if (hadActiveProject) {
          void useAgentRosterStore
            .getState()
            .loadAgents(resolvedSpec002Client)
            .catch((): void => {
              // Silent fallback if daemon is unavailable.
            });
        }
        setActivePage('home');
        return;
      }

      lastWorkspaceLoadRef.current = {
        client: resolvedSpec002Client,
        projectId,
      };
      setActivePage('projects');
      void useProjectStore
        .getState()
        .selectProject(resolvedSpec002Client, projectId);
      void useAgentRosterStore
        .getState()
        .loadAgents(resolvedSpec002Client, projectId);
    },
    [resolvedSpec002Client, setActivePage],
  );

  const handleOpenProjectExplorer = useCallback((): void => {
    openProjectExplorerRef.current?.();
  }, []);

  const handleOpenNewAgent = useCallback((): void => {
    useNavigationStore.getState().setActivePage('agents');
    if (useNavigationStore.getState().activePage === 'agents') {
      setCreateAgentRequestSeq((seq) => seq + 1);
    }
  }, []);

  const handleBrowseDirectory = useCallback(
    (
      path?: string,
      includeHidden?: boolean,
    ): Promise<BrowseDirectoryResponse> =>
      resolvedSpec003Client.browseDirectory(path, includeHidden),
    [resolvedSpec003Client],
  );

  const handleCheckDirectory = useCallback(
    (path: string): Promise<CheckDirectoryResponse> =>
      resolvedSpec003Client.checkDirectory(path),
    [resolvedSpec003Client],
  );

  const handleCreateDirectory = useCallback(
    (
      parentPath: string,
      dirName: string,
      options?: CreateFolderOptions,
    ): Promise<BrowseDirectoryResponse> =>
      resolvedSpec003Client.createDirectory({
        parent_path: parentPath,
        name: dirName,
        ...(options?.initGit === true ? { init_git: true } : {}),
      }),
    [resolvedSpec003Client],
  );

  const handleRunSingleAgentFlow = useCallback(
    async (
      projectId: ProjectId,
      req: RunProjectFlowRequest,
      flowTemplateId: FlowTemplateId,
    ): Promise<StartRunResponse> => {
      const started = await resolvedSpec002Client.runSingleAgentFlow(
        projectId,
        req,
        flowTemplateId,
      );
      attachRunStream(started);
      return started;
    },
    [attachRunStream, resolvedSpec002Client],
  );

  const saveCurrentFlow = useCallback(async (ifMatchOverride?: number): Promise<FlowGraph | null> => {
    const graph = useFlowGraphStore.getState().toFlowGraph();
    const previouslySelected = useFlowGraphStore.getState().selectedNodeId;
    const prevRev = ifMatchOverride ?? useFlowGraphStore.getState().revisionsByFlowId[graph.id] ?? resolvedApiClient.getFlowRevision?.(graph.id) ?? null;
    setIsSaving(true);
    setApiErrors([]);
    try {
      const saved = prevRev !== null ? await resolvedApiClient.saveFlow(graph, { ifMatchRevision: prevRev }) : await resolvedApiClient.saveFlow(graph);
      loadFlow(saved, resolvedApiClient.getFlowRevision?.(saved.id) ?? null);
      setCreatedFlows((prev) =>
        prev.some((item) => item.id === saved.id)
          ? prev.map((item) => (item.id === saved.id ? saved : item))
          : prev,
      );
      if (
        previouslySelected !== null &&
        saved.nodes.some((node) => node.id === previouslySelected)
      ) {
        selectNode(previouslySelected);
      }
      if (prevRev !== null && prevRev >= 1) setFlowUndo({ kind: 'save', id: saved.id, name: saved.name, prevRevision: prevRev });
      void resolvedApiClient
        .listFlows({ includeArchived: true })
        .then((flows) => {
          setSavedFlows(flows);
        })
        .catch((): void => {
          // Save succeeded; ignore optional list refresh errors.
        });
      return saved;
    } catch (err: unknown) {
      const conflict = extractConcurrencyConflict(err);
      if (conflict !== null) { setFlowConflict({ id: graph.id, name: graph.name, payload: graph, conflict }); return null; }
      setApiErrors(formatApiErrorMessages(err, 'Failed to save flow.', graph));
      return null;
    } finally {
      setIsSaving(false);
    }
  }, [loadFlow, resolvedApiClient, selectNode]);

  const applyRestoredFlowGraph = useCallback((flow: FlowGraph): void => {
    setDeletedFlowIds((prev) => { const n = new Set(prev); n.delete(flow.id); return n; });
    setCreatedFlows((prev) => [flow, ...prev.filter((f) => f.id !== flow.id)]);
    handleRefreshSavedFlows();
  }, [handleRefreshSavedFlows]);

  const reloadFlowAfterResolve = useCallback(async (targetId: FlowId): Promise<void> => {
    const normalized = normalizeLoadedFlowLayout(await resolvedApiClient.getFlow(targetId));
    loadFlow(normalized, resolvedApiClient.getFlowRevision?.(normalized.id) ?? null);
    setCreatedFlows((prev) => prev.map((item) => (item.id === normalized.id ? normalized : item)));
  }, [loadFlow, resolvedApiClient]);

  const handleDeletedItemRestored = useCallback((item: RecentlyDeletedItem, restored: AgentProfile | FlowGraph): void => {
    if (item.kind === 'flow' && 'nodes' in restored) applyRestoredFlowGraph(restored);
    else if (item.kind === 'agent' && 'runtime' in restored) {
      useAgentRosterStore.setState((s) => ({ agents: [...s.agents.filter((a) => a.id !== restored.id), restored] }));
    }
  }, [applyRestoredFlowGraph]);

  const handleSave = useCallback((): void => {
    void saveCurrentFlow();
  }, [saveCurrentFlow]);

  // The folder the run started here works in, so the inspector's plugin traces follow its project.
  const [runWorkspace, setRunWorkspace] = useState<string | null>(null);
  const handleRun = useCallback(
    async (workspaceRoot?: string): Promise<void> => {
      const graphState = useFlowGraphStore.getState();
      if (graphState.validationErrors.length > 0) {
        const snapshotGraph = graphState.toFlowGraph();
        setApiErrors(
          graphState.validationErrors.map((err) =>
            validationErrorText(err, snapshotGraph),
          ),
        );
        return;
      }

      setIsStartingRun(true);
      setApiErrors([]);

      try {
        let targetFlowId = graphState.flowId;
        if (graphState.isDirty) {
          const saved = await saveCurrentFlow();
          if (saved === null) {
            return;
          }
          targetFlowId = saved.id;
        }

        disconnectRunStream();
        setRunWorkspace(null);
        const started =
          workspaceRoot !== undefined
            ? await resolvedApiClient.startRun(targetFlowId, {
                workspace_root: workspaceRoot,
              })
            : await resolvedApiClient.startRun(targetFlowId);
        setRunWorkspace(workspaceRoot ?? null);
        attachRunStream(started);
      } catch (err: unknown) {
        // Refused for the disclaimer: it opens, and the person runs again after accepting.
        if (useDisclaimerStore.getState().promptIfRequired(err)) return;
        setApiErrors(
          formatApiErrorMessages(
            err,
            'Failed to start flow run.',
            useFlowGraphStore.getState().toFlowGraph(),
          ),
        );
        throw err;
      } finally {
        setIsStartingRun(false);
      }
    },
    [attachRunStream, disconnectRunStream, resolvedApiClient, saveCurrentFlow],
  );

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

  const defaultOpenNewSessionModal = useCallback((): void => {
    setIsNewSessionModalOpen(true);
  }, []);

  const effectiveOpenNewSessionModal =
    onOpenNewSessionModal ?? defaultOpenNewSessionModal;

  // The shell's shortcuts (one registry, ACCESS-02): the palette jumps where a screen's own control goes.
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const showShortcuts = useCallback((): void => { setShortcutsOpen(true); }, []);
  useOpenKeyboardShortcutsRequest(showShortcuts);
  useAppShortcuts({
    onPalette: () => { setPaletteOpen((was) => !was); },
    onShortcuts: showShortcuts,
    onSidebar: triggerNavFromKeyboard,
    onSafeTheme: enterSafeTheme,
    onGo: setActivePage,
    onNextNeedsYou: openNextNeedsYou,
  });
  const searchClient = useMemo(() => createSearchApiClient(resolvedApiBaseUrl), [resolvedApiBaseUrl]);
  const paletteSearch = useCallback((q: string) => searchClient.search({ q }), [searchClient]);
  const settingsSections = useMemo(
    () => resolvedRegistry.listSettingsSections().filter((section) =>
      section.isAvailable?.({ hasDaemon: workerClient != null, activeProjectId: activeBackendProjectId }) ?? true),
    [resolvedRegistry, workerClient, activeBackendProjectId],
  );
  const openSearchHit = useCallback((hit: SearchHit): void => {
    const { project_id: projectId, session_id: sessionId, turn_id: turnId } = hit.target;
    const nav = useNavigationStore.getState();
    switch (hit.kind) {
      case 'project':
      case 'document':
        // A project's specifications are on its page; a session's documents in the session.
        if (hit.kind === 'document' && sessionId != null) { openSession(sessionId, 'summary'); return; }
        if (projectId != null) handleSelectWorkspaceProject(projectId);
        return;
      case 'session':
      case 'chat':
        if (sessionId != null) openSession(sessionId);
        return;
      case 'summary':
        if (sessionId != null) openSession(sessionId, 'summary');
        return;
      case 'turn':
        if (sessionId != null) { openSession(sessionId, 'turn'); nav.setActiveTurnId(turnId ?? null); }
        return;
      case 'card':
        if (sessionId != null) openSession(sessionId, 'board');
        return;
      case 'flow':
        if (hit.target.flow_id != null) handleSelectSavedFlow(hit.target.flow_id);
        return;
      case 'agent':
        setActivePage('agents');
        return;
      case 'setting':
        nav.openSettings(hit.target.setting_section ?? '');
        return;
      default:
        hit.kind satisfies never;
    }
  }, [handleSelectSavedFlow, handleSelectWorkspaceProject, openSession, setActivePage]);

  const defaultRenderSessionWorkspace = useCallback(
    (session: Session): ReactElement => (
      <ConnectedSessionWorkspace
        session={session}
        flowTemplates={flowTemplates}
        createdFlows={createdFlows}
        registry={resolvedRegistry}
        documentsClient={resolvedIdentityClient}
        estimateClient={estimateClient}
        chatClient={chatClient}
        eventStreamClient={chatStreamClient}
      />
    ),
    [
      chatClient,
      chatStreamClient,
      createdFlows,
      estimateClient,
      flowTemplates,
      resolvedIdentityClient,
      resolvedRegistry,
    ],
  );

  const effectiveRenderSessionWorkspace =
    renderSessionWorkspace ?? defaultRenderSessionWorkspace;
  const navRegions = useAppNavRegions(false, {
    savedFlows,
    activeFlowId: flowId,
    onSelectFlow: handleSelectSavedFlow,
    onSelectWorkspaceProject: handleSelectWorkspaceProject,
    onAddProject: handleOpenProjectExplorer,
    onNewSession: effectiveOpenNewSessionModal,
    onNewAgent: handleOpenNewAgent,
    onOpenAgentLibrary: handleOpenAgentLibrary,
    spec002Client: resolvedSpec002Client,
  });

  return (
    <I18nProvider>
    <ThemeProvider>
      <TooltipProvider>
        <AgentAvatarUrlsContext value={agentAvatarUrls}>
        <GlossaryNavigationProvider onOpenTerm={openGlossaryTerm}>
        <ConnectedLimitHoldsProvider loadInvocation={invocationsClient?.getInvocation ?? null}>
        <PlanWindowsProvider>
        <ConnectedNodeHarnessesProvider>
        <DashboardClientContext.Provider value={consumptionClient}>
        <ShellLayout
          testId="flow-workbench"
          mainId={MAIN_CONTENT_ID}
          mainLive={offline ? 'offline' : 'online'}
          skipLink={<SkipToContentLink />}
          {...navRegions}
          main={
            <>
            <SafeThemeBanner themesClient={resolvedThemesClient} workerClient={workerClient ?? null} />
            <ThemeKeepBar themesClient={resolvedThemesClient} workerClient={workerClient ?? null} />
              <ConnectionStatusStrip />
            <RecoveryBannerStrip client={resolvedSpec003Client} />
            <StartupWarningStrip apiBaseUrl={resolvedApiBaseUrl} />
            <ExecutionDisclaimerDialog />
            <ConnectedLimitHoldStrip client={limitsClient} />
            <NotificationPrompt settingsClient={workerClient ?? null} />
            <Suspense fallback={null}>
            {deferredActivePage === 'flows' ? (
              <ErrorBoundary key={`flows-${deferredFlowsSubView}`} resetKey={flowId} page onHome={(): void => { setActivePage('home'); }} testId="page-error-boundary">
              {deferredFlowsSubView === 'directory' ? (
                <ConnectedFlowsOverviewPage
                  savedFlows={savedFlows}
                  createdFlows={createdFlows}
                  deletedFlowIds={deletedFlowIds}
                  templates={flowTemplates}
                  onOpenActiveGraph={handleOpenActiveGraph}
                  onCreateNewFlow={handleCreateNewBlankFlow}
                  onOpenCreatedFlow={handleOpenCreatedFlow}
                  onOpenSavedFlow={handleSelectSavedFlow}
                  onDuplicateFlow={handleDuplicateFlow}
                  onDeleteFlow={handleDeleteFlow}
                  onUseTemplate={handleUseFlowTemplate}
                  onDuplicateTemplate={handleDuplicateTemplate}
                  onDeleteTemplate={handleDeleteTemplate}
                  onImportFlow={handleImportFlow}
                  errorMessages={apiErrors}
                  onDismissErrors={handleDismissBanner}
                  apiBaseUrl={resolvedApiBaseUrl}
                  versionsClient={resolvedVersionsClient}
                  onDeletedItemRestored={handleDeletedItemRestored}
                  harnessClient={resolvedHarnessClient}
                  onTemplateInstantiated={handleTemplateInstantiated}
                  onTemplatesChanged={handleReloadTemplates}
                  onRefreshFlows={handleRefreshSavedFlows}
                  startWith={flowsStartWith ?? undefined}
                />
              ) : (
                <ConnectedDedicatedFlowGraphView
                  registry={resolvedRegistry}
                  apiBaseUrl={resolvedApiBaseUrl}
                  versionsClient={resolvedVersionsClient}
                  flowClient={resolvedApiClient}
                  harnessClient={resolvedHarnessClient}
                  invocationsClient={invocationsClient ?? null}
                  runWorkspace={runWorkspace}
                  savedFlows={savedFlows}
                  edgeMode={edgeMode}
                  edgeInteraction={edgeInteraction}
                  activeTurnFilter={activeTurnFilter}
                  hideTalkLines={hideTalkLines}
                  isSaving={isSaving}
                  isStartingRun={isStartingRun}
                  isCancellingRun={isCancellingRun}
                  apiErrors={apiErrors}
                  onBackToFlows={handleBackToFlows}
                  onChangeEdgeMode={setEdgeMode}
                  onChangeEdgeInteraction={setEdgeInteraction}
                  onChangeTurnFilter={setActiveTurnFilter}
                  onToggleHideTalkLines={(): void => {
                    setHideTalkLines((prev) => !prev);
                  }}
                  onRefreshSavedFlows={handleRefreshSavedFlows}
                  onSave={handleSave}
                  onRun={handleRun}
                  onCancel={handleCancel}
                  onBrowseDirectory={handleBrowseDirectory}
                  onCheckDirectory={handleCheckDirectory}
                  onCreateDirectory={handleCreateDirectory}
                  onCloseInspector={handleCloseInspector}
                  onDismissBanner={handleDismissBanner}
                />
              )}
              </ErrorBoundary>
            ) : (
              <WorkspacePages
                activePage={deferredActivePage}
                hasOuterSuspense
                onOpenSearchHit={openSearchHit}
                activeProject={activeProject}
                savedFlows={savedFlows}
                flowTemplates={flowTemplates}
                apiClient={resolvedApiClient}
                spec002Client={resolvedSpec002Client}
                spec003Client={resolvedSpec003Client}
                identityClient={resolvedIdentityClient}
                estimateClient={estimateClient}
                harnessClient={resolvedHarnessClient}
                catalogClient={catalogClient}
                workerClient={workerClient ?? undefined}
                storageClient={storageClient}
                registry={resolvedRegistry}
                onOpenFlows={handleOpenFlows}
                onOpenFlowsWith={handleOpenFlowsWith}
                onOpenSessions={handleOpenSessions}
                onSelectFlow={handleSelectSavedFlow}
                onSelectWorkspaceProject={handleSelectWorkspaceProject}
                onBackToProjectsDirectory={handleBackToProjectsDirectory}
                onAddProject={handleOpenProjectExplorer}
                onRunSingleAgentFlow={handleRunSingleAgentFlow}
                onBrowseDirectory={handleBrowseDirectory}
                onCheckDirectory={handleCheckDirectory}
                onCreateDirectory={handleCreateDirectory}
                renderSessionWorkspace={effectiveRenderSessionWorkspace}
                onOpenNewSessionModal={effectiveOpenNewSessionModal}
                createAgentRequestSeq={createAgentRequestSeq}
              />
            )}
            </Suspense>
            </>
          }
          overlays={
            <>
              <ConnectedAddProjectHost
                openExplorerRef={openProjectExplorerRef}
                spec002Client={resolvedSpec002Client}
                onOpenProject={handleSelectWorkspaceProject}
                onBrowseDirectory={handleBrowseDirectory}
                onCheckDirectory={handleCheckDirectory}
                onCreateDirectory={handleCreateDirectory}
              />
              <TryExampleHost apiBaseUrl={resolvedApiBaseUrl} spec002Client={resolvedSpec002Client} onBrowseDirectory={handleBrowseDirectory} onCheckDirectory={handleCheckDirectory} onCreateDirectory={handleCreateDirectory} onOpenNewSession={effectiveOpenNewSessionModal} />
              <ConnectedNewSessionModal
            isOpen={isNewSessionModalOpen}
            defaultProjectId={activeBackendProjectId}
            flowTemplates={flowTemplates}
            createdFlows={createdFlows}
            savedFlows={savedFlows}
            flowClient={resolvedApiClient}
            spec002Client={resolvedSpec002Client}
            spec003Client={resolvedSpec003Client}
            identityClient={resolvedIdentityClient}
            estimateClient={estimateClient}
            onClose={(): void => {
              setIsNewSessionModalOpen(false);
            }}
            onCreated={(created): void => {
              setIsNewSessionModalOpen(false);
              openSession(created.id, 'graph');
            }}
          />
          <ConnectedGlobalCommandPalette
            open={paletteOpen}
            onOpenChange={setPaletteOpen}
            search={paletteSearch}
            settingsSections={settingsSections}
            flowTemplates={flowTemplates}
            createdFlows={createdFlows}
            registry={resolvedRegistry}
            onUseFlowTemplate={handleUseFlowTemplate}
            onGoTo={setActivePage}
            onStartSession={effectiveOpenNewSessionModal}
            onOpenSettings={(sectionId): void => { useNavigationStore.getState().openSettings(sectionId); }}
            onOpenNeedsYou={(item): void => {
              if (item.session_id.length === 0) { setActivePage('home'); return; }
              openSession(item.session_id, item.turn_id == null ? undefined : 'turn');
            }}
            onOpenHit={openSearchHit}
            onEnterSafeTheme={enterSafeTheme}
          />
          {shortcutsOpen ? (
            <KeyboardShortcutsModal open={shortcutsOpen} onOpenChange={setShortcutsOpen} />
          ) : null}
          {flowConflict !== null || flowUndo !== null ? (
            <VersionRecoveryOverlay<FlowGraph>
              entityKindLabel="flow" conflictState={flowConflict} onUpdateConflict={setFlowConflict}
              onKeepMine={async (s): Promise<void> => { if ((await saveCurrentFlow(s.conflict.current_revision)) !== null) setFlowConflict(null); }}
              onTakeTheirs={async (s): Promise<void> => { await reloadFlowAfterResolve(s.id); setFlowConflict(null); }}
              undoState={flowUndo} onClearUndo={(): void => { setFlowUndo(null); }}
              onUndo={async (s): Promise<void> => {
                if (s.kind === 'save') { await resolvedVersionsClient.restoreVersion('flow', s.id, s.prevRevision); await reloadFlowAfterResolve(s.id); handleRefreshSavedFlows(); }
                else { const r = await resolvedVersionsClient.restoreDeletedItem('flow', s.id); if ('nodes' in r) applyRestoredFlowGraph(r); }
              }}
              onUndoError={(err): void => { setApiErrors(formatApiErrorMessages(err, 'Failed to undo.')); }}
            />
          ) : null}
          <SetupWizardHost
            enabled={enableFirstRunWizard}
            apiBaseUrl={resolvedApiBaseUrl}
            workerClient={workerClient ?? null}
            themesClient={resolvedThemesClient}
            harnessClient={resolvedHarnessClient}
            settingsApiClient={settingsApiClient}
            languagesClient={languagesClient}
          />
          <Toaster />
          <LiveAnnouncer />
          <ShellAnnouncements />
            </>
          }
        />
        </DashboardClientContext.Provider>
        </ConnectedNodeHarnessesProvider>
        </PlanWindowsProvider>
        </ConnectedLimitHoldsProvider>
        </GlossaryNavigationProvider>
        </AgentAvatarUrlsContext>
      </TooltipProvider>
    </ThemeProvider>
    </I18nProvider>
  );
}
