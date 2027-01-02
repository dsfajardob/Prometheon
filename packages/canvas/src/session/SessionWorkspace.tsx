import {
  Suspense,
  lazy,
  useCallback,
  useContext,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type {
  ComponentType,
  FormEvent,
  LazyExoticComponent,
  ReactElement,
  ReactNode,
} from 'react';
import type {
  AgentProfile,
  AttentionKind,
  CommitAuthorMode,
  CreateSessionTurnInput,
  FlowGraph,
  InspectableBlobRef,
  InvocationRecord,
  LinkedFolder,
  PictureRequestId,
  PluginRegistry,
  PluginSurfaceScope,
  Project,
  ProjectId,
  ProjectSpecSummary,
  RunId,
  Session,
  SessionId,
  SessionTurn,
  SessionViewContext,
  SessionViewId,
  SessionViewPlugin,
  SessionViewProps,
  SessionViewTab,
  SpecId,
  StopWhen,
  TriggerId,
  TurnId,
  UndeliveredBranch,
} from '@prometheon/contracts';
import { sessionFailure } from '@prometheon/contracts';
import {
  buildSubRunTree,
  createInsideApiClient,
  createPictureRequestApiClient,
  createPromptPartsClient,
  createQuestionApiClient,
  selectFirstPendingQuestion,
  selectInvocationInside,
  selectLiveInside,
  selectLiveUnreachable,
  selectOfflineReason,
  selectPendingTotal,
  selectSessionQuestions,
  sessionYoloSwitches,
  useAgentRosterStore,
  useAttentionStore,
  useConnectionStore,
  useDisclaimerStore,
  useFlowGraphStore,
  useNavigationStore,
  usePictureRequestStore,
  useProjectStore,
  useQuestionStore,
  useRunTelemetryStore,
  useSessionStore,
  withYoloFlips,
  createPlansApiClient,
  createAssetCatalogApiClient,
  createRetentionApiClient,
} from '@prometheon/domain';
import type {
  ChatApiClient,
  EstimateApiClient,
  EventStreamClient,
  GitDeliveryApiClient,
  PictureRequestApiClient,
  QuestionApiClient,
  RetentionApiClient,
  SessionControlAction,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import { loadInvocationInspectorDrawer } from '@prometheon/inspectors';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { useOfflineBundledFlows } from '../offlineDefinitions';
import { resolveApiBaseUrl } from '../origin';
import { ActionMenu, AttachmentHostContext, Badge, Button, DRAWER_HOST_CLASS, DrawerHostContext, DrawerLayer, DropdownMenuItem, DropdownMenuSeparator, ErrorBoundary, Icon, Popover, PopoverContent, PopoverTrigger, Skeleton, TermHint, cn, getLocale, part, toast, translate, useI18n, useThemeSlot } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { projectPictureHost } from '../pictureHost';
import { createShellPluginRegistry } from '../shellRegistry';
import { ScopedPluginSlot, defaultPluginsClient, usePluginScopes } from '../plugins/AgentPluginsSection';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { SessionDuration } from '../components/SessionDuration';
import { SessionControlConfirm, SessionPauseBanner } from './SessionPauseBanner';
import { SessionFailureBanner, failureProblem, invocationFailure } from './SessionFailureBanner';
import type { ConfirmedSessionControl, CostLimitControls } from './SessionPauseBanner';
import { SessionRoundsBar } from './SessionRoundsBar';
import { formatDeliveryNotice, formatSessionStatusDotClass, formatSessionStatusLabel, isSessionEnded, sessionRepeat } from './sessionFormatters';
import { SessionTurnLine } from './SessionTurnLine';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { BlockedBanner, ReviewLater, YoloSwitchesPopover } from './YoloSwitchesPopover';
import { IdentityChangedNotice } from '../home/CommitIdentityChip';
import { DeliveryTimingSelect } from '../workspace/TargetBranchPicker';
import { DeliveryStatusBar } from './DeliveryStatusBar';
import { deliveredToWords } from './cardLanding';
import { CopyToProjectModal } from './CopyToProjectModal';
import { partialLabel, formatMinutesRange, isPartial } from './estimateFormat';
import { EstimateClientContext } from './EstimateRanges';
import { TakeBackDeliveryModal } from './TakeBackDeliveryModal';
import { CardDetailContext } from './cardDetailContext';
import { cardNeedsYou } from './board/cardFacts';
import { useCardFacts } from './board/useCardFacts';
import { CardDetailDrawer } from './CardDetailDrawer';
import { CardReviewPanel } from './CardReviewPanel';
import { PictureRequestDialog } from './PictureRequestDialog';
import { CHAT_SLOT_TEST_ID, SessionChatDrawer, SessionChatToggle, type ChatDrafts } from './SessionChatDrawer';
import { AnswerContext, type AnswerContextValue, invocationAsked } from './AnswerGatePanel';
import { LiveActivityScope } from './LiveNodeBadge';
import { useRunningInvocations } from './LiveActivityLine';
import { SubagentPanel, useSubagentCounts } from './subagents';
import { useAskedForSeveral, useSharedInvocationDetail } from './subagents/askedForSeveral';
import { inspectedInvocationFacts } from './inspectorFacts';
import { SessionTreeBreadcrumb } from './SessionTreeBreadcrumb';
import { SessionInvocationContext, useRunInvocations } from './sessionInvocationContext';
import type { SessionInvocationContextValue } from './sessionInvocationContext';
import { turnToShow } from './turnToShow';

export { SessionInvocationContext, useRunInvocations } from './sessionInvocationContext';
export type { SessionInvocationContextValue } from './sessionInvocationContext';

let invocationInspectorPromise: ReturnType<typeof loadInvocationInspectorDrawer> | null = null;
let resolvedInvocationInspector: ComponentType<InvocationInspectorDrawerProps> | null = null;

function fetchInvocationInspectorDrawer(): ReturnType<typeof loadInvocationInspectorDrawer> {
  if (invocationInspectorPromise === null) {
    invocationInspectorPromise = loadInvocationInspectorDrawer()
      .then((mod) => {
        resolvedInvocationInspector = mod.default;
        return mod;
      })
      .catch((err: unknown) => {
        invocationInspectorPromise = null;
        throw err;
      });
  }
  return invocationInspectorPromise;
}

const LazyInvocationInspectorDrawer = lazy(() => fetchInvocationInspectorDrawer());

function DeferredInvocationInspectorSlot(
  props: InvocationInspectorDrawerProps,
): ReactElement {
  const [Component] = useState<ComponentType<InvocationInspectorDrawerProps>>(
    () => resolvedInvocationInspector ?? LazyInvocationInspectorDrawer,
  );
  const deferredId = useDeferredValue(
    props.invocationId,
    resolvedInvocationInspector !== null ? props.invocationId : null,
  );
  return (
    <Suspense fallback={null}>
      {deferredId !== null ? <Component {...props} /> : null}
    </Suspense>
  );
}

export interface SessionWorkspaceProps {
  readonly session: Session;
  readonly activeTab: SessionViewTab;
  readonly agents: readonly AgentProfile[];
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly projects?: readonly Project[] | undefined;
  readonly specs?: readonly ProjectSpecSummary[] | undefined;
  readonly spec002Client?: Spec002ApiClient | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly apiBaseUrl?: string | undefined;
  readonly invocations?: readonly InvocationRecord[] | undefined;
  readonly loadRunInvocations?: ((runId: RunId) => Promise<readonly InvocationRecord[]>) | undefined;
  readonly registry?: PluginRegistry | undefined;
  readonly onChangeTab: (tab: SessionViewTab) => void;
  readonly onBackToHome: () => void;
  readonly onOpenProjectSpec?: ((projectId: ProjectId, specId: SpecId) => void) | undefined;
  readonly onCopyToProject?: ((session: Session) => void) | undefined;
  /** Lists the session's documents and copies them to the project; without one nothing is copied. */
  readonly documentsClient?: GitDeliveryApiClient | undefined;
  /** Reads what the cards took for the Plan and the Summary; without one no actuals are shown. */
  readonly estimateClient?: EstimateApiClient | undefined;
  /** Reads and fulfils the session's picture requests; by default the daemon's, when there is one. */
  readonly pictureClient?: PictureRequestApiClient | undefined;
  /** The session chat routes; without one the session has no chat. */
  readonly chatClient?: ChatApiClient | undefined;
  /** The stream the chat's live messages (without one, the session store's) and the agents' questions arrive on. */
  readonly eventStreamClient?: EventStreamClient | null | undefined;
  /** The question routes; without one, the daemon's at the API base URL. */
  readonly questionClient?: QuestionApiClient | undefined;
  /** Archive and the delete preview; by default the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
}

const sessionViewLoadPromises = new WeakMap<
  SessionViewPlugin,
  ReturnType<SessionViewPlugin['loadComponent']>
>();

function loadSessionViewModule(
  plugin: SessionViewPlugin,
): ReturnType<SessionViewPlugin['loadComponent']> {
  const existing = sessionViewLoadPromises.get(plugin);
  if (existing !== undefined) {
    return existing;
  }
  const pending = plugin.loadComponent().catch((err: unknown) => {
    sessionViewLoadPromises.delete(plugin);
    throw err;
  });
  sessionViewLoadPromises.set(plugin, pending);
  return pending;
}

/** Preloads a session view plugin's lazy chunk once, sharing the promise with React.lazy. */
export function preloadSessionView(plugin: SessionViewPlugin): void {
  void loadSessionViewModule(plugin).catch(() => undefined);
}

const lazySessionViewCache = new WeakMap<
  SessionViewPlugin,
  LazyExoticComponent<ComponentType<SessionViewProps>>
>();

function getLazySessionView(
  plugin: SessionViewPlugin,
): LazyExoticComponent<ComponentType<SessionViewProps>> {
  const cached = lazySessionViewCache.get(plugin);
  if (cached !== undefined) {
    return cached;
  }
  const created = lazy(() => loadSessionViewModule(plugin));
  lazySessionViewCache.set(plugin, created);
  return created;
}

function SessionViewSlot(props: {
  readonly Component: ComponentType<SessionViewProps>;
  readonly viewProps: SessionViewProps;
}): ReactElement {
  const { Component, viewProps } = props;
  return <Component {...viewProps} />;
}

function SessionViewFallback(): ReactElement {
  return (
    <div
      data-testid="session-view-loading"
      className="mx-auto min-h-[420px] max-w-4xl space-y-4 px-6 pt-4 pb-12"
    >
      <Skeleton className="h-6 w-48" />
      <Skeleton className="h-28 w-full" />
      <Skeleton className="h-40 w-full" />
    </div>
  );
}

const COMMIT_AUTHOR_LABELS: Readonly<Record<CommitAuthorMode, MessageKey>> = {
  KeepAgentName: 'session.commitAuthor.keepAgentName',
  UseGitConfig: 'session.commitAuthor.useGitConfig',
};

const ALL_COMMIT_AUTHOR_MODES: readonly CommitAuthorMode[] = [
  'KeepAgentName',
  'UseGitConfig',
];

/** What the page announces itself (the questions chip, a banner or a row): the header does not count it again. */
const ANNOUNCED_ON_PAGE: ReadonlySet<AttentionKind> = new Set<AttentionKind>(['AgentQuestion', 'SessionPaused', 'DeliveryWaiting', 'PictureWanted']);
/** How many workspaces show each session now: its open card diff closes once none does. */
const diffHolders = new Map<SessionId, number>();

export function SessionWorkspace(props: SessionWorkspaceProps): ReactElement {
  const {
    session,
    activeTab,
    agents,
    flows,
    projects,
    specs: propSpecs,
    spec002Client,
    spec003Client,
    apiBaseUrl: apiBaseUrlProp,
    invocations: invocationsProp,
    loadRunInvocations,
    registry,
    onChangeTab,
    onBackToHome,
    onOpenProjectSpec,
    onCopyToProject,
    documentsClient,
    estimateClient,
    pictureClient: pictureClientProp,
    chatClient,
    eventStreamClient,
    questionClient,
    retentionClient,
  } = props;

  const resolvedRegistry = useMemo<PluginRegistry>(
    () => registry ?? createShellPluginRegistry(),
    [registry],
  );

  const registeredViews = useMemo<readonly SessionViewPlugin[]>(
    () => resolvedRegistry.listSessionViews(),
    [resolvedRegistry],
  );

  const activeFlowId = useFlowGraphStore((state) => state.flowId);
  const activeFlowName = useFlowGraphStore((state) => state.name);
  const activeFlowDescription = useFlowGraphStore((state) => state.description);
  const activeFlowNodes = useFlowGraphStore((state) => state.nodes);
  const activeFlowEdges = useFlowGraphStore((state) => state.edges);
  const activeFlowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);

  const activeStoreFlow = useMemo<FlowGraph>(
    () => ({
      id: activeFlowId,
      name: activeFlowName,
      description: activeFlowDescription,
      nodes: [...activeFlowNodes],
      edges: [...activeFlowEdges],
      ...(activeFlowUiMeta !== null ? { ui_meta: activeFlowUiMeta } : {}),
    }),
    [
      activeFlowId,
      activeFlowName,
      activeFlowDescription,
      activeFlowNodes,
      activeFlowEdges,
      activeFlowUiMeta,
    ],
  );

  const sessionClient = useSessionStore((state) => state.client);
  const storeProjects = useProjectStore((state) => state.projects);
  const storeSpecs = useProjectStore((state) => state.specs);
  const [fetchedSpecs, setFetchedSpecs] = useState<readonly ProjectSpecSummary[]>([]);
  const effectiveClient = spec003Client ?? sessionClient;
  const isChildSession = session.child_of != null;
  const effectiveProjects = projects ?? storeProjects;

  useEffect(() => {
    if (session.spec_id == null || propSpecs !== undefined || spec002Client?.listProjectSpecs === undefined || session.project_id == null) return undefined;
    let cancelled = false;
    void spec002Client.listProjectSpecs(session.project_id, true).then((list) => {
      if (!cancelled && Array.isArray(list)) setFetchedSpecs(list);
    }).catch(() => undefined);
    return () => { cancelled = true; };
  }, [session.spec_id, session.project_id, propSpecs, spec002Client]);

  const linkedSpec = useMemo<ProjectSpecSummary | undefined>(() => {
    if (session.spec_id == null) return undefined;
    return (propSpecs ?? (storeSpecs.length > 0 ? storeSpecs : fetchedSpecs)).find((s) => s.id === session.spec_id);
  }, [session.spec_id, propSpecs, storeSpecs, fetchedSpecs]);

  const linkedSpecVersion = session.spec_version ?? linkedSpec?.current_version ?? null;
  const isSpecStale = linkedSpec !== undefined && session.spec_version != null && linkedSpec.current_version > session.spec_version;

  const handleOpenLinkedSpec = useCallback((): void => {
    if (session.spec_id == null) return;
    if (onOpenProjectSpec !== undefined && session.project_id != null) { onOpenProjectSpec(session.project_id, session.spec_id); return; }
    const projectStore = useProjectStore.getState();
    if (session.project_id != null && projectStore.activeProjectId !== session.project_id) {
      if (spec002Client !== undefined) void projectStore.selectProject(spec002Client, session.project_id);
      else useProjectStore.setState({ activeProjectId: session.project_id });
    }
    if (spec002Client !== undefined) void projectStore.selectSpec(spec002Client, session.spec_id);
    projectStore.setActiveTab('specs');
    useNavigationStore.getState().setActivePage('home');
  }, [session.spec_id, session.project_id, onOpenProjectSpec, spec002Client]);
  const writableFolders = useMemo<readonly LinkedFolder[]>(() => {
    const project = effectiveProjects.find((p) => p.id === session.project_id);
    return (project?.linked_folders ?? []).filter((f) => f.access === 'ReadWrite' && f.link_status !== 'NotFound' && f.link_status !== 'NotWritable');
  }, [effectiveProjects, session.project_id]);
  const offlineFlows = useOfflineBundledFlows(sessionClient, flows === undefined);
  const resolvedFlows = useMemo<readonly FlowGraph[]>(() => {
    if (flows !== undefined) {
      return flows;
    }
    return [activeStoreFlow, ...offlineFlows];
  }, [flows, activeStoreFlow, offlineFlows]);

  const viewContext = useMemo<SessionViewContext>(
    () => ({ session, agents, flows: resolvedFlows }),
    [session, agents, resolvedFlows],
  );

  const visibleViews = useMemo<readonly SessionViewPlugin[]>(
    () => registeredViews.filter((view) => view.isAvailable(viewContext)),
    [registeredViews, viewContext],
  );

  const visibleViewIds = useMemo<readonly SessionViewId[]>(
    () => visibleViews.map((view) => view.id),
    [visibleViews],
  );

  const activeView = useMemo<SessionViewPlugin | undefined>(
    () =>
      visibleViews.find((view) => view.id === activeTab) ?? visibleViews[0],
    [visibleViews, activeTab],
  );
  // Deferring the rendered lazy view keeps the current tab interactive while an uncached
  // view chunk loads (<20 ms) instead of committing Suspense fallback for React 19's 300 ms throttle.
  const deferredActiveView = useDeferredValue(activeView);

  const switchTab = useCallback(
    (viewId: SessionViewId): void => {
      const target = visibleViews.find((view) => view.id === viewId);
      if (target !== undefined) {
        preloadSessionView(target);
      }
      onChangeTab(viewId);
    },
    [visibleViews, onChangeTab],
  );

  // Plugin sections go inside the view a surface names; the nine views stay nine.
  const pluginsClient = useMemo(() => defaultPluginsClient(), []);
  const pluginScopes = usePluginScopes(pluginsClient, session.project_id ?? null);
  const sessionWorkspace = effectiveProjects.find((p) => p.id === session.project_id)?.root_path ?? null;
  // The turn picked last (kept in the address as `?turn=`) when it is one of this session's; else,
  // after a step failed, the failed step rather than the next one the daemon points at.
  const [selectedTurnId, setSelectedTurnId] = useState<TurnId | null>(() => {
    const kept = useNavigationStore.getState().activeTurnId;
    if (session.turns.some((t) => t.id === kept)) return kept;
    const first = session.active_turn_id ?? session.turns[0]?.id ?? null;
    return turnToShow(session, first, false)?.id ?? first;
  });
  // Whether the person picked a turn of this session (the address keeps it): their pick wins.
  const pickedTurnId = useNavigationStore((state) => state.activeTurnId);
  const turnPicked = session.turns.some((t) => t.id === pickedTurnId);
  const selectTurn = useCallback((turnId: TurnId): void => {
    setSelectedTurnId(turnId);
    useNavigationStore.getState().setActiveTurnId(turnId);
  }, []);
  const pluginScope = useMemo<PluginSurfaceScope | null>(
    () => (sessionWorkspace === null || activeView === undefined ? null
      : {
          kind: 'session',
          workspace: sessionWorkspace,
          sessionId: session.id,
          view: activeView.id,
          ...(selectedTurnId !== null ? { turnId: selectedTurnId } : {}),
        }),
    [sessionWorkspace, activeView, session.id, selectedTurnId],
  );

  useEffect(() => {
    if (activeView !== undefined && activeView.id !== activeTab) {
      switchTab(activeView.id);
    }
  }, [activeView, activeTab, switchTab]);
  // When the open session finishes, its Summary opens: once, on the change to ended.
  const endedBefore = useRef<{ readonly id: SessionId; readonly ended: boolean }>({ id: session.id, ended: isSessionEnded(session.status) });
  useEffect(() => {
    const ended = isSessionEnded(session.status);
    const before = endedBefore.current;
    endedBefore.current = { id: session.id, ended };
    if (before.id === session.id && !before.ended && ended && activeTab !== 'summary') switchTab('summary');
  }, [session.id, session.status, activeTab, switchTab]);
  const [editingTitle, setEditingTitle] = useState<boolean>(false);
  const [titleDraft, setTitleDraft] = useState<string>(session.title);
  const [titleError, setTitleError] = useState<string | null>(null);
  const [addTurnOpen, setAddTurnOpen] = useState<boolean>(false);
  const [deliveryNotice, setDeliveryNotice] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const [copyDialogOpen, setCopyDialogOpen] = useState<boolean>(false);
  const [controlBusy, setControlBusy] = useState<boolean>(false);
  const [confirmControl, setConfirmControl] = useState<ConfirmedSessionControl | null>(null);
  const [controlError, setControlError] = useState<string | null>(null);
  const [sessionMenuOpen, setSessionMenuOpen] = useState<boolean>(false);
  const [chatOpen, setChatOpen] = useState<boolean>(false);
  const [chatFocusKey, setChatFocusKey] = useState<number>(0);
  const closeChat = useCallback((): void => { setChatOpen(false); }, []);
  const [chatDrafts] = useState<ChatDrafts>(() => new Map());
  const resolvedApiBaseUrl = apiBaseUrlProp ?? resolveApiBaseUrl();
  const retention = useMemo<RetentionApiClient>(() => retentionClient ?? createRetentionApiClient(resolvedApiBaseUrl), [retentionClient, resolvedApiBaseUrl]);
  const [deleting, setDeleting] = useState<boolean>(false);
  const [archivedFlip, setArchivedFlip] = useState<{ readonly id: SessionId; readonly archived: boolean } | null>(null);
  const archived = archivedFlip?.id === session.id ? archivedFlip.archived : session.archived_at_utc_ms != null;
  const toggleArchived = (): void => {
    setControlError(null);
    retention.setArchived('session', session.id, !archived).then(
      () => { setArchivedFlip({ id: session.id, archived: !archived }); },
      (err: unknown) => { setControlError(err instanceof Error ? err.message : String(err)); },
    );
  };
  const deleteSession = async (branches: readonly UndeliveredBranch[]): Promise<void> => {
    const store = useSessionStore.getState();
    if (!(await store.deleteSession(session.id, spec003Client, branches.map(({ folder, branch }) => ({ folder, branch }))))) throw new Error(useSessionStore.getState().errorMessage ?? translate(getLocale(), 'session.deleteFailed'));
    setDeleting(false);
    onBackToHome();
  };
  const promptPartsClient = useMemo(() => createPromptPartsClient(resolvedApiBaseUrl), [resolvedApiBaseUrl]);
  // Pictures pasted in the chat, an answer or a review comment go to the session's project.
  const pictureHost = useMemo(() => projectPictureHost(session.project_id, createAssetCatalogApiClient(resolvedApiBaseUrl)), [session.project_id, resolvedApiBaseUrl]);
  // Picture requests: read again whenever the session changes, and taken from the daemon's frames.
  const pictureClient = useMemo<PictureRequestApiClient | null>(
    () => pictureClientProp ?? (effectiveClient !== null ? createPictureRequestApiClient(resolvedApiBaseUrl) : null),
    [pictureClientProp, effectiveClient, resolvedApiBaseUrl],
  );
  const pictureLoadTarget = useMemo(
    () => (pictureClient === null ? null : { client: pictureClient, sessionId: session.id, updatedAtUtcMs: session.updated_at_utc_ms }),
    [pictureClient, session.id, session.updated_at_utc_ms],
  );
  useEffect(() => {
    if (pictureLoadTarget === null) return;
    const { client, sessionId } = pictureLoadTarget;
    void usePictureRequestStore.getState().load(client, sessionId);
  }, [pictureLoadTarget]);
  // Picture frames come on the stream given to the screen, the one the questions arrive on.
  const pictureStream = eventStreamClient ?? null;
  useEffect(() => pictureStream?.subscribeGlobal({ onEvent: usePictureRequestStore.getState().applyFrame }), [pictureStream]);
  const pictureRequests = usePictureRequestStore((s) => s.bySession[session.id]?.requests);
  const waitingPicture = pictureRequests?.find((r) => r.state.state === 'pending');
  const [openPictureId, setOpenPictureId] = useState<PictureRequestId | null>(null);
  const openPicture = pictureRequests?.find((r) => r.id === openPictureId && r.state.state === 'pending');
  const pictureAssetUrl = useCallback((hash: string): string => `${resolvedApiBaseUrl.replace(/\/+$/, '')}/api/assets/${encodeURIComponent(hash)}`, [resolvedApiBaseUrl]);
  const costLimitControls = useMemo((): CostLimitControls => ({
    plansClient: createPlansApiClient(resolvedApiBaseUrl),
    onStop: () => { setConfirmControl('cancel'); },
  }), [resolvedApiBaseUrl]);
  const [inspectedInvocation, setInspectedInvocation] = useState<{ readonly sessionId: SessionId; readonly invocationId: string } | null>(null);
  const inspectedInvocationId = inspectedInvocation?.sessionId === session.id ? inspectedInvocation.invocationId : null;
  // The card whose detail drawer is open, kept per session so another session never shows it.
  const [detailCard, setDetailCard] = useState<{ readonly sessionId: SessionId; readonly cardId: string } | null>(null);
  const openCardDetail = useCallback((cardId: string): void => { setDetailCard({ sessionId: session.id, cardId }); }, [session.id]);
  // One drawer on the right at a time: asked for over the inspector, the chat closes it and takes the focus.
  const toggleChat = useCallback((): void => {
    if (inspectedInvocationId === null) {
      setChatOpen((open) => !open);
      return;
    }
    setInspectedInvocation(null);
    setChatOpen(true);
    setChatFocusKey((key) => key + 1);
  }, [inspectedInvocationId]);
  // One watcher for the screen: the store opens the session's stream and lists its questions.
  const questionStream = eventStreamClient ?? null;
  const resolvedQuestionClient = useMemo(() => questionClient ?? createQuestionApiClient(resolvedApiBaseUrl), [questionClient, resolvedApiBaseUrl]);
  useEffect(
    () => (questionStream === null ? undefined : useQuestionStore.getState().watchSession(resolvedQuestionClient, questionStream, session.id)),
    [resolvedQuestionClient, questionStream, session.id],
  );
  const pendingQuestions = useQuestionStore(selectPendingTotal(session.id));
  const firstQuestion = useQuestionStore(selectFirstPendingQuestion(session.id));
  const inspectedAsked = useQuestionStore((state) => inspectedInvocationId !== null && invocationAsked(selectSessionQuestions(session.id)(state), inspectedInvocationId));
  const [focusQuestionId, setFocusQuestionId] = useState<string | null>(null);
  const answerContext = useMemo<AnswerContextValue>(
    () => ({ client: resolvedQuestionClient, focusQuestionId, focusQuestion: setFocusQuestionId }),
    [resolvedQuestionClient, focusQuestionId],
  );
  // Asked for the invocation it already shows, the inspector closes: the same Inspect opens and closes it.
  const handleInspectInvocation = useCallback((id: string): void => {
    const trimmed = id.trim();
    if (trimmed.length === 0) return;
    void fetchInvocationInspectorDrawer().catch(() => undefined);
    setInspectedInvocation((open) => (open?.sessionId === session.id && open.invocationId === trimmed ? null : { sessionId: session.id, invocationId: trimmed }));
  }, [session.id]);
  const resolvedInvocations = useRunInvocations({
    sessionId: session.id,
    runId: session.linked_run_id ?? null,
    propInvocations: invocationsProp,
    loadSessionInvocations: effectiveClient?.listSessionInvocations,
    loadRunInvocations,
    apiBaseUrl: resolvedApiBaseUrl,
    enabled: effectiveClient !== null && (activeTab === 'turn' || activeTab === 'graph' || activeTab === 'usage'),
    refreshKey: session.updated_at_utc_ms,
  });
  // Holds the session's live socket across tab changes and reads nothing: a frame renders only what shows it.
  useEffect(() => useRunTelemetryStore.getState().watchLiveSession(session.id), [session.id]);
  // Whether the session's socket lost the daemon: a flag that flips rarely, never once per frame.
  const unreachable = useRunTelemetryStore(selectLiveUnreachable(session.id));
  // While the whole app is offline its strip says so: the header does not say it again.
  const appOffline = useConnectionStore(selectOfflineReason) !== null;
  // The back button names the page the session was opened from and goes there.
  const backTo = useNavigationStore((state) => state.sessionOpenedFrom);
  const insideRead = useRunTelemetryStore(selectInvocationInside(inspectedInvocationId ?? ''));
  const liveInside = useRunTelemetryStore(selectLiveInside(inspectedInvocationId ?? ''));
  const watchInside = useCallback((id: string): (() => void) => useRunTelemetryStore.getState().watchInvocationInside(session.id, id), [session.id]);
  // The command of a running process is read on demand and handed to its popover; nothing here keeps it.
  const readProcessCommand = useMemo(() => createInsideApiClient(resolvedApiBaseUrl).readProcessCommand, [resolvedApiBaseUrl]);
  const invocationContextValue = useMemo<SessionInvocationContextValue>(
    () => ({ onInspectInvocation: handleInspectInvocation, invocations: resolvedInvocations, inspectedInvocationId }),
    [handleInspectInvocation, resolvedInvocations, inspectedInvocationId],
  );
  // The step, role and model the inspector's header names, from the session's own turns.
  const runningNow = useRunningInvocations(session.id);
  const rosterHarnesses = useAgentRosterStore((s) => s.harnesses);
  const inspectedFacts = useMemo(
    () => (inspectedInvocationId === null ? null : inspectedInvocationFacts(session, inspectedInvocationId, resolvedInvocations, runningNow, agents, rosterHarnesses)),
    [session, inspectedInvocationId, resolvedInvocations, runningNow, agents, rosterHarnesses],
  );
  // The inspector closes when the turn it was opened in goes away (removed from the session).
  const inspectedTurnSeen = useRef<{ readonly invocationId: string; readonly turnId: string } | null>(null);
  useEffect(() => {
    if (inspectedInvocationId === null || inspectedFacts === null) { inspectedTurnSeen.current = null; return; }
    if (inspectedFacts.turnInSession && inspectedFacts.turnId !== null) {
      inspectedTurnSeen.current = { invocationId: inspectedInvocationId, turnId: inspectedFacts.turnId };
      return;
    }
    const seen = inspectedTurnSeen.current;
    if (seen !== null && seen.invocationId === inspectedInvocationId && !session.turns.some((t) => t.id === seen.turnId)) setInspectedInvocation(null);
  }, [inspectedInvocationId, inspectedFacts, session.turns]);
  // Drawers of this session sit below its header, beside its content (or over it under 1280 px).
  const shellDrawerHost = useContext(DrawerHostContext);
  const [sessionDrawerHost, setSessionDrawerHost] = useState<HTMLElement | null>(null);
  const inspectorSide = useThemeSlot('inspector.side');
  const fetchBlob = effectiveClient?.fetchBlobText;
  const loadBlobText = useMemo<((blob: InspectableBlobRef) => Promise<string>) | undefined>(() => (fetchBlob === undefined ? undefined : (blob) => fetchBlob(blob.download_url || blob.blake3_hash)), [fetchBlob]);

  const resolvedSelectedTurn = useMemo<SessionTurn | null>(() => {
    const base = session.turns.find((t) => t.id === selectedTurnId)
      ?? session.turns.find((t) => t.id === session.active_turn_id)
      ?? session.turns[0]
      ?? null;
    // Unpicked, the failed step comes before the pending one after it (the turns may arrive later).
    return base === null ? null : turnToShow(session, base.id, turnPicked);
  }, [session, selectedTurnId, turnPicked]);

  const doneCardsCount = session.cards.filter(
    (card) => card.column === 'Done',
  ).length;
  const doneTurnsCount = session.turns.filter(
    (turn) => turn.status === 'Done',
  ).length;
  // What waits for the person here: the cards that need them, by the one rule the Board's "Needs
  // you" filter counts with, and the rows Home lists for this session that name no card, but those
  // the page announces itself (a failed step while its failure banner shows).
  const failureShown = sessionFailure(session) !== null;
  const cardFacts = useCardFacts(session);
  const cardsNeedingYou = session.cards.filter((card) => cardNeedsYou(card, cardFacts)).length;
  const otherWaitingRows = useAttentionStore((state) => state.forSession(session.id).filter((row) => row.card_code == null && (row.kind === null || !(ANNOUNCED_ON_PAGE.has(row.kind) || (failureShown && row.kind === 'FailedTurn')))).length);
  const waitingItemsCount = cardsNeedingYou + otherWaitingRows;
  const { t, locale } = useI18n();
  // A failed run the session recorded a failure for says so in the drawer as on the banner.
  const inspectedProblem = useMemo(() => {
    const record = inspectedInvocationId === null ? undefined : resolvedInvocations.find((r) => r.id === inspectedInvocationId);
    const failure = record === undefined ? null : invocationFailure(session, record);
    return failure === null ? null : failureProblem(failure, t, locale);
  }, [inspectedInvocationId, resolvedInvocations, session, t, locale]);

  const progressSummaryText =
    session.cards.length > 0
      ? t('session.progress.cards', { done: doneCardsCount, total: session.cards.length })
      : t('session.progress.turns', { done: doneTurnsCount, total: session.turns.length });

  const handleRenameSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = titleDraft.trim();
    if (trimmed.length === 0 || trimmed === session.title) {
      setEditingTitle(false);
      setTitleDraft(session.title);
      return;
    }
    // The daemon's refusal (a taken or unsafe name) stays under the field, as on the other renames.
    void useSessionStore.getState().updateSession(session.id, { title: trimmed }).then((updated) => {
      if (updated !== null) { setEditingTitle(false); setTitleError(null); return; }
      setTitleError(useSessionStore.getState().errorMessage ?? t('session.renameFailed'));
    });
  };

  // What the daemon confirmed, plus the flips still on their way.
  const yoloFlips = useSessionStore((s) => s.yoloFlips[session.id]);
  const yoloError = useSessionStore((s) => s.yoloErrors[session.id]);
  const yoloSwitches = withYoloFlips(sessionYoloSwitches(session), yoloFlips ?? []);

  const delivery = useSessionStore((s) => s.deliveries[session.id]);
  const deliveredCount = (delivery?.folders ?? []).reduce((n, f) => n + f.delivered.length, 0);
  // The work of a step without a card is delivered as a change set.
  const deliveredChanges = (delivery?.folders ?? []).reduce((n, f) => n + (f.delivered_change_sets?.length ?? 0), 0);
  const handleDeliverNow = (): void => {
    setDeliveryNotice(null);
    // The outcome shows here, where the person clicked, as well as on the status bar.
    void useSessionStore.getState().deliverSession(session.id, spec003Client).then((done) => {
      setDeliveryNotice(done.error !== null ? { text: done.error, error: true } : done.notice === null ? null : { text: formatDeliveryNotice(done.notice), error: false });
    });
  };

  const [takeBackOpen, setTakeBackOpen] = useState<boolean>(false);

  const handleCreateTurn = async (
    input: CreateSessionTurnInput,
  ): Promise<void> => {
    const updated = await useSessionStore
      .getState()
      .addTurn(session.id, input);
    if (updated !== null) {
      const added = updated.turns[updated.turns.length - 1];
      if (added !== undefined) {
        selectTurn(added.id);
      }
    }
  };

  // Opens the Triggers tab of the session's project, where the trigger is set up and turned on.
  const openProjectTriggers = (triggerId: TriggerId): void => {
    if (session.project_id == null) return;
    const projectStore = useProjectStore.getState();
    if (spec002Client !== undefined) void projectStore.selectProject(spec002Client, session.project_id);
    else useProjectStore.setState({ activeProjectId: session.project_id });
    projectStore.focusTrigger(triggerId);
    useNavigationStore.getState().closeSession();
    useNavigationStore.getState().setActivePage('home');
  };

  const canMakeTrigger = session.project_id != null && effectiveClient?.sessionToTrigger !== undefined;
  const handleMakeTrigger = (): void => {
    if (session.project_id == null || effectiveClient?.sessionToTrigger === undefined) return;
    const dropped = (session.launch_snapshot?.attachments ?? [])
      .filter((a) => a.hash != null || a.path.startsWith('/api/assets/'))
      .map((a) => a.name);
    // The daemon copies the launch (made off, called from this computer only, at most once a day):
    // the person sets it up before it runs.
    effectiveClient.sessionToTrigger(session.id, {
      name: session.title,
      kind: { kind: 'local_call' },
      overlap: 'queue',
      daily_ceiling: 1,
    }).then((made) => {
      if (dropped.length > 0) {
        toast.info(t('session.attachmentsNotCopied', { names: dropped.join(', ') }));
      }
      openProjectTriggers(made.id);
    })
      .catch((err: unknown) => { setControlError(err instanceof Error ? err.message : t('session.triggerFailed')); });
  };

  const runControl = (action: SessionControlAction): void => {
    setConfirmControl(null);
    setSessionMenuOpen(false);
    setControlBusy(true);
    void useSessionStore
      .getState()
      .controlSession(session.id, action, spec003Client)
      .then((ok) => {
        // A disclaimer refusal opened its dialog: that is the one answer, no line here too.
        const refusedForDisclaimer = !ok && useDisclaimerStore.getState().promptOpen;
        setControlError(ok || refusedForDisclaimer ? null : useSessionStore.getState().errorMessage ?? t('session.changeFailed'));
      })
      .finally(() => {
        setControlBusy(false);
      });
  };
  const sessionEnded = isSessionEnded(session.status);
  const canPause = !sessionEnded && session.status !== 'Pausing' && session.status !== 'Paused';
  // A session that repeats ends through its rounds bar's Stop, so Finish and Cancel are not offered.
  const repeats = sessionRepeat(session) !== null;
  const runRoundControl = (call: ((sessionId: SessionId) => Promise<Session>) | undefined): void => {
    if (call === undefined) return;
    setControlBusy(true);
    setControlError(null);
    void call(session.id)
      .then((fresh) => {
        const store = useSessionStore.getState();
        store.setSessions(store.sessions.map((s) => (s.id === fresh.id ? fresh : s)));
      }, (err: unknown) => { setControlError(err instanceof Error ? err.message : t('session.changeFailed')); })
      .finally(() => { setControlBusy(false); });
  };
  const stopRounds = effectiveClient?.stopRounds;
  const handleStopRounds = (when: StopWhen): void => {
    runRoundControl(stopRounds === undefined ? undefined : (id) => stopRounds(id, { when }));
  };

  const openAddTurnDialog = useCallback((): void => {
    setAddTurnOpen(true);
  }, []);

  const handleOpenView = useCallback(
    (viewId: SessionViewId): void => {
      if (visibleViewIds.includes(viewId)) {
        switchTab(viewId);
      }
    },
    [visibleViewIds, switchTab],
  );

  // "Open the log" of a failure: the failed node's latest run in the inspector. The session's
  // runs are listed only on some views, so elsewhere they are read once, when it is pressed.
  const listInvocations = effectiveClient?.listSessionInvocations;
  const openFailureLog = useCallback(
    (runId: string, nodeId: string): void => {
      const latest = (records: readonly InvocationRecord[]): string | null =>
        records.findLast((inv) => inv.run_id === runId && inv.node_id === nodeId)?.id ?? null;
      const known = latest(resolvedInvocations);
      if (known !== null) {
        handleInspectInvocation(known);
        return;
      }
      if (listInvocations === undefined) {
        handleOpenView('turn');
        return;
      }
      void listInvocations(session.id).then(
        (records) => {
          const found = latest(records);
          if (found !== null) handleInspectInvocation(found);
          else handleOpenView('turn');
        },
        () => {
          toast.error(t('failure.action.failed', { action: t('failure.openLog') }));
        },
      );
    },
    [resolvedInvocations, listInvocations, session.id, handleInspectInvocation, handleOpenView, t],
  );

  // A card's question opens the Board with that card's panel, a turn's the Turn view on its turn.
  const goToFirstQuestion = (): void => {
    if (firstQuestion === null) return;
    setFocusQuestionId(firstQuestion.id);
    if (firstQuestion.card_id != null) {
      handleOpenView('board');
      useSessionStore.getState().openCardDiff(session.id, firstQuestion.card_id);
      return;
    }
    useSessionStore.getState().closeCardDiff();
    selectTurn(firstQuestion.turn_id);
    handleOpenView('turn');
  };

  const viewProps: SessionViewProps = {
    session,
    agents,
    flows: resolvedFlows,
    selectedTurnId: resolvedSelectedTurn?.id ?? null,
    onSelectTurn: selectTurn,
    onOpenView: handleOpenView,
    visibleViewIds,
    onAddTurn: openAddTurnDialog,
  };

  // What was delivered, counted, in the menu; the chip says where it went and the commit it left there.
  const deliveredCountLabel =
    deliveredCount > 0
      ? t(deliveredCount === 1 ? 'session.delivered.one' : 'session.delivered.other', { count: deliveredCount })
      : deliveredChanges > 0
        ? t(deliveredChanges === 1 ? 'session.deliveredSteps.one' : 'session.deliveredSteps.other', { count: deliveredChanges })
        : null;
  const deliveryStateLabel = deliveredToWords(delivery?.folders) ?? deliveredCountLabel ?? t('session.notDelivered');
  const projectFolders = effectiveProjects.find((p) => p.id === session.project_id)?.linked_folders ?? [];
  // No bindings, or an empty list, means every folder of the project.
  const boundFolderIds = new Set((session.folder_bindings ?? []).map((b) => b.folder_id));
  const sessionFolders = boundFolderIds.size === 0 ? projectFolders : projectFolders.filter((f) => boundFolderIds.has(f.id));
  const openDiff = useSessionStore((s) => s.cardDiff);
  const diffCard = openDiff?.sessionId === session.id ? session.cards.find((c) => c.id === openDiff.cardId) : undefined;
  const diffExpanded = diffCard !== undefined && openDiff?.expanded === true;
  const detailCardRecord = detailCard?.sessionId === session.id ? session.cards.find((c) => c.id === detailCard.cardId) : undefined;
  // The open diff belongs to this session: showing another closes it at once, leaving it a moment
  // later, so StrictMode's rehearsal (cleanup and setup again at once) keeps a diff "Look" opened.
  useEffect(() => {
    const shown = session.id;
    diffHolders.set(shown, (diffHolders.get(shown) ?? 0) + 1);
    const open = useSessionStore.getState().cardDiff;
    if (open !== null && open.sessionId !== shown && !diffHolders.has(open.sessionId)) useSessionStore.getState().closeCardDiff();
    return (): void => {
      const left = (diffHolders.get(shown) ?? 1) - 1;
      if (left > 0) diffHolders.set(shown, left);
      else diffHolders.delete(shown);
      queueMicrotask(() => { if (!diffHolders.has(shown) && useSessionStore.getState().cardDiff?.sessionId === shown) useSessionStore.getState().closeCardDiff(); });
    };
  }, [session.id]);

  // The inspector's "Helpers (sub-agents)" section: the run's sub-agent lanes, once one is known
  // (from its record, a read or its live frames), or at once when the run was asked to use several
  // agents (its prompt carried the CLI's Multi-agent line); otherwise a run that started none leaves it out.
  const inspectedRecord = inspectedInvocationId === null ? undefined : resolvedInvocations.find((r) => r.id === inspectedInvocationId);
  const inspectedLive = inspectedInvocationId === null ? undefined : runningNow.find((r) => r.invocationId === inspectedInvocationId);
  const inspectedRunning = inspectedLive !== undefined;
  const inspectedSubagents = useSubagentCounts(
    inspectedInvocationId,
    inspectedRecord === undefined || inspectedRunning ? null : { count: inspectedRecord.sub_agent_count, failed: inspectedRecord.sub_agents_failed },
  );
  // The drawer and this read share one GET of the record.
  const inspectedDetailLoad = useSharedInvocationDetail(effectiveClient?.getInvocationDetail, inspectedInvocationId);
  const inspectedAsk = useAskedForSeveral({
    invocationId: inspectedInvocationId, running: inspectedRunning, snapshot: session.launch_snapshot ?? null,
    nodeId: inspectedRecord?.node_id ?? inspectedLive?.nodeId ?? null, kind: inspectedRecord?.kind ?? inspectedLive?.kind ?? null,
    loadDetail: inspectedDetailLoad,
  });
  const inspectorHelpers: ReactNode = inspectedInvocationId !== null && (inspectedSubagents !== null || inspectedAsk.asked) ? (
    <SubagentPanel
      key={inspectedInvocationId} sessionId={session.id} invocationId={inspectedInvocationId} running={inspectedRunning}
      agentName={inspectedFacts?.context.agentName ?? t('insideRun.untitled')} heading={false} testId="inspector-subagents"
      askedForSeveral={inspectedAsk.asked} harnessId={inspectedAsk.harnessId}
    />
  ) : undefined;

  const quietFieldClass =
    'h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25';

  return (
    <AttachmentHostContext value={pictureHost}>
    <DrawerHostContext value={sessionDrawerHost ?? shellDrawerHost}>
    <div
      data-testid="session-workspace"
      className="relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-x-hidden overflow-y-auto text-foreground"
    >
      <SessionTreeBreadcrumb session={session} client={effectiveClient} />
      {/* Row 1: Session header */}
      <header className="flex min-w-0 shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 pt-3 pb-1">
        <div className="flex min-w-[min(100%,14rem)] flex-1 flex-wrap items-center gap-x-2 gap-y-1">
          <Button
            variant="ghost"
            size="sm"
            testId="session-back-home"
            onClick={onBackToHome}
            className="-ml-1"
          >
            <Icon name="arrow-left" />
            {t(`shell.page.${backTo}`)}
          </Button>

          {/* Not connected, the status is what was last known: the dot claims no run. */}
          <span
            data-testid="session-status-dot"
            className={`size-2 shrink-0 rounded-full ${unreachable ? 'bg-status-idle' : `${formatSessionStatusDotClass(session.status)}${session.status === 'Running' ? ' animate-pulse' : ''}`}`}
            title={unreachable ? t('session.lastKnown', { status: formatSessionStatusLabel(session.status) }) : formatSessionStatusLabel(session.status)}
          />

          {editingTitle ? (
            <form
              onSubmit={handleRenameSubmit}
              className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5"
            >
              <input
                type="text"
                {...part('field', { size: 'sm', state: { invalid: titleError !== null } })}
                data-testid="session-title-input"
                value={titleDraft}
                aria-label={t('session.nameLabel')}
                aria-invalid={titleError !== null}
                onChange={(e) => {
                  setTitleDraft(e.target.value);
                  setTitleError(null);
                }}
                autoFocus
                className="h-8 w-72 rounded-md border border-input bg-field px-2.5 text-sm font-semibold text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
              <Button
                type="submit"
                variant="ghost"
                size="icon"
                ariaLabel={t('session.saveTitle')}
                className="text-status-success"
              >
                <Icon name="check" />
              </Button>
              {titleError !== null ? <span role="alert" data-testid="session-title-input-error" className="basis-full text-2xs text-status-error">{titleError}</span> : null}
            </form>
          ) : (
            <div className="flex min-w-[min(100%,8rem)] max-w-full items-center gap-0.5">
              <h1
                data-testid="session-title"
                title={session.title}
                className="min-w-0 truncate text-sm font-semibold tracking-tight text-foreground"
              >
                {session.title}
              </h1>
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel={t('session.rename')}
                testId="session-rename-button"
                onClick={() => {
                  setTitleDraft(session.title);
                  setEditingTitle(true);
                }}
                className="min-w-6 [&_svg]:size-3"
              >
                <Icon name="pencil" />
              </Button>
            </div>
          )}

          {/* Waiting questions are the one announcement on every tab: the chip takes the person to the first. */}
          {pendingQuestions > 0 ? (
            <button type="button" {...part('chip', { tone: 'warning' })} data-testid="session-answer-chip" onClick={goToFirstQuestion} className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-sm bg-status-warning/14 px-2 py-0.5 text-xs font-medium tabular-nums text-foreground transition-colors hover:bg-status-warning/22 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
              <Icon name="message-circle-question-mark" className="size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
              {t(pendingQuestions === 1 ? 'session.questions.answer.one' : 'session.questions.answer.other', { count: pendingQuestions })}
            </button>
          ) : null}

          <span
            data-testid="session-header-status-strip"
            className="flex min-w-0 max-w-full flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground"
          >
            {/* An ended session says how in one word, and no time is left. */}
            {sessionEnded ? <><span data-testid="session-ended" className="font-medium text-foreground">{t(session.status === 'Completed' ? 'session.ended.finished' : session.status === 'Failed' ? 'session.ended.failed' : 'session.ended.stopped')}</span><span aria-hidden="true">·</span></> : null}
            <span className="tabular-nums">{progressSummaryText}</span>
            {/* How long it has gone on, moving each second until it ends; then the time it took. */}
            <span aria-hidden="true">·</span>
            <SessionDuration session={session} testId="session-duration" />
            {/* Nothing left to estimate (no cards to do, or none with an estimate) shows nothing. */}
            {!sessionEnded && session.current_estimate != null && session.current_estimate.duration_secs.max > 0 ? (
              <>
                <span aria-hidden="true">·</span>
                <span data-testid="session-estimate-left" className="tabular-nums" title={t('session.timeLeftHint')}>
                  {t('session.timeLeft', { range: formatMinutesRange(session.current_estimate.duration_secs) })}
                </span>
                {isPartial(session.current_estimate) ? (
                  <>
                    <span aria-hidden="true">·</span>
                    <span title={t('session.partialHint')}>{partialLabel()}</span>
                  </>
                ) : null}
              </>
            ) : null}
            {waitingItemsCount > 0 && pendingQuestions === 0 ? (
              <>
                <span aria-hidden="true">·</span>
                <span
                  data-testid="session-needs-you"
                  className="tabular-nums text-status-warning"
                  title={t('session.needsYouHint')}
                >
                  {`${t('palette.needsYou')}: ${String(waitingItemsCount)}`}
                </span>
              </>
            ) : null}
            <span aria-hidden="true">·</span>
            <span className="truncate" title={session.project_name}>
              {session.project_name}
            </span>
            {session.trigger_attribution != null ? (
              <>
                <span aria-hidden="true">·</span>
                <button type="button" {...part('chip', { tone: 'neutral' })} data-testid="session-trigger-attribution" onClick={() => { if (session.trigger_attribution != null) openProjectTriggers(session.trigger_attribution.trigger_id); }} title={t('session.openTrigger')} className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                  <Icon name="zap" className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="truncate">{t('session.startedBy', { name: session.trigger_attribution.trigger_name })}</span>
                  <span className="tabular-nums">{new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }).format(session.trigger_attribution.fired_at_utc_ms)}</span>
                </button>
              </>
            ) : null}
            {session.spec_id != null ? (
              <>
                <span aria-hidden="true">·</span>
                <button type="button" {...part('chip', { tone: 'neutral' })} data-testid="session-linked-spec-link" onClick={handleOpenLinkedSpec} className="inline-flex max-w-60 cursor-pointer items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                  <Icon name="file-text" className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="truncate">{linkedSpec?.title ?? session.spec_id}</span>
                  {linkedSpecVersion !== null ? <span className="shrink-0 tabular-nums text-muted-foreground">{`v${String(linkedSpecVersion)}`}</span> : null}
                </button>
              </>
            ) : null}
          </span>

          {/* Last, in the free room only (no basis of its own): when it comes or goes nothing else in the header moves. */}
          {unreachable && !appOffline ? (
            <span role="status" data-testid="session-not-connected" title={t('session.notConnected')} className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
              {t('session.notConnected')}
            </span>
          ) : null}
        </div>

        <div className="flex min-w-0 max-w-full shrink-0 flex-wrap items-center gap-1.5">
          <ReviewLater cards={session.cards} />
          <YoloSwitchesPopover
            testId="session-yolo-toggle"
            value={yoloSwitches}
            error={yoloError}
            explainChat={chatClient !== undefined}
            onToggle={(kind, on) => { void useSessionStore.getState().flipSessionYolo(session.id, kind, on); }}
          />

          {/* A session inside never delivers: the flow step that runs it folds its work into the parent. */}
          {isChildSession ? (
            <span data-testid="session-delivered-by-parent" className="inline-flex items-center gap-1.5 px-2 text-xs text-muted-foreground">
              <Icon name="git-branch" className="size-3.5" aria-hidden="true" />
              {t('session.deliveredByParent')}
            </span>
          ) : (
          <Popover open={sessionMenuOpen} onOpenChange={setSessionMenuOpen}>
            <PopoverTrigger
              testId="session-delivery-trigger"
              ariaLabel={`${t('glossary.delivery.label')}: ${deliveryStateLabel}`}
              variant="ghost"
            >
              <Icon name="git-branch" className="size-3.5" />
              <span className="tabular-nums">{deliveryStateLabel}</span>
              <Icon name="chevron-down" className="size-3 opacity-70" />
            </PopoverTrigger>
            <PopoverContent
              align="end"
              testId="session-delivery-popover"
              className="w-[22rem] p-3"
            >
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-semibold tracking-tight text-foreground tabular-nums">
                    {deliveredCountLabel ?? t('session.nothingDelivered')}
                  </span>
                  <Button
                    variant="secondary"
                    size="sm"
                    testId="session-deliver-now"
                    disabled={delivery?.busy === true}
                    onClick={handleDeliverNow}
                  >
                    {t('session.deliverNow')}
                  </Button>
                </div>

                <div className="flex flex-col gap-1">
                  <span id="session-delivery-timing-label" className="text-xs font-medium text-muted-foreground">
                    {t('session.whenTo')} <TermHint term="delivery">{t('session.deliver')}</TermHint>
                  </span>
                  <DeliveryTimingSelect
                    testId="session-delivery-timing"
                    aria-labelledby="session-delivery-timing-label"
                    value={session.delivery_policy}
                    disabled={delivery?.busy === true}
                    onChange={(policy) => {
                      void useSessionStore.getState().setDeliveryTiming(session.id, policy, spec003Client);
                    }}
                  />
                </div>

                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    {t('session.commitAuthor')}
                  </span>
                  <select
                    {...part('field', { size: 'sm' })}
                    aria-label={t('session.commitAuthorMode')}
                    value={session.commit_author_mode}
                    onChange={(e) => {
                      const val = e.target.value;
                      if (val === 'KeepAgentName' || val === 'UseGitConfig') {
                        void useSessionStore
                          .getState()
                          .updateSession(session.id, {
                            commit_author_mode: val,
                          });
                      }
                    }}
                    className={quietFieldClass}
                  >
                    {ALL_COMMIT_AUTHOR_MODES.map((mode) => (
                      <option key={mode} value={mode}>
                        {t(COMMIT_AUTHOR_LABELS[mode])}
                      </option>
                    ))}
                  </select>
                </label>

                <div className="flex flex-col gap-0.5 border-t border-border pt-2">
                  <button
                    type="button"
                    {...part('menu-item')}
                    data-testid="session-copy-to-project"
                    onClick={() => { setCopyDialogOpen(true); }}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                  >
                    <Icon name="copy" className="size-3.5 text-muted-foreground" />
                    {t('session.copyToProject')}
                  </button>
                  <button
                    type="button"
                    {...part('menu-item')}
                    data-testid="session-take-back-delivery"
                    onClick={() => { setSessionMenuOpen(false); setDeliveryNotice(null); setTakeBackOpen(true); }}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                  >
                    <Icon name="undo-2" className="size-3.5 text-muted-foreground" />
                    <span className="truncate">{t('session.takeBack')}</span>
                  </button>
                </div>

                {deliveryNotice !== null ? (
                  <span data-testid="session-delivery-notice" className={`text-2xs tabular-nums ${deliveryNotice.error ? 'text-status-error' : 'text-status-success'}`}>
                    {deliveryNotice.text}
                  </span>
                ) : null}
              </div>
            </PopoverContent>
          </Popover>
          )}

          {archived ? <Badge tone="warning" testId="session-archived">{t('session.archivedBadge')}</Badge> : null}
          <ActionMenu ariaLabel={t('session.options')} testId="session-controls-trigger" contentTestId="session-controls-menu" align="end">
            <DropdownMenuItem testId="session-rename" onSelect={() => { setTitleDraft(session.title); setEditingTitle(true); }}>{t('retention.rename')}</DropdownMenuItem>
            <DropdownMenuItem testId="session-archive" onSelect={toggleArchived}>{archived ? t('retention.unarchive') : t('retention.archive')}</DropdownMenuItem>
            {canMakeTrigger ? (
              <DropdownMenuItem testId="session-make-trigger" onSelect={handleMakeTrigger}>
                <Icon name="zap" className="size-3.5 text-muted-foreground" aria-hidden="true" />
                {t('session.makeTrigger')}
              </DropdownMenuItem>
            ) : null}
            {sessionEnded || repeats ? null : (
              <>
                <DropdownMenuItem testId="session-control-finish" disabled={controlBusy} onSelect={() => { setConfirmControl('finish'); }}>
                  <span className="flex flex-col">
                    <span>{t('session.finish')}</span>
                    <span className="text-2xs text-muted-foreground">{t('session.finishHint')}</span>
                  </span>
                </DropdownMenuItem>
                <DropdownMenuItem testId="session-control-cancel" destructive disabled={controlBusy} onSelect={() => { setConfirmControl('cancel'); }}>
                  {t('session.cancel')}
                </DropdownMenuItem>
              </>
            )}
            {isChildSession ? null : (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuItem testId="session-delete" destructive onSelect={() => { setDeleting(true); }}>{t('retention.delete')}</DropdownMenuItem>
              </>
            )}
          </ActionMenu>
          <DeleteImpactDialog
            target={deleting ? { kind: 'session', id: session.id, name: session.title, stops: !sessionEnded } : null}
            client={retention}
            onCancel={() => { setDeleting(false); }}
            onConfirm={deleteSession}
          />

          {chatClient === undefined ? null : <SessionChatToggle open={chatOpen} onToggle={toggleChat} />}

          <Button
            variant="secondary"
            size="sm"
            testId="session-add-turn-button"
            onClick={openAddTurnDialog}
          >
            <Icon name="plus" />
            {t('session.addTurn')}
          </Button>

          {canPause ? (
            <OfflineGuard control="pause">{(offline) => (
              <Button variant="ghost" size="sm" testId="session-pause-resume-toggle" disabled={controlBusy || offline} onClick={() => { runControl('pause'); }}>
                <Icon name="pause" />
                {t('session.pause')}
              </Button>
            )}</OfflineGuard>
          ) : null}

        </div>
      </header>
      <SessionFailureBanner
        session={session}
        view={activeView?.id}
        onOpenStep={(turnId) => {
          selectTurn(turnId);
          handleOpenView('turn');
        }}
        onOpenLog={openFailureLog}
      />
      {isChildSession ? null : <DeliveryStatusBar session={session} folders={projectFolders} client={spec003Client} folderClient={spec002Client} />}

      <SessionPauseBanner
        session={session}
        busy={controlBusy}
        onStopNow={() => {
          setConfirmControl('stop-now');
        }}
        onResume={() => {
          runControl('resume');
        }}
        costLimit={costLimitControls}
      />
      <SessionRoundsBar
        session={session}
        busy={controlBusy}
        onStartNow={() => { runRoundControl(effectiveClient?.startRoundNow); }}
        onStop={handleStopRounds}
      />
      {controlError !== null ? (
        <p role="alert" data-testid="session-control-error" title={controlError} className="mx-4 mt-1 truncate text-xs text-status-error">
          {controlError}
        </p>
      ) : null}
      <SessionControlConfirm action={confirmControl} onConfirm={runControl} onClose={() => { setConfirmControl(null); }} />
      {waitingPicture !== undefined && !sessionEnded ? (
        <div role="status" data-testid="session-picture-waiting" className="mx-4 mt-1 flex items-center justify-between gap-3 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-1.5 text-xs text-status-warning">
          <span className="flex min-w-0 items-center gap-2">
            <Icon name="image" className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="font-medium">{t('session.picture.waiting')}</span>
            <span className="truncate text-muted-foreground">{waitingPicture.name}</span>
          </span>
          <Button type="button" variant="ghost" size="sm" testId="session-picture-open" onClick={() => { setOpenPictureId(waitingPicture.id); }} className="h-6 shrink-0 text-xs text-status-warning hover:bg-status-warning/15 hover:text-status-warning">{t('session.picture.handIn')}</Button>
        </div>
      ) : null}
      {openPicture !== undefined && pictureClient !== null ? (
        <PictureRequestDialog
          request={openPicture}
          client={pictureClient}
          assetUrl={pictureAssetUrl}
          onFulfilled={(done) => { usePictureRequestStore.getState().receive(done); setOpenPictureId(null); }}
          onClose={() => { setOpenPictureId(null); }}
        />
      ) : null}

      <IdentityChangedNotice sessionId={session.id} folders={writableFolders} />

      {isSpecStale && linkedSpec !== undefined ? (
        <div role="status" data-testid="session-spec-stale-notice" className="mx-4 mt-1 flex items-center justify-between gap-3 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-1.5 text-xs text-status-warning">
          <div className="flex min-w-0 items-center gap-2">
            <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" />
            <span>{`${t('session.spec.newer')} `}<span className="font-medium tabular-nums">{t('session.spec.versions', { current: linkedSpec.current_version, linked: String(session.spec_version) })}</span></span>
          </div>
          <Button type="button" variant="ghost" size="sm" testId="session-spec-stale-open" onClick={handleOpenLinkedSpec} className="h-6 shrink-0 text-xs text-status-warning hover:bg-status-warning/15 hover:text-status-warning">{t('session.spec.view')}</Button>
        </div>
      ) : null}

      {session.status === 'BlockedNeedsYou' ? (
        <BlockedBanner cards={session.cards} blockedBy={session.blocked_by ?? []} onOpenBoard={visibleViewIds.includes('board') ? () => { handleOpenView('board'); } : undefined} />
      ) : null}

      {/* Row 2: Turn line */}
      <SessionTurnLine
        session={session}
        selectedTurnId={resolvedSelectedTurn?.id ?? null}
        onSelectTurn={selectTurn}
        onOpenGate={(turnId) => {
          selectTurn(turnId);
          handleOpenView('turn');
        }}
        client={effectiveClient}
      />

      {/* Row 3: Plugin-driven view tabs (NEVER includes Retrospective) */}
      <nav
        aria-label={t('session.views')}
        data-testid="session-menu-tabs"
        className="flex shrink-0 items-center gap-0.5 overflow-x-auto px-4 pb-2"
      >
        {visibleViews.map((view) => {
          const isActive = activeView?.id === view.id;
          return (
            <button
              key={view.id}
              type="button"
              {...part('tab', { state: { selected: isActive } })}
              data-testid={`session-tab-${view.id}`}
              aria-current={isActive ? 'page' : undefined}
              onPointerEnter={(): void => {
                preloadSessionView(view);
              }}
              onFocus={(): void => {
                preloadSessionView(view);
              }}
              onClick={() => {
                useSessionStore.getState().closeCardDiff();
                switchTab(view.id);
              }}
              className={
                isActive
                  ? 'inline-flex h-7 shrink-0 items-center rounded-md bg-primary/14 px-2.5 text-xs font-medium text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                  : 'inline-flex h-7 shrink-0 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
              }
            >
              {view.label === translate('en', `session.view.${view.id}`) ? t(`session.view.${view.id}`) : view.label}
            </button>
          );
        })}
      </nav>

      {/* Active View Panel; from 1280px the chat and the drawers sit beside it, below it they overlay its right edge.
          It never gets shorter than a view needs to be usable (the Graph's least canvas with its bar):
          under a tall header and a failure banner the page scrolls instead (#34). */}
      <div className="relative flex min-h-[22.5rem] min-w-0 flex-1">
      <AnswerContext value={answerContext}>
      <div data-testid="session-view-region" className={diffExpanded ? 'flex min-h-0 min-w-0 flex-1 flex-col' : 'min-h-0 min-w-0 flex-1 overflow-y-auto'}>
        {deferredActiveView === undefined || diffExpanded ? null : (
          <SessionInvocationContext value={invocationContextValue}><EstimateClientContext value={estimateClient ?? null}><CardDetailContext value={openCardDetail}>
            <Suspense fallback={<SessionViewFallback />}>
              <ErrorBoundary key={deferredActiveView.id} onHome={onBackToHome} testId="session-tab-error-boundary">
                <SessionViewSlot Component={getLazySessionView(deferredActiveView)} viewProps={viewProps} />
              </ErrorBoundary>
            </Suspense>
          </CardDetailContext></EstimateClientContext></SessionInvocationContext>
        )}
        {diffCard === undefined ? null : (
          <CardReviewPanel key={diffCard.id} session={session} card={diffCard} folders={sessionFolders} client={effectiveClient} expanded={diffExpanded} />
        )}
        {pluginScope === null || diffExpanded ? null : (
          <ScopedPluginSlot slot="session_view_section" scope={pluginScope} projectId={session.project_id ?? null} entries={pluginScopes.entries} className="mx-auto max-w-4xl px-6 pb-12" />
        )}
      </div>
      </AnswerContext>
      {chatOpen && chatClient !== undefined ? (
        // Its header centres "Chat" on the thread switcher (the shared drawer aligns to the top). It
        // takes the focus of a click inside on no control, so a `c` typed next is no shortcut.
        // Hidden, not closed, while the inspector shows: one drawer on the right at a time, and the chat keeps its thread.
        <div data-testid={CHAT_SLOT_TEST_ID} tabIndex={-1} className={cn('flex shrink-0 outline-none max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30 [&>aside>header]:items-center', inspectedInvocationId !== null && 'hidden')}>
          <SessionChatDrawer key={session.id} sessionId={session.id} client={chatClient} streamClient={eventStreamClient} drafts={chatDrafts} focusKey={chatFocusKey} onClose={closeChat} />
        </div>
      ) : null}
      <div
        ref={setSessionDrawerHost}
        data-testid="session-drawer-host"
        data-side={inspectorSide}
        // On the Board the panel lies over the lanes at every width (they scroll sideways under it);
        // elsewhere it docks beside the view from xl up.
        className={cn(
          DRAWER_HOST_CLASS,
          'shrink-0',
          activeView?.id === 'board'
            ? cn('absolute inset-y-0 z-30 shadow-pop', inspectorSide === 'left' ? 'left-0' : 'right-0')
            : cn('max-xl:absolute max-xl:inset-y-0 max-xl:z-30', inspectorSide === 'left' ? 'order-first max-xl:left-0' : 'max-xl:right-0'),
        )}
      />
      </div>

      {copyDialogOpen ? (
        <CopyToProjectModal
          session={session}
          folders={writableFolders}
          client={documentsClient}
          onClose={() => { setCopyDialogOpen(false); }}
          onCopied={(text) => {
            setDeliveryNotice({ text, error: false });
            setCopyDialogOpen(false);
            onCopyToProject?.(session);
          }}
        />
      ) : null}

      {takeBackOpen ? (
        <TakeBackDeliveryModal
          session={session}
          folders={projectFolders}
          documentsOfRecord={effectiveProjects.find((p) => p.id === session.project_id)?.settings?.documents_of_record === true}
          onClose={() => { setTakeBackOpen(false); }}
          onTakenBack={(text) => { setTakeBackOpen(false); setDeliveryNotice({ text, error: false }); }}
        />
      ) : null}

      <PersonalizedTurnDialog
        isOpen={addTurnOpen}
        mode="create"
        initialTurn={null}
        defaultRound={Math.max(1, session.current_round)}
        agents={agents}
        onClose={() => {
          setAddTurnOpen(false);
        }}
        onCreateTurn={handleCreateTurn}
      />

      {/* Under the expanded review page the card panel waits: collapsing the page brings it back. */}
      {detailCardRecord !== undefined && !diffExpanded ? (
        <EstimateClientContext value={estimateClient ?? null}>
          <CardDetailDrawer
            key={detailCardRecord.id} session={session} card={detailCardRecord} client={effectiveClient}
            invocations={resolvedInvocations} onInspectInvocation={handleInspectInvocation} onOpenCard={openCardDetail}
            // The card panel stays under the review, so closing the review comes back to it.
            onOpenChanges={(path) => { useSessionStore.getState().openCardDiff(session.id, detailCardRecord.id, path); }}
            onClose={() => { setDetailCard(null); }}
          />
        </EstimateClientContext>
      ) : null}

      {inspectedInvocationId !== null ? (
        <DrawerLayer testId="session-inspector-layer">
          <LiveActivityScope session={session} invocationId={inspectedInvocationId} records={resolvedInvocations}>
            {(live) => (
              <DeferredInvocationInspectorSlot
                key={inspectedInvocationId} invocationId={inspectedInvocationId} autoFocus
                loadInvocationDetail={inspectedDetailLoad} onLoadBlobText={loadBlobText}
                apiBaseUrl={resolvedApiBaseUrl} onInspectInvocation={handleInspectInvocation} live={live} asked={inspectedAsked}
                loadPromptParts={promptPartsClient.invocationParts}
                inside={effectiveClient?.getSubRun === undefined ? undefined : { read: insideRead, live: liveInside, watch: watchInside, loadSubRun: effectiveClient.getSubRun, buildTree: buildSubRunTree, readCommand: readProcessCommand }}
                context={inspectedFacts?.context}
                problem={inspectedProblem}
                helpers={inspectorHelpers}
                onClose={(): void => { setInspectedInvocation(null); }}
              />
            )}
          </LiveActivityScope>
        </DrawerLayer>
      ) : null}
    </div>
    </DrawerHostContext>
    </AttachmentHostContext>
  );
}
