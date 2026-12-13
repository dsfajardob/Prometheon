import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentProfile,
  AttentionItem,
  AttentionKind,
  BrowseDirectoryResponse,
  CreateProjectRequest,
  Project,
  ProjectId,
  Session,
  SessionId,
  SessionStatus,
  SessionTurn,
  SessionViewTab,
  TurnStatus,
} from '@prometheon/contracts';
import {
  computeAttentionItems,
  computeContinueSessions,
  computeLast30DaysOverview,
  describeSessionStand,
} from '@prometheon/domain';
import type { AttentionResolutionDecision } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
} from '@prometheon/ui';
import {
  AlertCircle,
  ArrowRight,
  Clock,
  Folder,
  FolderOpen,
  FolderPlus,
  GitBranch,
  HardDrive,
  Play,
  Plus,
  Sparkles,
  Trash2,
} from 'lucide-react';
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
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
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
      return { decision: 'unblock', label: 'Unblock' };
    case 'QuotaWarning':
      return null;
    default:
      return kind satisfies never;
  }
}

function getAttentionDotClass(kind: AttentionKind): string {
  switch (kind) {
    case 'HumanReviewGate':
    case 'TurnWaitingForYou':
      return 'bg-amber-400';
    case 'AgentQuestion':
      return 'bg-sky-400';
    case 'BlockedCard':
    case 'FailedTurn':
    case 'QuotaWarning':
      return 'bg-rose-400';
    default:
      return kind satisfies never;
  }
}

function getSessionStatusLightClass(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
      return 'bg-amber-400';
    case 'Running':
      return 'bg-emerald-400 animate-pulse';
    case 'Failed':
      return 'bg-rose-400';
    case 'Paused':
      return 'bg-zinc-400';
    case 'Completed':
      return 'bg-emerald-500';
    default:
      return status satisfies never;
  }
}

function getTurnDotClass(
  turn: SessionTurn,
  isCurrent: boolean,
): string {
  if (isCurrent) {
    return 'h-2.5 w-2.5 rounded-full bg-zinc-100 ring-2 ring-zinc-300/60';
  }
  const status: TurnStatus = turn.status;
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'h-2 w-2 rounded-full bg-emerald-500';
    case 'Running':
    case 'WaitingForYou':
      return 'h-2.5 w-2.5 rounded-full bg-zinc-100 ring-2 ring-zinc-300/60';
    case 'Failed':
      return 'h-2 w-2 rounded-full bg-rose-500';
    case 'Pending':
      return 'h-2 w-2 rounded-full bg-zinc-700';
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
    onCreateDirectory,
  } = props;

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

  const attentionItems = useMemo<readonly AttentionItem[]>(
    () => computeAttentionItems(sessions, agents),
    [sessions, agents],
  );

  const continueSessions = useMemo<readonly Session[]>(
    () => computeContinueSessions(sessions),
    [sessions],
  );

  const displayedSessions = useMemo<readonly Session[]>(() => {
    if (continueSessions.length > 0) {
      return continueSessions;
    }
    return [...sessions]
      .sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms)
      .slice(0, 3);
  }, [continueSessions, sessions]);

  const overview = useMemo(
    () => computeLast30DaysOverview(sessions),
    [sessions],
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-[#0b0b0d] px-8 py-7 text-zinc-100"
    >
      <div className="mx-auto max-w-5xl space-y-8">
        {/* Top Header */}
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-zinc-800/80 pb-6">
          <div className="space-y-1.5">
            <h1 className="text-2xl font-semibold tracking-tight text-zinc-100">
              Home
            </h1>
            <p className="text-sm text-zinc-400">
              Human decisions, active sessions, 30-day pulse, and project
              workspaces.
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              variant="secondary"
              size="md"
              onClick={(): void => {
                setShowNewProjectForm((prev) => !prev);
              }}
              testId="home-open-project-button"
            >
              <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
              <span>+ Open project</span>
            </Button>

            <Button
              variant="primary"
              size="md"
              onClick={(): void => {
                onOpenNewSession?.();
              }}
              testId="home-new-session-button"
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>+ New session</span>
            </Button>
          </div>
        </header>

        {/* 1. Needs you */}
        <section
          data-testid="home-section-needs-you"
          aria-labelledby="home-needs-you-heading"
          className="space-y-3"
        >
          <div className="flex items-center gap-2.5">
            <h2
              id="home-needs-you-heading"
              className="text-sm font-semibold tracking-tight text-zinc-100"
            >
              Needs you
            </h2>
            <Badge
              tone={attentionItems.length > 0 ? 'warning' : 'neutral'}
              testId="home-needs-you-count"
            >
              {String(attentionItems.length)}
            </Badge>
          </div>

          {attentionItems.length === 0 ? (
            <div
              data-testid="home-needs-you-empty"
              className="rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3.5 text-xs text-zinc-400"
            >
              Nothing waiting on you right now.
            </div>
          ) : (
            <div className="space-y-2">
              {attentionItems.map((item) => {
                const resolution = getAttentionDecision(item.kind);
                const isResolving = resolvingAttentionId === item.id;
                const hasSessionTarget = item.session_id.trim().length > 0;

                return (
                  <div
                    key={item.id}
                    data-testid={`attention-item-${item.id}`}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3 transition-colors hover:border-zinc-700"
                  >
                    <div className="flex min-w-0 flex-1 items-start gap-3">
                      <span
                        aria-hidden="true"
                        className={`mt-1.5 h-2 w-2 shrink-0 rounded-full ${getAttentionDotClass(item.kind)}`}
                      />
                      <div className="min-w-0 space-y-1.5">
                        <p className="text-sm font-medium text-zinc-100">
                          {item.sentence}
                        </p>
                        <div className="flex flex-wrap items-center gap-2 text-[11px] text-zinc-400">
                          <Badge tone="neutral">{item.project_name}</Badge>
                          <span className="truncate rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 text-zinc-300">
                            {item.session_title}
                          </span>
                          <span className="inline-flex items-center gap-1 text-zinc-500">
                            <Clock className="h-3 w-3" aria-hidden="true" />
                            <span>
                              {formatRelativeTime(item.waiting_since_utc_ms)}
                            </span>
                          </span>
                        </div>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-2">
                      {resolution !== null && onResolveAttention !== undefined ? (
                        <Button
                          variant="primary"
                          size="sm"
                          disabled={isResolving}
                          testId={`attention-resolve-${item.id}`}
                          onClick={(): void => {
                            void handleResolveClick(item, resolution.decision);
                          }}
                        >
                          <span>
                            {isResolving ? 'Working...' : resolution.label}
                          </span>
                        </Button>
                      ) : null}

                      {hasSessionTarget ? (
                        <Button
                          variant="secondary"
                          size="sm"
                          testId={`attention-open-session-${item.id}`}
                          onClick={(): void => {
                            onOpenSession(
                              item.session_id,
                              item.turn_id !== null && item.turn_id !== undefined
                                ? 'turn'
                                : 'board',
                            );
                          }}
                        >
                          <span>Open session</span>
                        </Button>
                      ) : null}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* 2. Continue */}
        <section
          data-testid="home-section-continue"
          aria-labelledby="home-continue-heading"
          className="space-y-3"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2.5">
              <h2
                id="home-continue-heading"
                className="text-sm font-semibold tracking-tight text-zinc-100"
              >
                Continue
              </h2>
              <Badge tone="neutral">{String(displayedSessions.length)}</Badge>
            </div>
          </div>

          {displayedSessions.length === 0 ? (
            <div
              data-testid="home-continue-empty"
              className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-4 text-xs text-zinc-400"
            >
              <span>
                No active sessions yet. Start a new session to orchestrate a
                team or single agent.
              </span>
              {onOpenNewSession !== undefined ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={onOpenNewSession}
                >
                  <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>Start session</span>
                </Button>
              ) : null}
            </div>
          ) : (
            <div className="space-y-2.5">
              {displayedSessions.map((session) => {
                const totalCards = session.cards.length;
                const doneCards = session.cards.filter(
                  (card) => card.column === 'Done',
                ).length;
                const totalTurns = session.turns.length;
                const doneTurns = session.turns.filter(
                  (turn) => turn.status === 'Done' || turn.status === 'Skipped',
                ).length;
                const progressLabel =
                  totalCards > 0
                    ? `${String(doneCards)}/${String(totalCards)} cards`
                    : `${String(doneTurns)}/${String(totalTurns)} turns`;
                const standSummary = describeSessionStand(session);

                return (
                  <div
                    key={session.id}
                    data-testid={`home-continue-card-${session.id}`}
                    className="flex flex-col gap-3 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3.5 transition-colors hover:border-zinc-700 lg:flex-row lg:items-center lg:justify-between"
                  >
                    <div className="min-w-0 flex-1 space-y-2">
                      <div className="flex flex-wrap items-center gap-2.5">
                        <span
                          aria-hidden="true"
                          className={`h-2 w-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`}
                        />
                        <button
                          type="button"
                          onClick={(): void => {
                            onOpenSession(session.id);
                          }}
                          className="min-w-0 truncate text-left text-sm font-semibold text-zinc-100 hover:text-white"
                        >
                          {session.title}
                        </button>
                        <Badge tone="neutral">{session.project_name}</Badge>
                        {session.current_round > 0 ? (
                          <span className="rounded-full border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 font-mono text-[10px] text-zinc-300">
                            {`Round ${String(session.current_round)}`}
                          </span>
                        ) : null}
                        <span className="font-mono text-[11px] tabular-nums text-zinc-400">
                          {progressLabel}
                        </span>
                      </div>

                      <div className="flex flex-wrap items-center gap-3">
                        {/* Clickable personalized turn dot strip */}
                        {session.turns.length > 0 ? (
                          <div
                            role="group"
                            aria-label={`Turns for ${session.title}`}
                            className="flex items-center gap-1.5 rounded-lg border border-zinc-800/80 bg-[#0b0b0d] px-2.5 py-1"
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
                                  className="inline-flex cursor-pointer items-center justify-center p-0.5 transition-transform hover:scale-125"
                                >
                                  <span
                                    className={getTurnDotClass(turn, isCurrent)}
                                  />
                                </button>
                              );
                            })}
                          </div>
                        ) : null}

                        <p className="min-w-0 flex-1 truncate text-xs text-zinc-400">
                          {standSummary}
                        </p>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-2">
                      <Button
                        variant="secondary"
                        size="sm"
                        testId={`home-continue-session-${session.id}`}
                        onClick={(): void => {
                          onOpenSession(session.id);
                        }}
                      >
                        <Play className="h-3 w-3" aria-hidden="true" />
                        <span>Continue</span>
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* 3. The last 30 days */}
        <section
          data-testid="home-section-last-30-days"
          aria-labelledby="home-last-30-days-heading"
          className="space-y-3"
        >
          <div className="flex items-center justify-between gap-2">
            <h2
              id="home-last-30-days-heading"
              className="text-sm font-semibold tracking-tight text-zinc-100"
            >
              The last 30 days
            </h2>
            <span className="text-[11px] text-zinc-500">
              Rolling 30-day workspace activity
            </span>
          </div>

          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5">
              <p className="text-[11px] font-medium text-zinc-400">Sessions</p>
              <p className="mt-1 font-mono text-lg font-semibold tabular-nums text-zinc-100">
                {`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
              </p>
              <p className="mt-0.5 text-[11px] text-zinc-500">
                {`${String(overview.activeSessions)} active`}
              </p>
            </div>

            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5">
              <p className="text-[11px] font-medium text-zinc-400">
                Turns executed
              </p>
              <p className="mt-1 font-mono text-lg font-semibold tabular-nums text-zinc-100">
                {String(overview.turnsCompleted)}
              </p>
              <p className="mt-0.5 text-[11px] text-zinc-500">
                Completed turns
              </p>
            </div>

            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5">
              <p className="text-[11px] font-medium text-zinc-400">
                Cards delivered
              </p>
              <p className="mt-1 font-mono text-lg font-semibold tabular-nums text-zinc-100">
                {`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
              </p>
              <p className="mt-0.5 text-[11px] text-zinc-500">Board progress</p>
            </div>

            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5">
              <p className="text-[11px] font-medium text-zinc-400">Tokens</p>
              <p className="mt-1 font-mono text-lg font-semibold tabular-nums text-zinc-100">
                {formatCompactTokens(
                  overview.totalInputTokens + overview.totalOutputTokens,
                )}
              </p>
              <p className="mt-0.5 font-mono text-[11px] text-zinc-500">
                {`${formatCompactTokens(overview.totalInputTokens)} in · ${formatCompactTokens(overview.totalOutputTokens)} out`}
              </p>
            </div>

            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3.5">
              <p className="text-[11px] font-medium text-zinc-400">Cost</p>
              <p className="mt-1 font-mono text-lg font-semibold tabular-nums text-zinc-100">
                {`$${overview.billedUsd.toFixed(2)} CLI`}
              </p>
              <p className="mt-0.5 font-mono text-[11px] text-zinc-500">
                {`$${overview.apiEquivalentUsd.toFixed(2)} API-eq`}
              </p>
            </div>
          </div>

          {/* 30-day sparkline + What happened feed */}
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-5">
            <div className="flex flex-col justify-between rounded-xl border border-zinc-800/90 bg-[#121215] p-4 lg:col-span-2">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-zinc-300">
                  Daily activity
                </span>
                <span className="font-mono text-[11px] text-zinc-500">
                  30 days
                </span>
              </div>

              <div
                aria-label="30-day daily activity sparkline"
                className="mt-4 flex h-16 items-end gap-1"
              >
                {overview.dailyBuckets.map((bucket) => {
                  const score =
                    bucket.totalTokens > 0
                      ? bucket.totalTokens
                      : bucket.turnsCompleted * 1000;
                  const heightPercent =
                    score === 0
                      ? 8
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
                          ? 'flex-1 rounded-xs bg-zinc-200 transition-colors hover:bg-white'
                          : 'flex-1 rounded-xs bg-zinc-800/90'
                      }
                    />
                  );
                })}
              </div>
            </div>

            <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4 lg:col-span-3">
              <p className="mb-2.5 text-xs font-medium text-zinc-300">
                What happened
              </p>
              {overview.recentActivity.length === 0 ? (
                <p className="text-xs text-zinc-500">
                  No turn activity recorded in the last 30 days.
                </p>
              ) : (
                <ul className="space-y-1.5">
                  {overview.recentActivity.slice(0, 5).map((entry) => (
                    <li
                      key={entry.id}
                      className="flex items-center justify-between gap-3 text-xs"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-zinc-500" />
                        <span className="truncate text-zinc-200">
                          {entry.text}
                        </span>
                      </div>
                      <button
                        type="button"
                        onClick={(): void => {
                          onOpenSession(entry.sessionId);
                        }}
                        className="shrink-0 truncate text-[11px] text-zinc-400 hover:text-zinc-100"
                      >
                        {entry.sessionTitle}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
        </section>

        {/* 4. Projects */}
        <section
          data-testid="home-section-projects"
          aria-labelledby="home-projects-heading"
          className="space-y-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2.5">
              <h2
                id="home-projects-heading"
                className="text-sm font-semibold tracking-tight text-zinc-100"
              >
                Projects
              </h2>
              <Badge tone="neutral" testId="project-count-badge">
                {String(sortedProjects.length)}
              </Badge>
            </div>

            <Button
              variant="secondary"
              size="sm"
              testId="toggle-new-project-form"
              onClick={(): void => {
                setShowNewProjectForm((prev) => !prev);
              }}
            >
              <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{isCreateFormVisible ? 'Hide form' : '+ New project'}</span>
            </Button>
          </div>

          {resolvedErrorMessage !== null ? (
            <ErrorBanner
              title="Project Workspace Error"
              messages={[resolvedErrorMessage]}
              onDismiss={handleDismissError}
              testId="project-home-error-banner"
            />
          ) : null}

          {isCreateFormVisible ? (
            <div
              data-testid="new-project-form-panel"
              className="rounded-xl border border-zinc-800 bg-[#121215] p-5"
            >
              <div className="mb-4 flex items-center justify-between gap-2 border-b border-zinc-800/80 pb-3">
                <div>
                  <h3 className="text-sm font-semibold text-zinc-100">
                    Open Folder / New Project
                  </h3>
                  <p className="text-xs text-zinc-400">
                    Orchestrator metadata stays in FLOW_DATA_DIR — your folder
                    remains clean.
                  </p>
                </div>
              </div>

              <form
                onSubmit={handleProjectFormSubmit}
                noValidate
                className="space-y-4"
                data-testid="new-project-form"
              >
                <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="home-new-project-name"
                      className="flex items-center gap-1 text-xs font-medium text-zinc-200"
                    >
                      <span>Project Name</span>
                      <span aria-hidden="true" className="text-rose-400">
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

                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="home-new-project-root-path"
                      className="flex items-center gap-1 text-xs font-medium text-zinc-200"
                    >
                      <span>Workspace Root Folder</span>
                      <span aria-hidden="true" className="text-rose-400">
                        *
                      </span>
                    </label>
                    <div className="flex items-center gap-2">
                      <input
                        id="home-new-project-root-path"
                        name="root_path"
                        type="text"
                        required
                        value={rootPath}
                        disabled={submittingProject}
                        onChange={(
                          event: ChangeEvent<HTMLInputElement>,
                        ): void => {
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
                      <Button
                        type="button"
                        variant="secondary"
                        size="md"
                        disabled={submittingProject}
                        testId="browse-root-folder-button"
                        onClick={(): void => {
                          setIsFolderPickerOpen(true);
                        }}
                        className="shrink-0"
                      >
                        Browse...
                      </Button>
                    </div>
                    <p
                      id="home-new-project-root-path-hint"
                      className="text-[11px] leading-4 text-zinc-400"
                    >
                      Existing writable local folder (Git or non-Git).
                    </p>
                    <FieldErrorText
                      id="new-project-root-path-error"
                      message={rootPathError}
                      testId="new-project-root-path-error"
                    />
                  </div>

                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="home-new-project-description"
                      className="text-xs font-medium text-zinc-200"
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
                            'aria-describedby':
                              'new-project-description-error',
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

                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="home-new-project-subdir"
                      className="text-xs font-medium text-zinc-200"
                    >
                      Asset Output Subfolder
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

                <div className="flex items-center justify-end gap-2 pt-1">
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={(): void => {
                      setShowNewProjectForm(false);
                    }}
                  >
                    Cancel
                  </Button>
                  <Button
                    type="submit"
                    variant="primary"
                    size="sm"
                    disabled={submittingProject}
                    testId="create-project-submit"
                  >
                    <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>
                      {submittingProject
                        ? 'Creating Project...'
                        : 'Create Project'}
                    </span>
                  </Button>
                </div>
              </form>
            </div>
          ) : null}

          {loadingProjects ? (
            <p
              data-testid="projects-loading"
              className="py-4 text-xs text-zinc-400"
            >
              Loading saved project workspaces...
            </p>
          ) : sortedProjects.length === 0 ? (
            <div
              data-testid="projects-empty-state"
              className="flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed border-zinc-800 bg-[#121215]/70 p-8 text-center"
            >
              <AlertCircle
                className="h-5 w-5 text-zinc-500"
                aria-hidden="true"
              />
              <div className="space-y-1">
                <p className="text-sm font-medium text-zinc-200">
                  No project workspaces yet
                </p>
                <p className="text-xs text-zinc-400">
                  Browse a local folder to bind your first workspace.
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                testId="empty-browse-project-button"
                onClick={(): void => {
                  setShowNewProjectForm(true);
                  setIsFolderPickerOpen(true);
                }}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Browse folder to create project</span>
              </Button>
            </div>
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
                const latestSession = findLatestSessionForProject(
                  project,
                  sessions,
                );

                return (
                  <article
                    key={project.id}
                    data-testid={`project-card-${project.id}`}
                    className={
                      isActive
                        ? 'flex flex-col justify-between gap-3 rounded-xl border border-zinc-600 bg-[#121215] p-4 transition-colors'
                        : 'flex flex-col justify-between gap-3 rounded-xl border border-zinc-800/90 bg-[#121215] p-4 transition-colors hover:border-zinc-700'
                    }
                  >
                    <div className="space-y-2.5">
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          <Folder
                            className="h-4 w-4 shrink-0 text-zinc-400"
                            aria-hidden="true"
                          />
                          <h3 className="truncate text-sm font-semibold text-zinc-100">
                            {project.name}
                          </h3>
                        </div>

                        {hasGitBranch ? (
                          <Badge
                            tone="info"
                            testId={`project-git-badge-${project.id}`}
                          >
                            <GitBranch
                              className="h-3 w-3 shrink-0"
                              aria-hidden="true"
                            />
                            <span>{gitBranch}</span>
                          </Badge>
                        ) : (
                          <Badge
                            tone="neutral"
                            testId={`project-git-badge-${project.id}`}
                          >
                            <HardDrive
                              className="h-3 w-3 shrink-0"
                              aria-hidden="true"
                            />
                            <span>Non-Git</span>
                          </Badge>
                        )}
                      </div>

                      <div
                        data-testid={`project-root-badge-${project.id}`}
                        title={project.root_path}
                        className="truncate rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 py-1 font-mono text-[11px] text-zinc-300"
                      >
                        {project.root_path}
                      </div>

                      <p className="truncate text-xs text-zinc-400">
                        {latestSession !== null
                          ? `${latestSession.title} · ${describeSessionStand(latestSession)}`
                          : project.description.trim().length > 0
                            ? project.description
                            : 'No sessions yet'}
                      </p>
                    </div>

                    <div className="flex items-center justify-between gap-2 border-t border-zinc-800/80 pt-3">
                      <Button
                        variant="secondary"
                        size="sm"
                        testId={`open-project-${project.id}`}
                        onClick={(): void => {
                          void onOpenProject(project.id);
                        }}
                      >
                        <span>Open project</span>
                        <ArrowRight
                          className="h-3.5 w-3.5"
                          aria-hidden="true"
                        />
                      </Button>

                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={isDeleting}
                        testId={`remove-project-${project.id}`}
                        title="Removes only Prometheon metadata — files on disk are never deleted"
                        onClick={(): void => {
                          void runDeleteProject(project.id);
                        }}
                        className="text-zinc-400 hover:text-rose-300"
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>{isDeleting ? 'Removing...' : 'Remove'}</span>
                      </Button>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </section>
      </div>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Workspace Root Folder"
        initialPath={rootPath.trim().length > 0 ? rootPath.trim() : undefined}
        requireWritable={true}
        onBrowse={browseHandler}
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
