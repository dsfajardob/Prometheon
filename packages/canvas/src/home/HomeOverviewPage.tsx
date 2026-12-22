import { useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentProfile,
  AttentionItem,
  AttentionKind,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  FlowGraph,
  FlowId,
  Project,
  ProjectId,
  Session,
  SessionId,
  SessionStatus,
  SessionTurn,
  SessionViewTab,
  TurnStatus,
} from '@prometheon/contracts';
import { gateGoOnLabel } from '@prometheon/contracts';
import {
  buildRunPriceLookup,
  computeAttentionItems,
  computeContinueSessions,
  computeLast30DaysOverview,
  createBuilderApiClient,
  describeSessionStand,
  differingFolders,
  specCheckWaits,
  findGateForAttention,
  instantiateTemplateWithFallback,
  listBuiltInFlowGraphTemplates,
  sortFlowTemplates,
  useAgentRosterStore,
  useBuilderStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  AttentionResolutionDecision,
  BuilderApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  InstantiateTemplateResponse,
} from '@prometheon/domain';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  PageContainer,
  PageHeader,
  SectionHeading,
  StatTile,
} from '@prometheon/ui';
import { SpecCheckActions } from '../session/SpecChecksPanel';
import {
  Folder,
  FolderOpen,
  GitBranch,
  HardDrive,
  Play,
  Plus,
  Sparkles,
} from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';
import { FlowTemplateGallery } from '../flows/FlowTemplateGallery';
import { useDefinitionUpdates } from '../flows/useDefinitionUpdates';
import { FolderUnavailableNote } from '../workspace/FolderUnavailableNote';
import { CommitIdentityChip, ProjectIdentityNote, useIdentityOverviews } from './CommitIdentityChip';
import {
  buildInputClassName,
  extractSubmissionError,
  getPrimaryFolder,
  mergeFieldErrors,
  sortProjectsByRecency,
} from '../workspace/shared';

export interface HomeOverviewPageProps {
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  readonly projects: readonly Project[];
  readonly activeProjectId?: ProjectId | null | undefined;
  readonly loadingProjects?: boolean | undefined;
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onOpenNewSession?: (() => void) | undefined;
  readonly onOpenSession: (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ) => void;
  readonly onResolveAttention?:
    | ((
        itemId: string,
        decision: AttentionResolutionDecision,
      ) => void | Promise<void>)
    | undefined;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  readonly onCreateProject: (
    req: CreateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onDeleteProject: (
    projectId: ProjectId,
  ) => Promise<boolean | void> | void;
  readonly onClearProjectErrors?: (() => void) | undefined;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly templates?: readonly FlowGraph[] | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  /** Reads the offers of newer shipped templates; without it none are read. */
  readonly definitionUpdatesClient?: HarnessConfigApiClient | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  /** Reads the commit identity; without one nothing is read and no chip shows. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onUseTemplate?:
    | ((template: FlowGraph) => void | Promise<void>)
    | undefined;
  readonly onTemplateInstantiated?:
    | ((result: InstantiateTemplateResponse) => void | Promise<void>)
    | undefined;
}

function formatRelativeTime(timestampMs: number): string {
  const diffMs = Math.max(0, Date.now() - timestampMs);
  const minutes = Math.floor(diffMs / 60_000);
  if (minutes < 1) {
    return 'just now';
  }
  if (minutes < 60) {
    return `${String(minutes)}m ago`;
  }
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    return `${String(hours)}h ago`;
  }
  const days = Math.floor(hours / 24);
  return `${String(days)}d ago`;
}

function formatCompactTokens(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${(tokens / 1_000).toFixed(1)}k`;
  }
  return String(tokens);
}

function getAttentionDecision(
  kind: AttentionKind,
): { readonly decision: AttentionResolutionDecision; readonly label: string } | null {
  switch (kind) {
    case 'HumanReviewGate':
      return { decision: 'approve', label: 'Approve' };
    case 'TurnWaitingForYou':
    case 'AgentQuestion':
      return { decision: 'continue', label: 'Continue' };
    case 'FailedTurn':
      return { decision: 'retry', label: 'Retry' };
    case 'BlockedCard':
    case 'QuotaWarning':
    case 'ModelRemoved':
    case 'BreakpointReached':
    case 'BlockedTrigger':
    case 'AppetiteExceeded':
    case 'SessionPaused':
    case 'DeliveryWaiting':
    case 'QuotaExhausted':
    case 'UnreadProgram':
    case 'UnreadCodeNode':
      return null;
    default:
      return kind satisfies never;
  }
}

function getAttentionDotClass(kind: AttentionKind): string {
  switch (kind) {
    case 'HumanReviewGate':
    case 'TurnWaitingForYou':
      return 'bg-status-warning';
    case 'AgentQuestion':
      return 'bg-status-running';
    case 'BlockedCard':
    case 'FailedTurn':
    case 'QuotaWarning':
      return 'bg-status-error';
    case 'ModelRemoved':
    case 'BreakpointReached':
    case 'BlockedTrigger':
    case 'AppetiteExceeded':
    case 'SessionPaused':
    case 'DeliveryWaiting':
    case 'QuotaExhausted':
    case 'UnreadProgram':
    case 'UnreadCodeNode':
      return 'bg-status-warning';
    default:
      return kind satisfies never;
  }
}

function getSessionStatusLightClass(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'bg-status-warning';
    case 'Running':
      return 'bg-status-success animate-pulse';
    case 'Failed':
      return 'bg-status-error';
    case 'Paused':
    case 'Pausing':
      return 'bg-status-idle';
    case 'Completed':
      return 'bg-status-success';
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    default:
      return status satisfies never;
  }
}

function getTurnDotClass(
  turn: SessionTurn,
  isCurrent: boolean,
): string {
  if (isCurrent) {
    return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
  }
  const status: TurnStatus = turn.status;
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'h-2 w-2 rounded-full bg-status-success';
    case 'Running':
    case 'WaitingForYou':
      return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
    case 'Failed':
      return 'h-2 w-2 rounded-full bg-status-error';
    case 'Pending':
      return 'h-2 w-2 rounded-full bg-border-strong';
    default:
      return status satisfies never;
  }
}

function findLatestSessionForProject(
  project: Project,
  sessions: readonly Session[],
): Session | null {
  const matching = sessions.filter(
    (session) =>
      session.project_id === project.id ||
      session.project_name.trim().toLowerCase() ===
        project.name.trim().toLowerCase(),
  );
  if (matching.length === 0) {
    return null;
  }
  const sorted = [...matching].sort(
    (a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms,
  );
  return sorted[0] ?? null;
}

export function HomeOverviewPage(props: HomeOverviewPageProps): ReactElement {
  const {
    sessions,
    agents,
    projects,
    activeProjectId = null,
    loadingProjects = false,
    projectErrorMessage,
    projectFieldErrors,
    onOpenNewSession,
    onOpenSession,
    onResolveAttention,
    onOpenProject,
    onCreateProject,
    onDeleteProject,
    onClearProjectErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    templates,
    harnessClient,
    definitionUpdatesClient,
    builderClient,
    identityClient,
    onOpenBuilder,
    onUseTemplate,
    onTemplateInstantiated,
  } = props;

  const identityProjectIds = useMemo(() => projects.filter((p) => p.available !== false).map((p) => p.id), [projects]);
  const identity = useIdentityOverviews(identityClient, identityProjectIds);

  const [pendingTemplateId, setPendingTemplateId] = useState<FlowId | null>(null);
  const definitionUpdates = useDefinitionUpdates(definitionUpdatesClient);
  const [builderPrompt, setBuilderPrompt] = useState<string>('');
  const [launchingBuilder, setLaunchingBuilder] = useState<boolean>(false);
  const [showNewProjectForm, setShowNewProjectForm] = useState<boolean>(false);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
  const [name, setName] = useState<string>('');
  const [rootPath, setRootPath] = useState<string>('');
  const [description, setDescription] = useState<string>('');
  const [assetOutputSubdir, setAssetOutputSubdir] = useState<string>('outputs');
  const [submittingProject, setSubmittingProject] = useState<boolean>(false);
  const [deletingProjectId, setDeletingProjectId] = useState<ProjectId | null>(
    null,
  );
  const [resolvingAttentionId, setResolvingAttentionId] = useState<
    string | null
  >(null);
  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const sessionErrorMessage = useSessionStore((state) => state.errorMessage);
  const gates = useSessionStore((state) => state.gates);
  const gateNotice = useSessionStore((state) => state.gateNotice);
  // On a cold start the workbench hands the daemon client to the store after this page's own
  // effects ran: the gates are read when the client is there, not only when the page mounts.
  const sessionClient = useSessionStore((state) => state.client);
  useEffect(() => {
    if (sessionClient !== null) void useSessionStore.getState().loadGates(sessionClient);
  }, [sessionClient]);
  useEffect(() => (): void => { useSessionStore.getState().clearGateNotice(); }, []);

  const sortedStarterTemplates = useMemo<readonly FlowGraph[]>(
    () => sortFlowTemplates(templates ?? listBuiltInFlowGraphTemplates()),
    [templates],
  );

  const handleUseStarterTemplate = async (template: FlowGraph): Promise<void> => {
    if (onUseTemplate !== undefined) {
      await onUseTemplate(template);
      return;
    }
    setPendingTemplateId(template.id);
    try {
      const result = await instantiateTemplateWithFallback(template, harnessClient);
      if (onTemplateInstantiated !== undefined) {
        await onTemplateInstantiated(result);
      } else {
        useFlowGraphStore.getState().loadFlow(result.flow);
        useNavigationStore.getState().setActivePage('flows');
      }
    } finally {
      setPendingTemplateId(null);
    }
  };

  // Triggers that fired but did not start their session are known only to the daemon.
  const daemonAttention = useSessionStore((state) => state.daemonAttention);

  const attentionItems = useMemo<readonly AttentionItem[]>(
    () => [...computeAttentionItems(sessions, agents, gates ?? []), ...daemonAttention],
    [sessions, agents, gates, daemonAttention],
  );
  // Sessions past their appetite are listed after what needs the user, as information: no action, not counted.
  const daemonNotices = useSessionStore((state) => state.daemonNotices);
  const listedItems = useMemo(() => [...attentionItems, ...daemonNotices], [attentionItems, daemonNotices]);

  // A session stopped at a gate does not go on, so it is not offered under Continue.
  const resumableSessions = useMemo<readonly Session[]>(
    () => sessions.filter((session) => session.status !== 'Stopped'),
    [sessions],
  );

  const continueSessions = useMemo<readonly Session[]>(
    () => computeContinueSessions(resumableSessions),
    [resumableSessions],
  );

  const displayedSessions = useMemo<readonly Session[]>(() => {
    if (continueSessions.length > 0) {
      return continueSessions;
    }
    return [...resumableSessions]
      .sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms)
      .slice(0, 3);
  }, [continueSessions, resumableSessions]);

  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const overview = useMemo(
    () =>
      computeLast30DaysOverview(
        sessions,
        undefined,
        buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents),
      ),
    [sessions, harnesses, agents],
  );

  const sortedProjects = useMemo<readonly Project[]>(
    () => sortProjectsByRecency(projects),
    [projects],
  );

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(projectFieldErrors, localFieldErrors),
    [projectFieldErrors, localFieldErrors],
  );

  const hasCreateFieldError =
    mergedFieldErrors['name'] !== undefined ||
    mergedFieldErrors['root_path'] !== undefined ||
    mergedFieldErrors['description'] !== undefined ||
    mergedFieldErrors['asset_output_subdir'] !== undefined;

  const isCreateFormVisible = showNewProjectForm || hasCreateFieldError;

  const resolvedErrorMessage =
    localErrorMessage ??
    (projectErrorMessage !== undefined &&
    projectErrorMessage !== null &&
    projectErrorMessage.trim().length > 0
      ? projectErrorMessage
      : null);

  const maxBucketActivity = useMemo<number>(() => {
    let maxVal = 1;
    for (const bucket of overview.dailyBuckets) {
      const score =
        bucket.totalTokens > 0
          ? bucket.totalTokens
          : bucket.turnsCompleted * 1000;
      if (score > maxVal) {
        maxVal = score;
      }
    }
    return maxVal;
  }, [overview.dailyBuckets]);

  function clearLocalFieldError(field: string): void {
    setLocalFieldErrors((prev) => {
      if (prev[field] === undefined) {
        return prev;
      }
      const next: Record<string, string> = {};
      for (const [key, value] of Object.entries(prev)) {
        if (key !== field) {
          next[key] = value;
        }
      }
      return next;
    });
  }

  function handleDismissError(): void {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
  }

  async function handleResolveClick(
    item: AttentionItem,
    decision: AttentionResolutionDecision,
  ): Promise<void> {
    if (onResolveAttention === undefined) {
      return;
    }
    setResolvingAttentionId(item.id);
    try {
      await onResolveAttention(item.id, decision);
      // The read may have found a select-cards gate, which is never decided here: its cards are
      // chosen on the Board.
      const found = findGateForAttention(item, useSessionStore.getState().gates ?? [], sessions);
      if (found?.kind === 'select_items') onOpenSession(item.session_id, 'board');
    } finally {
      setResolvingAttentionId((current) =>
        current === item.id ? null : current,
      );
    }
  }

  async function submitCreateProject(): Promise<void> {
    const trimmedName = name.trim();
    const trimmedRootPath = rootPath.trim();
    const trimmedDescription = description.trim();
    const trimmedSubdir = assetOutputSubdir.trim();

    const validationErrors: Record<string, string> = {};
    if (trimmedName.length === 0) {
      validationErrors['name'] = 'Project name is required.';
    }
    if (trimmedRootPath.length === 0) {
      validationErrors['root_path'] = 'Workspace root folder path is required.';
    }

    if (Object.keys(validationErrors).length > 0) {
      setLocalFieldErrors(validationErrors);
      setLocalErrorMessage('Please fix the highlighted fields below.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
    setSubmittingProject(true);

    try {
      const created = await onCreateProject({
        name: trimmedName,
        description: trimmedDescription,
        root_path: trimmedRootPath,
        asset_output_subdir: trimmedSubdir.length > 0 ? trimmedSubdir : '.',
      });
      if (created !== null && created !== undefined) {
        setName('');
        setRootPath('');
        setDescription('');
        setAssetOutputSubdir('outputs');
        setShowNewProjectForm(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmittingProject(false);
    }
  }

  function handleProjectFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitCreateProject();
  }

  async function handleBuilderStarterSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const trimmed = builderPrompt.trim();
    if (trimmed.length === 0 || launchingBuilder) return;
    setLaunchingBuilder(true);
    try {
      const client = builderClient ?? createBuilderApiClient(resolveApiBaseUrl());
      const store = useBuilderStore.getState();
      const created = await store.startChat(client, {
        title: trimmed.slice(0, 48),
        ...(activeProjectId !== null ? { project_id: activeProjectId } : {}),
        initial_message: trimmed,
      });
      if (created !== null) {
        await store.sendChatMessage(
          client,
          created.id,
          trimmed,
          activeProjectId !== null ? { projectId: activeProjectId } : undefined,
        );
      }
      setBuilderPrompt('');
      if (onOpenBuilder !== undefined) onOpenBuilder();
      else useNavigationStore.getState().setActivePage('builder');
    } finally {
      setLaunchingBuilder(false);
    }
  }

  async function runDeleteProject(projectId: ProjectId): Promise<void> {
    setLocalErrorMessage(null);
    setDeletingProjectId(projectId);
    try {
      await onDeleteProject(projectId);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    } finally {
      setDeletingProjectId((current) =>
        current === projectId ? null : current,
      );
    }
  }

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(
            'Unable to reach the local daemon to browse folders. Start the daemon or enter a folder path directly.',
          ),
        )),
    [onBrowseDirectory],
  );

  const createFolderHandler = useMemo(
    () =>
      onCreateDirectory !== undefined
        ? (
            parentPath: string,
            folderName: string,
          ): Promise<BrowseDirectoryResponse> =>
            onCreateDirectory(parentPath, folderName)
        : undefined,
    [onCreateDirectory],
  );

  const nameError = mergedFieldErrors['name'];
  const rootPathError = mergedFieldErrors['root_path'];
  const descriptionError = mergedFieldErrors['description'];
  const subdirError = mergedFieldErrors['asset_output_subdir'];

  return (
    <main
      data-testid="home-overview-page"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title="Home"
          actions={
            <>
              <CommitIdentityChip
                global={identity.global}
                anyFolderDiffers={Object.values(identity.byProject).some((o) => differingFolders(o, 1).shown.length > 0)}
                checking={identity.checking}
                onCheckAgain={identity.checkAgain}
              />
              <Button
                variant="secondary"
                size="md"
                ariaPressed={isCreateFormVisible}
                onClick={(): void => {
                  setShowNewProjectForm((prev) => !prev);
                }}
                testId="home-open-project-button"
              >
                <FolderOpen aria-hidden="true" />
                <span>Open project</span>
              </Button>
              <Button
                variant="primary"
                size="md"
                onClick={(): void => {
                  onOpenNewSession?.();
                }}
                testId="home-new-session-button"
              >
                <Plus aria-hidden="true" />
                <span>New session</span>
              </Button>
            </>
          }
        />

        {resolvedErrorMessage !== null ? (
          <ErrorBanner
            title="Project workspace error"
            messages={[resolvedErrorMessage]}
            onDismiss={handleDismissError}
            testId="project-home-error-banner"
          />
        ) : null}

        <section
          data-testid="home-builder-starter"
          aria-label="Start with Builder"
          className="rounded-lg border border-border bg-card p-3.5 shadow-card"
        >
          <form onSubmit={(e): void => { void handleBuilderStarterSubmit(e); }} className="flex flex-wrap items-center gap-2">
            <Sparkles className="size-4 shrink-0 text-primary" aria-hidden="true" />
            <input
              type="text"
              data-testid="home-builder-prompt-input"
              aria-label="Describe the team you want"
              value={builderPrompt}
              disabled={launchingBuilder}
              onChange={(e): void => { setBuilderPrompt(e.currentTarget.value); }}
              placeholder="Describe the team you want..."
              className={buildInputClassName(false, 'min-w-[240px] flex-1')}
            />
            <Button
              type="submit"
              variant="secondary"
              size="md"
              disabled={launchingBuilder || builderPrompt.trim().length === 0}
              testId="home-builder-prompt-submit"
            >
              <span>{launchingBuilder ? 'Opening…' : 'Start in Builder'}</span>
            </Button>
          </form>
        </section>

        {isCreateFormVisible ? (
          <section
            data-testid="new-project-form-panel"
            aria-labelledby="home-new-project-heading"
            className="rounded-lg border border-border bg-card p-5 shadow-card"
          >
            <div className="mb-4 space-y-0.5">
              <h2
                id="home-new-project-heading"
                className="text-sm font-semibold tracking-tight text-card-foreground"
              >
                Open a folder as a project
              </h2>
              <p className="text-xs text-muted-foreground">
                Prometheon keeps its metadata in FLOW_DATA_DIR, so your folder
                stays clean.
              </p>
            </div>

            <form
              onSubmit={handleProjectFormSubmit}
              noValidate
              className="space-y-4"
              data-testid="new-project-form"
            >
              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-root-path"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>Workspace root folder</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <div className="flex items-stretch gap-2">
                    <input
                      id="home-new-project-root-path"
                      name="root_path"
                      type="text"
                      required
                      value={rootPath}
                      disabled={submittingProject}
                      onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                        setRootPath(event.currentTarget.value);
                        clearLocalFieldError('root_path');
                      }}
                      placeholder="/Users/you/projects/my-workspace"
                      aria-invalid={rootPathError !== undefined}
                      aria-describedby={
                        rootPathError !== undefined
                          ? 'home-new-project-root-path-hint new-project-root-path-error'
                          : 'home-new-project-root-path-hint'
                      }
                      className={buildInputClassName(
                        rootPathError !== undefined,
                        'font-mono text-xs',
                      )}
                    />
                    {/* Raw button so it stretches to the field's height. */}
                    <button
                      type="button"
                      disabled={submittingProject}
                      data-testid="browse-root-folder-button"
                      onClick={(): void => {
                        setIsFolderPickerOpen(true);
                      }}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      Browse…
                    </button>
                  </div>
                  <p
                    id="home-new-project-root-path-hint"
                    className="text-[11px] leading-4 text-muted-foreground"
                  >
                    Any writable local folder, Git or not.
                  </p>
                  <FieldErrorText
                    id="new-project-root-path-error"
                    message={rootPathError}
                    testId="new-project-root-path-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-name"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>Project name</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <input
                    id="home-new-project-name"
                    name="name"
                    type="text"
                    required
                    value={name}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setName(event.currentTarget.value);
                      clearLocalFieldError('name');
                    }}
                    placeholder="e.g., Prometheon Web App"
                    aria-invalid={nameError !== undefined}
                    {...(nameError !== undefined
                      ? { 'aria-describedby': 'new-project-name-error' }
                      : {})}
                    className={buildInputClassName(nameError !== undefined)}
                  />
                  <FieldErrorText
                    id="new-project-name-error"
                    message={nameError}
                    testId="new-project-name-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-description"
                    className="text-xs font-medium text-foreground"
                  >
                    Description
                  </label>
                  <input
                    id="home-new-project-description"
                    name="description"
                    type="text"
                    value={description}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setDescription(event.currentTarget.value);
                      clearLocalFieldError('description');
                    }}
                    placeholder="Short summary of this workspace"
                    aria-invalid={descriptionError !== undefined}
                    {...(descriptionError !== undefined
                      ? {
                          'aria-describedby': 'new-project-description-error',
                        }
                      : {})}
                    className={buildInputClassName(
                      descriptionError !== undefined,
                    )}
                  />
                  <FieldErrorText
                    id="new-project-description-error"
                    message={descriptionError}
                    testId="new-project-description-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-subdir"
                    className="text-xs font-medium text-foreground"
                  >
                    Asset output subfolder
                  </label>
                  <input
                    id="home-new-project-subdir"
                    name="asset_output_subdir"
                    type="text"
                    value={assetOutputSubdir}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setAssetOutputSubdir(event.currentTarget.value);
                      clearLocalFieldError('asset_output_subdir');
                    }}
                    placeholder="outputs"
                    aria-invalid={subdirError !== undefined}
                    {...(subdirError !== undefined
                      ? { 'aria-describedby': 'new-project-subdir-error' }
                      : {})}
                    className={buildInputClassName(
                      subdirError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                  <FieldErrorText
                    id="new-project-subdir-error"
                    message={subdirError}
                    testId="new-project-subdir-error"
                  />
                </div>
              </div>

              <div className="flex items-center justify-end gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="md"
                  onClick={(): void => {
                    setShowNewProjectForm(false);
                  }}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  variant="secondary"
                  size="md"
                  disabled={submittingProject}
                  testId="create-project-submit"
                >
                  {submittingProject ? 'Creating project…' : 'Create project'}
                </Button>
              </div>
            </form>
          </section>
        ) : null}

        {/* 1. Needs you */}
        <section
          data-testid="home-section-needs-you"
          aria-label="Needs you"
          className="space-y-2"
        >
          <SectionHeading
            title="Needs you"
            count={attentionItems.length > 0 ? attentionItems.length : undefined}
            countTestId="home-needs-you-count"
          />
          {gateNotice !== null && (gates ?? []).some((g) => g.gate_id === gateNotice.gateId) ? (
            <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
          ) : null}

          {listedItems.length === 0 ? (
            <p
              data-testid="home-needs-you-empty"
              className="text-[13px] text-muted-foreground"
            >
              Nothing is waiting on you.
            </p>
          ) : (
            <ul className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
              {listedItems.map((item) => {
                const notice = item.kind === 'AppetiteExceeded';
                const gate = notice ? null : findGateForAttention(item, gates ?? [], sessions);
                // A card is decided only at its open gate; without one its row only opens the board. So
                // does the row of a turn that waits at a card's gate: the daemon refuses to go on with it.
                const cardGateTurn = gate === null && (item.turn_id ?? null) !== null
                  && (gates ?? []).some((g) => g.session_id === item.session_id && g.turn_id === item.turn_id && (g.card_id ?? null) !== null);
                const boardOnly = (item.card_code ?? null) !== null || cardGateTurn;
                const resolution =
                  gate === null
                    ? boardOnly ? null : getAttentionDecision(item.kind)
                    : gate.kind === 'select_items'
                      ? null
                      : { decision: 'approve' as const, label: gateGoOnLabel(gate.kind) };
                // A turn held by its spec check (failed, or could not run) is answered here, whichever list found it.
                const checkTurn = sessions.find((x) => x.id === item.session_id)?.turns.find((t) => t.id === item.turn_id);
                const checkFailed = !notice && specCheckWaits(checkTurn);
                const isResolving = resolvingAttentionId === item.id;
                const hasSessionTarget = item.session_id.trim().length > 0;
                const triggerProjectId = item.kind === 'BlockedTrigger' ? (item.project_id ?? null) : null;
                const triggerId = item.trigger_id ?? null;
                // A held breakpoint opens its own inspector in the Graph view, found by its id.
                const breakpointId = item.kind === 'BreakpointReached' ? (item.breakpoint_id ?? null) : null;

                return (
                  <li
                    key={item.id}
                    data-testid={`attention-item-${item.id}`}
                    className="flex items-center gap-3 px-4 py-3"
                  >
                    <span
                      aria-hidden="true"
                      className={`size-2 shrink-0 rounded-full ${getAttentionDotClass(item.kind)}`}
                    />
                    <div className="min-w-0 flex-1">
                      <p className={`truncate text-[13px] text-card-foreground ${notice ? '' : 'font-medium'}`}>
                        {item.sentence}
                      </p>
                      <p className="truncate text-xs text-muted-foreground">
                        {`${item.project_name} · ${item.session_title.length > 0 ? `${item.session_title} · ` : ''}`}
                        <span className="tabular-nums">
                          {formatRelativeTime(item.waiting_since_utc_ms)}
                        </span>
                      </p>
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      {hasSessionTarget && breakpointId !== null ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          testId={`attention-inspect-breakpoint-${item.id}`}
                          onClick={(): void => {
                            useSessionStore.getState().focusBreakpoint(breakpointId);
                            onOpenSession(item.session_id, 'graph');
                          }}
                        >
                          {item.action_label}
                        </Button>
                      ) : hasSessionTarget ? (
                        <Button
                          variant={notice ? 'link' : 'ghost'}
                          size="sm"
                          testId={`attention-open-session-${item.id}`}
                          onClick={(): void => {
                            if (gate?.kind === 'approve_card' && gate.card_id != null) {
                              useSessionStore.getState().openCardDiff(item.session_id, gate.card_id);
                            }
                            onOpenSession(
                              item.session_id,
                              item.turn_id !== null && item.turn_id !== undefined && gate?.kind !== 'select_items' && gate?.kind !== 'approve_card' && !cardGateTurn
                                ? 'turn'
                                : 'board',
                            );
                          }}
                        >
                          {boardOnly ? 'Open the board' : 'Open session'}
                        </Button>
                      ) : null}

                      {triggerProjectId !== null ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          testId={`attention-open-trigger-${item.id}`}
                          onClick={(): void => {
                            if (triggerId !== null) useProjectStore.getState().focusTrigger(triggerId);
                            else useProjectStore.getState().setActiveTab('triggers');
                            void onOpenProject(triggerProjectId);
                          }}
                        >
                          {item.action_label}
                        </Button>
                      ) : null}

                      {checkFailed && checkTurn !== undefined ? (
                        <SpecCheckActions sessionId={item.session_id} turnId={checkTurn.id} testId={`attention-check-${item.id}`} variant="secondary" />
                      ) : resolution !== null && onResolveAttention !== undefined ? (
                        <Button
                          variant="secondary"
                          size="sm"
                          disabled={isResolving}
                          testId={`attention-resolve-${item.id}`}
                          onClick={(): void => {
                            void handleResolveClick(item, resolution.decision);
                          }}
                        >
                          {isResolving ? 'Working…' : resolution.label}
                        </Button>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        {/* 2. Continue */}
        <section
          data-testid="home-section-continue"
          aria-label="Continue"
          className="space-y-2"
        >
          <SectionHeading
            title="Continue"
            count={
              displayedSessions.length > 0 ? displayedSessions.length : undefined
            }
          />

          {displayedSessions.length === 0 ? (
            sessionErrorMessage !== null &&
            sessionErrorMessage.trim().length > 0 ? (
              <p
                role="alert"
                data-testid="home-continue-error"
                title={sessionErrorMessage}
                className="text-[13px] text-muted-foreground"
              >
                Can&apos;t reach the daemon. Your sessions will show here when
                it&apos;s back.
              </p>
            ) : (
              <p
                data-testid="home-continue-empty"
                className="text-[13px] text-muted-foreground"
              >
                No sessions yet. Start one to put an agent or a team to work.
              </p>
            )
          ) : (
            <ul className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
              {displayedSessions.map((session) => {
                const standSummary = describeSessionStand(session);

                return (
                  <li
                    key={session.id}
                    data-testid={`home-continue-card-${session.id}`}
                    className="flex items-center gap-3 px-4 py-3"
                  >
                    <span
                      aria-hidden="true"
                      className={`size-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`}
                    />
                    <div className="flex min-w-0 flex-1 items-baseline gap-2.5">
                      <button
                        type="button"
                        title={session.title}
                        onClick={(): void => {
                          onOpenSession(session.id);
                        }}
                        className="min-w-0 max-w-[60%] shrink-0 cursor-pointer truncate rounded-sm text-left text-[13px] font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                      >
                        {session.title}
                      </button>
                      <span
                        title={`${session.project_name} · ${standSummary}`}
                        className="min-w-0 truncate text-xs tabular-nums text-muted-foreground"
                      >
                        {`${session.project_name} · ${standSummary}`}
                      </span>
                    </div>

                    {session.turns.length > 0 ? (
                      <div
                        role="group"
                        aria-label={`Turns for ${session.title}`}
                        className="hidden shrink-0 items-center gap-0.5 sm:flex"
                      >
                        {session.turns.map((turn) => {
                          const isCurrent =
                            turn.id === session.active_turn_id ||
                            turn.status === 'Running' ||
                            turn.status === 'WaitingForYou';
                          return (
                            <button
                              key={turn.id}
                              type="button"
                              title={`${turn.title} (${turn.status})`}
                              aria-label={`Open turn ${turn.title}`}
                              data-testid={`continue-turn-dot-${session.id}-${turn.id}`}
                              onClick={(): void => {
                                onOpenSession(session.id, 'turn');
                              }}
                              className="inline-flex size-4 cursor-pointer items-center justify-center rounded-full transition-transform hover:scale-125 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                              <span className={getTurnDotClass(turn, isCurrent)} />
                            </button>
                          );
                        })}
                      </div>
                    ) : null}

                    <Button
                      variant="secondary"
                      size="sm"
                      testId={`home-continue-session-${session.id}`}
                      onClick={(): void => {
                        onOpenSession(session.id);
                      }}
                    >
                      <Play aria-hidden="true" />
                      <span>Continue</span>
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        {/* 3. The last 30 days */}
        <section
          data-testid="home-section-last-30-days"
          aria-label="The last 30 days"
          className="space-y-2"
        >
          <SectionHeading
            title="The last 30 days"
          />

          {overview.totalSessions === 0 ? (
            <p
              data-testid="home-last-30-days-empty"
              className="text-[13px] text-muted-foreground"
            >
              No activity in the last 30 days yet.
            </p>
          ) : (
            <>
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
                <StatTile
                  label="Sessions completed"
                  value={`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
                  hint={`${String(overview.activeSessions)} active`}
                />
                <StatTile
                  label="Turns completed"
                  value={String(overview.turnsCompleted)}
                />
                <StatTile
                  label="Cards done"
                  value={`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
                />
                <StatTile
                  label="Tokens"
                  value={formatCompactTokens(
                    overview.totalInputTokens + overview.totalOutputTokens,
                  )}
                  hint={`${formatCompactTokens(overview.totalInputTokens)} in · ${formatCompactTokens(overview.totalOutputTokens)} out`}
                />
                <StatTile
                  label="Cost"
                  value={
                    <>
                      {`$${overview.billedUsd.toFixed(2)}`}{' '}
                      <span className="text-xs font-normal tracking-normal text-muted-foreground">
                        CLI
                      </span>
                    </>
                  }
                  hint={
                    overview.apiEquivalentUsd === null
                      ? 'No model price for API-eq'
                      : `$${overview.apiEquivalentUsd.toFixed(2)} API-eq`
                  }
                />
              </div>

              <div className="grid grid-cols-1 gap-3 lg:grid-cols-5">
                <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-2">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    Daily activity
                  </h3>
                  <div
                    aria-label="30-day daily activity sparkline"
                    className="flex h-16 items-end gap-1"
                  >
                    {overview.dailyBuckets.map((bucket) => {
                      const score =
                        bucket.totalTokens > 0
                          ? bucket.totalTokens
                          : bucket.turnsCompleted * 1000;
                      const heightPercent =
                        score === 0
                          ? 6
                          : Math.max(
                              18,
                              Math.round((score / maxBucketActivity) * 100),
                            );
                      const hasActivity =
                        bucket.totalTokens > 0 || bucket.turnsCompleted > 0;
                      return (
                        <div
                          key={bucket.dayIso}
                          title={`${bucket.dayIso}: ${String(bucket.turnsCompleted)} turns · ${formatCompactTokens(bucket.totalTokens)} tokens`}
                          style={{ height: `${String(heightPercent)}%` }}
                          className={
                            hasActivity
                              ? 'flex-1 rounded-xs bg-primary/85 transition-colors hover:bg-primary'
                              : 'flex-1 rounded-xs bg-accent'
                          }
                        />
                      );
                    })}
                  </div>
                </div>

                <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-3">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    What happened
                  </h3>
                  {overview.recentActivity.length === 0 ? (
                    <p className="text-[13px] text-muted-foreground">
                      No turn activity in the last 30 days.
                    </p>
                  ) : (
                    <ul className="space-y-1.5">
                      {overview.recentActivity.slice(0, 5).map((entry) => (
                        <li
                          key={entry.id}
                          className="flex items-center justify-between gap-3 text-xs"
                        >
                          <div className="flex min-w-0 flex-1 items-center gap-2">
                            <span
                              aria-hidden="true"
                              className="size-1.5 shrink-0 rounded-full bg-status-idle"
                            />
                            <span className="truncate text-card-foreground">
                              {entry.text}
                            </span>
                          </div>
                          <button
                            type="button"
                            onClick={(): void => {
                              onOpenSession(entry.sessionId);
                            }}
                            className="max-w-[40%] shrink-0 cursor-pointer truncate text-[11px] text-muted-foreground transition-colors hover:text-foreground"
                          >
                            {entry.sessionTitle}
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </div>
            </>
          )}
        </section>

        {/* 4. Projects */}
        <section
          data-testid="home-section-projects"
          aria-label="Projects"
          className="space-y-2"
        >
          <SectionHeading
            title="Projects"
            count={sortedProjects.length > 0 ? sortedProjects.length : undefined}
            countTestId="project-count-badge"
          />

          {loadingProjects ? (
            <p
              data-testid="projects-loading"
              className="text-[13px] text-muted-foreground"
            >
              Loading projects…
            </p>
          ) : sortedProjects.length === 0 ? (
            <p
              data-testid="projects-empty-state"
              className="text-[13px] text-muted-foreground"
            >
              No projects yet. Pick a local folder to start one.
            </p>
          ) : (
            <div
              data-testid="projects-list"
              className="grid grid-cols-1 gap-3 md:grid-cols-2"
            >
              {sortedProjects.map((project) => {
                const primaryFolder = getPrimaryFolder(project);
                const gitBranch = primaryFolder?.git_branch ?? null;
                const hasGitBranch =
                  gitBranch !== null && gitBranch.trim().length > 0;
                const isActive = activeProjectId === project.id;
                const isDeleting = deletingProjectId === project.id;
                const isUnavailable = project.available === false;
                const latestSession = findLatestSessionForProject(
                  project,
                  sessions,
                );

                return (
                  <article
                    key={project.id}
                    data-testid={`project-card-${project.id}`}
                    data-available={isUnavailable ? 'false' : 'true'}
                    className={
                      isActive
                        ? 'relative flex flex-col gap-1.5 rounded-lg border border-border bg-card px-4 py-3.5 shadow-card ring-1 ring-primary/50 transition-[box-shadow,border-color]'
                        : 'relative flex flex-col gap-1.5 rounded-lg border border-border bg-card px-4 py-3.5 shadow-card transition-[box-shadow,border-color] hover:border-border-strong hover:shadow-raised'
                    }
                  >
                    <div className="flex items-center gap-2">
                      <Folder
                        className="size-4 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                        <button
                          type="button"
                          data-testid={`open-project-${project.id}`}
                          aria-label={`Open project ${project.name}`}
                          title={`Open ${project.name}`}
                          onClick={(): void => {
                            void onOpenProject(project.id);
                          }}
                          className="cursor-pointer text-left after:absolute after:inset-0 after:rounded-lg after:content-[''] focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-ring/50"
                        >
                          {project.name}
                        </button>
                      </h3>
                      <span
                        data-testid={`project-git-badge-${project.id}`}
                        className="inline-flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground"
                      >
                        {hasGitBranch ? (
                          <>
                            <GitBranch className="size-3" aria-hidden="true" />
                            <span className="font-mono">{gitBranch}</span>
                          </>
                        ) : (
                          <>
                            <HardDrive className="size-3" aria-hidden="true" />
                            <span>Non-Git</span>
                          </>
                        )}
                      </span>
                      <ActionMenu
                        ariaLabel={`More actions for ${project.name}`}
                        testId={`project-menu-${project.id}`}
                        className="relative z-10 -my-1 -mr-1.5"
                      >
                        <DropdownMenuItem
                          destructive
                          disabled={isDeleting}
                          testId={`remove-project-${project.id}`}
                          onSelect={(): void => {
                            void runDeleteProject(project.id);
                          }}
                        >
                          <span>{isDeleting ? 'Removing…' : 'Remove'}</span>
                          <span className="text-[11px] text-muted-foreground">
                            Files stay on disk
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <p
                      data-testid={`project-root-badge-${project.id}`}
                      title={project.root_path}
                      className="truncate font-mono text-[11px] text-muted-foreground"
                    >
                      {project.root_path}
                    </p>

                    {isUnavailable ? (
                      <FolderUnavailableNote
                        testId={`project-unavailable-${project.id}`}
                        className="block truncate"
                      />
                    ) : (
                      <p className="truncate text-xs text-muted-foreground">
                        {latestSession !== null
                          ? `${latestSession.title} · ${describeSessionStand(latestSession)}`
                          : project.description.trim().length > 0
                            ? project.description
                            : 'No sessions yet'}
                      </p>
                    )}
                    <ProjectIdentityNote projectId={project.id} overview={identity.byProject[project.id]} />
                  </article>
                );
              })}
            </div>
          )}
        </section>

        <section
          data-testid="home-section-starter-templates"
          aria-label="Starter templates"
          className="space-y-3"
        >
          <SectionHeading
            title="Starter templates"
            count={sortedStarterTemplates.length}
            countTestId="home-starter-templates-count"
          />
          <FlowTemplateGallery
            templates={sortedStarterTemplates}
            compact
            pendingTemplateId={pendingTemplateId}
            onUseTemplate={handleUseStarterTemplate}
            updates={definitionUpdates.updates?.flow_templates}
            onInstallUpdate={(tpl, offer): Promise<void> => definitionUpdates.install('flow_template', offer, tpl.name)}
          />
        </section>
      </PageContainer>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select workspace root folder"
        initialPath={rootPath.trim().length > 0 ? rootPath.trim() : undefined}
        requireWritable={true}
        onBrowse={browseHandler}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          setRootPath(selectedPath);
          clearLocalFieldError('root_path');
          if (name.trim().length === 0 && suggestedName.trim().length > 0) {
            setName(suggestedName);
            clearLocalFieldError('name');
          }
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </main>
  );
}
