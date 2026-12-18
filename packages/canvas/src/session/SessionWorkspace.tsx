import {
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from 'react';
import type {
  ComponentType,
  FormEvent,
  LazyExoticComponent,
  ReactElement,
} from 'react';
import type {
  AgentProfile,
  CommitAuthorMode,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DeliveryPolicy,
  FlowGraph,
  LinkedFolder,
  PluginRegistry,
  Project,
  ProjectId,
  ProjectSpecSummary,
  Session,
  SessionStatus,
  SessionTurn,
  SessionViewContext,
  SessionViewId,
  SessionViewPlugin,
  SessionViewProps,
  SessionViewTab,
  SpecId,
  TriggerId,
  TurnId,
} from '@prometheon/contracts';
import { sessionYoloSwitches, useFlowGraphStore, useNavigationStore, useProjectStore, useSessionStore, withYoloFlips } from '@prometheon/domain';
import type { SessionControlAction, Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import { getOfflineBundledFlows } from '../offlineDefinitions';
import { ActionMenu, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DropdownMenuItem, FIELD_CLASS, Popover, PopoverContent, PopoverTrigger, Skeleton } from '@prometheon/ui';
import {
  AlertTriangle,
  ArrowLeft,
  Check,
  ChevronDown,
  Copy,
  FileText,
  GitBranch,
  Pause,
  Pencil,
  Plus,
  Undo2,
  Zap,
} from 'lucide-react';
import { createDefaultPluginRegistry } from '../registry';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { SessionControlConfirm, SessionPauseBanner } from './SessionPauseBanner';
import type { ConfirmedSessionControl } from './SessionPauseBanner';
import { SessionTurnLine } from './SessionTurnLine';
import { BlockedBanner, ReviewLater, YoloSwitchesPopover } from './YoloSwitchesPopover';

export interface SessionWorkspaceProps {
  readonly session: Session;
  readonly activeTab: SessionViewTab;
  readonly agents: readonly AgentProfile[];
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly projects?: readonly Project[] | undefined;
  readonly specs?: readonly ProjectSpecSummary[] | undefined;
  readonly spec002Client?: Spec002ApiClient | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly registry?: PluginRegistry | undefined;
  readonly onChangeTab: (tab: SessionViewTab) => void;
  readonly onBackToHome: () => void;
  readonly onOpenProjectSpec?: ((projectId: ProjectId, specId: SpecId) => void) | undefined;
  readonly onCopyToProject?: ((session: Session) => void) | undefined;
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
  const created = lazy(() => plugin.loadComponent());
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

const DELIVERY_POLICY_LABELS: Readonly<Record<DeliveryPolicy, string>> = {
  AfterEachRoundIntegration:
    'After each round, once Integration has passed',
  AfterFinalTurn: 'After final turn',
  Manual: 'Manual',
};

const ALL_DELIVERY_POLICIES: readonly DeliveryPolicy[] = [
  'AfterEachRoundIntegration',
  'AfterFinalTurn',
  'Manual',
];

const COMMIT_AUTHOR_LABELS: Readonly<Record<CommitAuthorMode, string>> = {
  KeepAgentName: "Keep the agent's name",
  UseGitConfig: 'Use git config',
};

const ALL_COMMIT_AUTHOR_MODES: readonly CommitAuthorMode[] = [
  'KeepAgentName',
  'UseGitConfig',
];

/** The daemon's `is_ended`: an ended session takes no Pause, Finish or Cancel. */
function isSessionEnded(status: SessionStatus): boolean {
  switch (status) {
    case 'Completed':
    case 'Failed':
    case 'Stopped':
    case 'StoppedAtLimit':
    case 'Cancelled':
      return true;
    case 'Running':
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'Pausing':
    case 'Paused':
      return false;
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

function getSessionStatusDotClass(status: SessionStatus): string {
  switch (status) {
    case 'Completed':
    case 'Running':
      return 'bg-status-success';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    case 'Paused':
    case 'Pausing':
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'Failed':
      return 'bg-status-error';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

/** What a trigger made from this session launches: the same flow or turns, brief and choices. */
function launchOf(session: Session): CreateSessionRequest {
  const snap = session.launch_snapshot;
  return {
    project_id: session.project_id ?? null,
    flow_id: session.flow_id ?? null,
    project_name: session.project_name,
    title: session.title,
    brief: session.brief,
    yolo_enabled: session.yolo_enabled,
    // A flow session is launched from its flow again; a session of hand-written turns repeats them.
    turns: session.flow_id != null ? [] : session.turns.map((t) => ({
      title: t.title,
      round: t.round,
      requires: t.requires,
      output_spec: t.output_spec,
      human_gate: t.human_gate,
      loop_label: t.loop_label ?? null,
      agent_names: t.agents.map((a) => a.agent_name),
    })),
    delivery_policy: session.delivery_policy,
    commit_author_mode: session.commit_author_mode,
    spec_id: session.spec_id ?? null,
    skip_spec_turn: session.skip_spec_turn ?? null,
    skip_optional_steps: session.skip_optional_steps ?? null,
    folder_bindings: session.folder_bindings ?? null,
    yolo: session.yolo ?? snap?.yolo ?? null,
    max_rounds: snap?.max_rounds ?? null,
    cards_by: snap?.cards_by ?? null,
    input_is_spec: snap?.input_is_spec ?? null,
    selected_folder_ids: snap?.selected_folder_ids ?? null,
    named_inputs: snap?.named_inputs ?? null,
    node_overrides: snap?.node_overrides ?? null,
    disabled_node_ids: snap?.chosen_disabled_node_ids ?? null,
    attachments: snap?.attachments ?? null,
  };
}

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
    registry,
    onChangeTab,
    onBackToHome,
    onOpenProjectSpec,
    onCopyToProject,
  } = props;

  const resolvedRegistry = useMemo<PluginRegistry>(
    () => registry ?? createDefaultPluginRegistry(),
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
  const resolvedFlows = useMemo<readonly FlowGraph[]>(() => {
    if (flows !== undefined) {
      return flows;
    }
    return [activeStoreFlow, ...getOfflineBundledFlows(sessionClient)];
  }, [flows, activeStoreFlow, sessionClient]);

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

  useEffect(() => {
    if (activeView !== undefined && activeView.id !== activeTab) {
      onChangeTab(activeView.id);
    }
  }, [activeView, activeTab, onChangeTab]);

  const [selectedTurnId, setSelectedTurnId] = useState<TurnId | null>(
    session.active_turn_id ?? session.turns[0]?.id ?? null,
  );
  const [editingTitle, setEditingTitle] = useState<boolean>(false);
  const [titleDraft, setTitleDraft] = useState<string>(session.title);
  const [addTurnOpen, setAddTurnOpen] = useState<boolean>(false);
  const [deliveryNotice, setDeliveryNotice] = useState<string | null>(null);
  const [copyDialogOpen, setCopyDialogOpen] = useState<boolean>(false);
  const [copyFolderId, setCopyFolderId] = useState<string>('');
  const [copySubdir, setCopySubdir] = useState<string>('');
  const [copySubmitting, setCopySubmitting] = useState<boolean>(false);
  const [copyError, setCopyError] = useState<string | null>(null);
  const [controlBusy, setControlBusy] = useState<boolean>(false);
  const [confirmControl, setConfirmControl] = useState<ConfirmedSessionControl | null>(null);
  const [controlError, setControlError] = useState<string | null>(null);
  const [sessionMenuOpen, setSessionMenuOpen] = useState<boolean>(false);

  const resolvedSelectedTurn = useMemo<SessionTurn | null>(() => {
    const matched = session.turns.find((t) => t.id === selectedTurnId);
    if (matched !== undefined) {
      return matched;
    }
    const activeMatched = session.turns.find(
      (t) => t.id === session.active_turn_id,
    );
    return activeMatched ?? session.turns[0] ?? null;
  }, [session.turns, session.active_turn_id, selectedTurnId]);

  const doneCardsCount = session.cards.filter(
    (card) => card.column === 'Done',
  ).length;
  const doneTurnsCount = session.turns.filter(
    (turn) => turn.status === 'Done',
  ).length;
  const waitingItemsCount =
    session.turns.filter((t) => t.status === 'WaitingForYou').length +
    session.cards.filter(
      (c) => c.column === 'HumanReview' || c.column === 'Blocked',
    ).length;

  const progressSummaryText =
    session.cards.length > 0
      ? `${String(doneCardsCount)} of ${String(session.cards.length)} cards are done`
      : `${String(doneTurnsCount)} of ${String(session.turns.length)} turns done`;

  const handleRenameSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = titleDraft.trim();
    setEditingTitle(false);
    if (trimmed.length === 0 || trimmed === session.title) {
      setTitleDraft(session.title);
      return;
    }
    void useSessionStore
      .getState()
      .updateSession(session.id, { title: trimmed });
  };

  // What the daemon confirmed, plus the flips still on their way.
  const yoloFlips = useSessionStore((s) => s.yoloFlips[session.id]);
  const yoloError = useSessionStore((s) => s.yoloErrors[session.id]);
  const yoloSwitches = withYoloFlips(sessionYoloSwitches(session), yoloFlips ?? []);

  const handleDeliverNow = (): void => {
    const nextRound = Math.max(
      session.delivered_round + 1,
      session.current_round,
    );
    void useSessionStore
      .getState()
      .updateSession(session.id, { delivered_round: nextRound });
    setDeliveryNotice(`Delivered round ${String(nextRound)}.`);
  };

  const handleTakeBackDelivery = (): void => {
    const nextRound = Math.max(0, session.delivered_round - 1);
    void useSessionStore
      .getState()
      .updateSession(session.id, { delivered_round: nextRound });
    setDeliveryNotice(
      nextRound === 0
        ? `Took back delivery of ${session.project_name}.`
        : `Reverted delivery to round ${String(nextRound)}.`,
    );
  };

  const handleCreateTurn = async (
    input: CreateSessionTurnInput,
  ): Promise<void> => {
    const updated = await useSessionStore
      .getState()
      .addTurn(session.id, input);
    if (updated !== null) {
      const added = updated.turns[updated.turns.length - 1];
      if (added !== undefined) {
        setSelectedTurnId(added.id);
      }
    }
  };

  const handleCopyToProjectSubmit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    if (copySubmitting || copyFolderId.length === 0) return;
    if (effectiveClient?.copySessionToProject === undefined) {
      setCopyError('Daemon client unavailable to copy session files.');
      return;
    }
    setCopySubmitting(true);
    setCopyError(null);
    try {
      const trimmedSubdir = copySubdir.trim();
      const resp = await effectiveClient.copySessionToProject(session.id, {
        folder_id: copyFolderId,
        ...(trimmedSubdir.length > 0 ? { target_subdir: trimmedSubdir } : {}),
      });
      const label = writableFolders.find((f) => f.id === resp.folder_id)?.label ?? resp.folder_id;
      setDeliveryNotice(`Copied ${String(resp.written_paths.length)} file(s) to ${label}.`);
      setCopyDialogOpen(false);
      onCopyToProject?.(session);
    } catch (err: unknown) {
      setCopyError(err instanceof Error ? err.message : 'Failed to copy session docs.');
    } finally {
      setCopySubmitting(false);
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

  const canMakeTrigger = session.project_id != null && effectiveClient?.createTrigger !== undefined;
  const handleMakeTrigger = (): void => {
    if (session.project_id == null || effectiveClient?.createTrigger === undefined) return;
    // Made off, called from this computer only, at most once a day: the person sets it up before it runs.
    effectiveClient.createTrigger(session.project_id, {
      name: session.title,
      enabled: false,
      kind: { kind: 'local_call' },
      launch: launchOf(session),
      overlap: 'queue',
      daily_ceiling: 1,
    }).then((made) => { openProjectTriggers(made.id); })
      .catch((err: unknown) => { setControlError(err instanceof Error ? err.message : 'The trigger could not be made.'); });
  };

  const runControl = (action: SessionControlAction): void => {
    setConfirmControl(null);
    setSessionMenuOpen(false);
    setControlBusy(true);
    void useSessionStore
      .getState()
      .controlSession(session.id, action, spec003Client)
      .then((ok) => {
        setControlError(ok ? null : useSessionStore.getState().errorMessage ?? 'The session could not be changed.');
      })
      .finally(() => {
        setControlBusy(false);
      });
  };
  const sessionEnded = isSessionEnded(session.status);
  const canPause = !sessionEnded && session.status !== 'Pausing' && session.status !== 'Paused';

  const openAddTurnDialog = useCallback((): void => {
    setAddTurnOpen(true);
  }, []);

  const handleOpenView = useCallback(
    (viewId: SessionViewId): void => {
      if (visibleViewIds.includes(viewId)) {
        onChangeTab(viewId);
      }
    },
    [visibleViewIds, onChangeTab],
  );

  const viewProps: SessionViewProps = {
    session,
    agents,
    flows: resolvedFlows,
    selectedTurnId: resolvedSelectedTurn?.id ?? null,
    onSelectTurn: setSelectedTurnId,
    onOpenView: handleOpenView,
    visibleViewIds,
    onAddTurn: openAddTurnDialog,
  };

  const deliveryStateLabel =
    session.delivered_round > 0
      ? `Delivered · round ${String(session.delivered_round)}`
      : 'Not delivered';

  const quietFieldClass =
    'h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25';

  return (
    <div
      data-testid="session-workspace"
      className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto text-foreground"
    >
      {/* Row 1: Session header */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 pt-3 pb-1">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Button
            variant="ghost"
            size="sm"
            testId="session-back-home"
            onClick={onBackToHome}
            className="-ml-1"
          >
            <ArrowLeft />
            Home
          </Button>

          <span
            className={`size-2 shrink-0 rounded-full ${getSessionStatusDotClass(session.status)}`}
            title={session.status}
          />

          {editingTitle ? (
            <form
              onSubmit={handleRenameSubmit}
              className="flex items-center gap-1.5"
            >
              <input
                type="text"
                data-testid="session-title-input"
                value={titleDraft}
                onChange={(e) => {
                  setTitleDraft(e.target.value);
                }}
                autoFocus
                className="h-8 w-72 rounded-md border border-input bg-field px-2.5 text-sm font-semibold text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
              <Button
                type="submit"
                variant="ghost"
                size="icon"
                ariaLabel="Save session title"
                className="text-status-success"
              >
                <Check />
              </Button>
            </form>
          ) : (
            <div className="flex min-w-0 items-center gap-0.5">
              <h1
                data-testid="session-title"
                title={session.title}
                className="truncate text-sm font-semibold tracking-tight text-foreground"
              >
                {session.title}
              </h1>
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel="Rename session"
                testId="session-rename-button"
                onClick={() => {
                  setTitleDraft(session.title);
                  setEditingTitle(true);
                }}
                className="[&_svg]:size-3"
              >
                <Pencil />
              </Button>
            </div>
          )}

          <span className="flex min-w-0 shrink items-center gap-1.5 truncate text-xs text-muted-foreground">
            <span className="tabular-nums">{progressSummaryText}</span>
            {waitingItemsCount > 0 ? (
              <>
                <span aria-hidden="true">·</span>
                <span
                  className="tabular-nums text-status-warning"
                  title="Turns and cards waiting for your review"
                >
                  Needs you: {String(waitingItemsCount)}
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
                <button type="button" data-testid="session-trigger-attribution" onClick={() => { if (session.trigger_attribution != null) openProjectTriggers(session.trigger_attribution.trigger_id); }} title="Open the trigger" className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-[11px] font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                  <Zap className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="truncate">{`Started by ${session.trigger_attribution.trigger_name}, `}</span>
                  <span className="tabular-nums">{new Date(session.trigger_attribution.fired_at_utc_ms).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })}</span>
                </button>
              </>
            ) : null}
            {session.spec_id != null ? (
              <>
                <span aria-hidden="true">·</span>
                <button type="button" data-testid="session-linked-spec-link" onClick={handleOpenLinkedSpec} className="inline-flex max-w-60 cursor-pointer items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-[11px] font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                  <FileText className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="truncate">{linkedSpec?.title ?? session.spec_id}</span>
                  {linkedSpecVersion !== null ? <span className="shrink-0 tabular-nums text-muted-foreground">{`v${String(linkedSpecVersion)}`}</span> : null}
                </button>
              </>
            ) : null}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <ReviewLater cards={session.cards} />
          <YoloSwitchesPopover
            testId="session-yolo-toggle"
            value={yoloSwitches}
            error={yoloError}
            onToggle={(kind, on) => { void useSessionStore.getState().flipSessionYolo(session.id, kind, on); }}
          />

          <Popover open={sessionMenuOpen} onOpenChange={setSessionMenuOpen}>
            <PopoverTrigger
              testId="session-delivery-trigger"
              ariaLabel={`Delivery: ${deliveryStateLabel}`}
              variant="ghost"
            >
              <GitBranch className="size-3.5" />
              <span className="tabular-nums">{deliveryStateLabel}</span>
              <ChevronDown className="size-3 opacity-70" />
            </PopoverTrigger>
            <PopoverContent
              align="end"
              testId="session-delivery-popover"
              className="w-[22rem] p-3"
            >
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-semibold tracking-tight text-foreground tabular-nums">
                    {session.delivered_round > 0
                      ? `Delivered, round ${String(session.delivered_round)}`
                      : 'Nothing delivered yet'}
                  </span>
                  <Button
                    variant="secondary"
                    size="sm"
                    testId="session-deliver-now"
                    onClick={handleDeliverNow}
                  >
                    Deliver now
                  </Button>
                </div>

                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    When to deliver
                  </span>
                  <select
                    aria-label="Delivery policy"
                    value={session.delivery_policy}
                    onChange={(e) => {
                      const val = e.target.value;
                      if (
                        val === 'AfterEachRoundIntegration' ||
                        val === 'AfterFinalTurn' ||
                        val === 'Manual'
                      ) {
                        void useSessionStore
                          .getState()
                          .updateSession(session.id, { delivery_policy: val });
                      }
                    }}
                    className={quietFieldClass}
                  >
                    {ALL_DELIVERY_POLICIES.map((policy) => (
                      <option key={policy} value={policy}>
                        {DELIVERY_POLICY_LABELS[policy]}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    Commit author
                  </span>
                  <select
                    aria-label="Commit author mode"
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
                        {COMMIT_AUTHOR_LABELS[mode]}
                      </option>
                    ))}
                  </select>
                </label>

                <div className="flex flex-col gap-0.5 border-t border-border pt-2">
                  <button
                    type="button"
                    data-testid="session-copy-to-project"
                    onClick={() => {
                      const scopedIds = new Set(
                        (session.folder_bindings ?? []).map((b) => b.folder_id),
                      );
                      const preferred =
                        writableFolders.find((f) => scopedIds.has(f.id)) ??
                        writableFolders[0];
                      setCopyFolderId(preferred?.id ?? '');
                      setCopyError(null);
                      setCopyDialogOpen(true);
                    }}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  >
                    <Copy className="size-3.5 text-muted-foreground" />
                    Copy to project...
                  </button>
                  <button
                    type="button"
                    data-testid="session-take-back-delivery"
                    onClick={handleTakeBackDelivery}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  >
                    <Undo2 className="size-3.5 text-muted-foreground" />
                    <span className="truncate">
                      Take back the delivery of {session.project_name}
                    </span>
                  </button>
                </div>

                {deliveryNotice !== null ? (
                  <span className="text-[11px] tabular-nums text-status-success">
                    {deliveryNotice}
                  </span>
                ) : null}
              </div>
            </PopoverContent>
          </Popover>

          {sessionEnded && !canMakeTrigger ? null : (
            <ActionMenu ariaLabel="Session options" testId="session-controls-trigger" contentTestId="session-controls-menu" align="end">
              {canMakeTrigger ? (
                <DropdownMenuItem testId="session-make-trigger" onSelect={handleMakeTrigger}>
                  <Zap className="size-3.5 text-muted-foreground" aria-hidden="true" />
                  Make a trigger from this session
                </DropdownMenuItem>
              ) : null}
              {sessionEnded ? null : (
                <>
                  <DropdownMenuItem testId="session-control-finish" disabled={controlBusy} onSelect={() => { setConfirmControl('finish'); }}>
                    <span className="flex flex-col">
                      <span>Finish session</span>
                      <span className="text-[11px] text-muted-foreground">Steps not done yet are skipped.</span>
                    </span>
                  </DropdownMenuItem>
                  <DropdownMenuItem testId="session-control-cancel" destructive disabled={controlBusy} onSelect={() => { setConfirmControl('cancel'); }}>
                    Cancel session
                  </DropdownMenuItem>
                </>
              )}
            </ActionMenu>
          )}

          <Button
            variant="secondary"
            size="sm"
            testId="session-add-turn-button"
            onClick={openAddTurnDialog}
          >
            <Plus />
            Add turn
          </Button>

          {canPause ? (
            <Button
              variant="primary"
              size="sm"
              testId="session-pause-resume-toggle"
              disabled={controlBusy}
              onClick={() => {
                runControl('pause');
              }}
            >
              <Pause />
              Pause
            </Button>
          ) : null}

        </div>
      </header>

      <SessionPauseBanner
        session={session}
        busy={controlBusy}
        onStopNow={() => {
          setConfirmControl('stop-now');
        }}
        onResume={() => {
          runControl('resume');
        }}
      />
      {controlError !== null ? (
        <p role="alert" data-testid="session-control-error" title={controlError} className="mx-4 mt-1 truncate text-xs text-status-error">
          {controlError}
        </p>
      ) : null}
      <SessionControlConfirm action={confirmControl} onConfirm={runControl} onClose={() => { setConfirmControl(null); }} />

      {isSpecStale && linkedSpec !== undefined ? (
        <div role="status" data-testid="session-spec-stale-notice" className="mx-4 mt-1 flex items-center justify-between gap-3 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-1.5 text-xs text-status-warning">
          <div className="flex min-w-0 items-center gap-2">
            <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
            <span>{'A newer version of this spec exists '}<span className="font-medium tabular-nums">{`(v${String(linkedSpec.current_version)} vs linked v${String(session.spec_version)})`}</span></span>
          </div>
          <Button type="button" variant="ghost" size="sm" testId="session-spec-stale-open" onClick={handleOpenLinkedSpec} className="h-6 shrink-0 text-xs text-status-warning hover:bg-status-warning/15 hover:text-status-warning">View in Specs</Button>
        </div>
      ) : null}

      {session.status === 'BlockedNeedsYou' ? (
        <BlockedBanner cards={session.cards} blockedBy={session.blocked_by ?? []} onOpenBoard={visibleViewIds.includes('board') ? () => { handleOpenView('board'); } : undefined} />
      ) : null}

      {/* Row 2: Turn line */}
      <SessionTurnLine
        session={session}
        selectedTurnId={resolvedSelectedTurn?.id ?? null}
        onSelectTurn={(turnId) => {
          setSelectedTurnId(turnId);
        }}
      />

      {/* Row 3: Plugin-driven view tabs (NEVER includes Retrospective) */}
      <nav
        aria-label="Session views"
        data-testid="session-menu-tabs"
        className="flex shrink-0 items-center gap-0.5 overflow-x-auto px-4 pb-2"
      >
        {visibleViews.map((view) => {
          const isActive = activeView?.id === view.id;
          return (
            <button
              key={view.id}
              type="button"
              data-testid={`session-tab-${view.id}`}
              aria-current={isActive ? 'page' : undefined}
              onClick={() => {
                onChangeTab(view.id);
              }}
              className={
                isActive
                  ? 'inline-flex h-7 shrink-0 items-center rounded-md bg-primary/14 px-2.5 text-xs font-medium text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                  : 'inline-flex h-7 shrink-0 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
              }
            >
              {view.label}
            </button>
          );
        })}
      </nav>

      {/* Active View Panel */}
      <main className="flex-1">
        {activeView === undefined ? null : (
          <Suspense fallback={<SessionViewFallback />}>
            <SessionViewSlot
              key={activeView.id}
              Component={getLazySessionView(activeView)}
              viewProps={viewProps}
            />
          </Suspense>
        )}
      </main>

      <Dialog open={copyDialogOpen} onOpenChange={setCopyDialogOpen}>
        <DialogContent testId="copy-to-project-dialog">
          <DialogHeader>
            <DialogTitle>Copy session docs to project</DialogTitle>
            <DialogDescription>Pick a writable linked folder to write this session&apos;s documents into.</DialogDescription>
          </DialogHeader>
          <form onSubmit={(e) => { void handleCopyToProjectSubmit(e); }} className="space-y-3 px-5 py-4">
            {writableFolders.length === 0 ? (
              <p data-testid="copy-to-project-no-folders" className="text-xs text-muted-foreground">
                No writable (ReadWrite) linked folders are available for this project.
              </p>
            ) : (
              <>
                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">Target folder</span>
                  <select aria-label="Target folder" data-testid="copy-to-project-folder-select" value={copyFolderId} onChange={(e) => setCopyFolderId(e.target.value)} className={FIELD_CLASS}>
                    {writableFolders.map((folder) => <option key={folder.id} value={folder.id}>{folder.label} ({folder.path})</option>)}
                  </select>
                </label>
                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">Target subdirectory (optional)</span>
                  <input type="text" data-testid="copy-to-project-subdir-input" value={copySubdir} onChange={(e) => setCopySubdir(e.target.value)} placeholder="e.g. docs/session" className={FIELD_CLASS} />
                </label>
              </>
            )}
            {copyError !== null ? <p data-testid="copy-to-project-error" className="text-xs text-status-error">{copyError}</p> : null}
            <DialogFooter className="border-t-0 px-0 pb-0">
              <Button type="button" variant="ghost" size="sm" testId="copy-to-project-cancel" disabled={copySubmitting} onClick={() => setCopyDialogOpen(false)}>Cancel</Button>
              <Button type="submit" variant="primary" size="sm" testId="copy-to-project-confirm" disabled={copySubmitting || copyFolderId.length === 0 || writableFolders.length === 0}>
                {copySubmitting ? 'Copying...' : 'Copy docs'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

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
    </div>
  );
}
