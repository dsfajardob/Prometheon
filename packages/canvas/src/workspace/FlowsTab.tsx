import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  FlowTemplateId,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecSummary,
  RunId,
  RunProjectFlowRequest,
  RunStatus,
  Session,
  StartRunResponse,
} from '@prometheon/contracts';
import { Spec002ApiError, useDisclaimerStore, useRunTelemetryStore } from '@prometheon/domain';
import type { FlowApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  Icon,
  NativeSelect,
  PageContainer,
  Panel,
  SectionHeading,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { BadgeTone, MessageKey, NativeSelectOption } from '@prometheon/ui';
import { useDashboardRead } from '../dashboard/dashboardLinks';
import { isTopSession } from '../home/SessionsInside';
import { BaseFlowCanvas } from './BaseFlowCanvas';
import { FolderUnavailableNote } from './FolderUnavailableNote';
import { ShellFolderWarning } from '../trust/ExecutionDisclaimerPanel';
import { extractSubmissionError } from './shared';

export interface FlowsTabProps {
  readonly project: Project;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly sessions?: readonly Session[] | undefined;
  readonly agents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly specs: readonly ProjectSpecSummary[];
  readonly loading?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onAssignSlot: (
    flowTemplateId: FlowTemplateId,
    slotKey: string,
    agentId: AgentId | null,
    nextAssignments: Record<string, AgentId>,
  ) => Promise<ProjectFlowView | null | void> | void;
  readonly onRunSingleAgentFlow: (
    req: RunProjectFlowRequest,
    flowTemplateId: FlowTemplateId,
  ) => Promise<StartRunResponse | null | void>;
  readonly onOpenRun?: ((runId: RunId) => void) | undefined;
  readonly onClearErrors?: (() => void) | undefined;
  readonly apiClient?: Pick<FlowApiClient, 'getRun'> | undefined;
}

interface FlowBadgeMeta {
  readonly label: MessageKey;
  readonly tone: BadgeTone;
}

interface LaunchedRunState {
  readonly projectId: ProjectId;
  readonly response: StartRunResponse;
}

/** A published branch; `folderId` names the linked folder whose repository holds it (null: the primary folder). */
interface ResultBranchView {
  readonly branch: string;
  readonly folderId: string | null;
}

function getFlowReadinessBadge(flowView: ProjectFlowView): FlowBadgeMeta {
  if (flowView.ready_to_run) {
    return { label: 'flowsTab.ready', tone: 'success' };
  }
  return { label: 'flowsTab.needsAgents', tone: 'warning' };
}

function countFlowSteps(flowView: ProjectFlowView): number {
  const stepKeys = new Set<string>();
  flowView.template.role_slots.forEach((slot, index) => {
    const trimmed = slot.turn_title?.trim() ?? '';
    stepKeys.add(trimmed.length > 0 ? trimmed : `step-${String(index + 1)}`);
  });
  return Math.max(stepKeys.size, 1);
}

function collectApiErrorMessages(err: unknown): readonly string[] {
  if (err instanceof Spec002ApiError) {
    const messages: string[] = [];
    const trimmedDetail = err.detail.trim();
    if (trimmedDetail.length > 0) {
      messages.push(trimmedDetail);
    }
    for (const fieldErr of err.fields) {
      const msg = fieldErr.message.trim();
      if (msg.length > 0 && !messages.includes(msg)) {
        messages.push(msg);
      }
    }
    return messages.length > 0
      ? messages
      : [translate(getLocale(), 'flowsTab.httpFailed', { status: err.status })];
  }
  const extracted = extractSubmissionError(err);
  const messages: string[] = [extracted.errorMessage];
  for (const fieldMsg of Object.values(extracted.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

function collectPropErrorMessages(
  errorMessage: string | null | undefined,
  fieldErrors: Readonly<Record<string, string>> | undefined,
): readonly string[] {
  const messages: string[] = [];
  if (
    errorMessage !== undefined &&
    errorMessage !== null &&
    errorMessage.trim().length > 0
  ) {
    messages.push(errorMessage.trim());
  }
  if (fieldErrors !== undefined) {
    for (const msg of Object.values(fieldErrors)) {
      const trimmed = msg.trim();
      if (trimmed.length > 0 && !messages.includes(trimmed)) {
        messages.push(trimmed);
      }
    }
  }
  return messages;
}

function resolveDefaultFlowView(
  projectFlows: readonly ProjectFlowView[],
): ProjectFlowView | null {
  return (
    projectFlows.find((item) => item.ready_to_run) ?? projectFlows[0] ?? null
  );
}

export function FlowsTab(props: FlowsTabProps): ReactElement {
  const {
    project,
    projectFlows,
    sessions,
    agents,
    harnesses,
    specs,
    loading = false,
    errorMessage,
    fieldErrors,
    onAssignSlot,
    onRunSingleAgentFlow,
    onOpenRun,
    onClearErrors,
    apiClient,
  } = props;
  const { locale, t } = useI18n();
  const noSpecLabel = t('flowsTab.noSpec');

  const [selectedFlowId, setSelectedFlowId] =
    useState<FlowTemplateId | null>(null);
  const [showOtherFlows, setShowOtherFlows] = useState<boolean>(false);
  const [launchedFlowIds, setLaunchedFlowIds] = useState<ReadonlySet<FlowTemplateId>>(
    () => new Set(),
  );
  const [brief, setBrief] = useState<string>('');
  const [selectedSpecId, setSelectedSpecId] = useState<string>('');
  const [assigningSlot, setAssigningSlot] = useState<boolean>(false);
  const [launching, setLaunching] = useState<boolean>(false);
  const [launchedRunState, setLaunchedRunState] =
    useState<LaunchedRunState | null>(null);
  const [fetchedBranches, setFetchedBranches] = useState<{
    readonly runId: RunId;
    readonly branches: readonly ResultBranchView[];
  } | null>(null);
  const [localErrorMessages, setLocalErrorMessages] = useState<
    readonly string[]
  >([]);
  const telemetryRunId = useRunTelemetryStore((state) => state.activeRunId);
  const telemetryStatus = useRunTelemetryStore((state) => state.runStatus);
  const flowUsageDashboard = useDashboardRead({
    level: 'project',
    project_id: project.id,
    preset: 'last30_days',
    cut: 'flow',
  });

  const flowUsageById = useMemo(() => {
    const map = new Map<string, { sessions: number; runs: number }>();
    for (const s of sessions ?? []) {
      if (
        s.project_id !== project.id ||
        !isTopSession(s) ||
        s.deleted_at_utc_ms != null ||
        s.archived_at_utc_ms != null
      ) {
        continue;
      }
      const fid = s.flow_id?.trim() ?? '';
      if (fid.length === 0) continue;
      const prev = map.get(fid);
      map.set(fid, { sessions: (prev?.sessions ?? 0) + 1, runs: prev?.runs ?? 0 });
    }
    for (const row of flowUsageDashboard?.rows ?? []) {
      const fid = row.key.trim();
      if (fid.length === 0 || (row.runs <= 0 && row.sessions <= 0)) continue;
      const prev = map.get(fid);
      map.set(fid, {
        sessions: Math.max(prev?.sessions ?? 0, row.sessions),
        runs: Math.max(prev?.runs ?? 0, row.runs),
      });
    }
    for (const fid of launchedFlowIds) {
      const prev = map.get(fid);
      map.set(fid, { sessions: prev?.sessions ?? 0, runs: Math.max(prev?.runs ?? 0, 1) });
    }
    return map;
  }, [flowUsageDashboard, launchedFlowIds, project.id, sessions]);

  const { usedFlows, otherFlows } = useMemo(() => {
    const used: ProjectFlowView[] = [];
    const other: ProjectFlowView[] = [];
    for (const item of projectFlows) {
      if (flowUsageById.has(item.template.id)) {
        used.push(item);
      } else {
        other.push(item);
      }
    }
    return { usedFlows: used, otherFlows: other };
  }, [flowUsageById, projectFlows]);

  const activeFlowView = useMemo<ProjectFlowView | null>(() => {
    if (projectFlows.length === 0) {
      return null;
    }
    if (selectedFlowId !== null) {
      const matched = projectFlows.find(
        (item) => item.template.id === selectedFlowId,
      );
      if (matched !== undefined) {
        return matched;
      }
    }
    return usedFlows[0] ?? resolveDefaultFlowView(projectFlows);
  }, [projectFlows, selectedFlowId, usedFlows]);

  const activeSpecs = useMemo<readonly ProjectSpecSummary[]>(
    () => specs.filter((spec) => spec.status !== 'Archived'),
    [specs],
  );

  const effectiveSpecId = useMemo<string>(() => {
    if (selectedSpecId.length === 0) {
      return '';
    }
    return activeSpecs.some((spec) => spec.id === selectedSpecId)
      ? selectedSpecId
      : '';
  }, [activeSpecs, selectedSpecId]);

  const specSelectOptions = useMemo<readonly NativeSelectOption[]>(
    () => [
      { value: '', label: noSpecLabel },
      ...activeSpecs.map((spec) => ({
        value: spec.id,
        label: `${spec.title} (v${String(spec.current_version)} · ${spec.status})`,
      })),
    ],
    [activeSpecs, noSpecLabel],
  );

  const errorBannerMessages = useMemo<readonly string[]>(() => {
    if (localErrorMessages.length > 0) {
      return localErrorMessages;
    }
    return collectPropErrorMessages(errorMessage, fieldErrors);
  }, [localErrorMessages, errorMessage, fieldErrors]);

  const launchedRun =
    launchedRunState !== null && launchedRunState.projectId === project.id
      ? launchedRunState.response
      : null;
  const liveLaunchedStatus: RunStatus | null =
    launchedRun !== null
      ? telemetryRunId === launchedRun.run_id && telemetryStatus !== null
        ? telemetryStatus
        : launchedRun.status
      : null;
  const displayedRun =
    launchedRun !== null && liveLaunchedStatus !== null
      ? { ...launchedRun, status: liveLaunchedStatus }
      : null;
  const displayedRunId: RunId | null = displayedRun?.run_id ?? null;
  const isFinishedRun =
    liveLaunchedStatus === 'Succeeded' ||
    liveLaunchedStatus === 'Failed' ||
    liveLaunchedStatus === 'Cancelled';

  useEffect((): (() => void) | undefined => {
    if (apiClient === undefined || displayedRunId === null || !isFinishedRun) {
      return undefined;
    }
    let cancelled = false;
    void apiClient
      .getRun(displayedRunId)
      .then((details): void => {
        if (!cancelled) {
          setFetchedBranches({
            runId: displayedRunId,
            branches: details.result_branches?.map((b) => ({
              branch: b.branch,
              folderId: b.folder_id ?? null,
            })) ?? [],
          });
        }
      })
      .catch((): void => {});
    return (): void => {
      cancelled = true;
    };
  }, [apiClient, displayedRunId, isFinishedRun]);

  const resultBranches: readonly ResultBranchView[] =
    isFinishedRun &&
    displayedRunId !== null &&
    fetchedBranches?.runId === displayedRunId
      ? fetchedBranches.branches
      : [];

  const handleDismissError = useCallback((): void => {
    setLocalErrorMessages([]);
    onClearErrors?.();
  }, [onClearErrors]);

  const handleSelectFlow = useCallback(
    (flowId: FlowTemplateId): void => {
      setSelectedFlowId(flowId);
      setLocalErrorMessages([]);
      onClearErrors?.();
    },
    [onClearErrors],
  );

  const handleAssignSlot = useCallback(
    (slotKey: string, agentId: AgentId | null): void => {
      if (activeFlowView === null) {
        return;
      }
      const nextAssignments: Record<string, AgentId> = {};
      for (const [key, value] of Object.entries(
        activeFlowView.binding.slot_assignments,
      )) {
        if (key !== slotKey) {
          nextAssignments[key] = value;
        }
      }
      if (agentId !== null && agentId.trim().length > 0) {
        nextAssignments[slotKey] = agentId;
      }

      setLocalErrorMessages([]);
      onClearErrors?.();
      setAssigningSlot(true);

      void (async (): Promise<void> => {
        try {
          await onAssignSlot(
            activeFlowView.template.id,
            slotKey,
            agentId,
            nextAssignments,
          );
        } catch (err: unknown) {
          setLocalErrorMessages(collectApiErrorMessages(err));
        } finally {
          setAssigningSlot(false);
        }
      })();
    },
    [activeFlowView, onAssignSlot, onClearErrors],
  );

  const isProjectUnavailable = project.available === false;
  const boundAgents = useMemo<readonly AgentProfile[]>(() => {
    const bound = new Set(projectFlows.flatMap((f) => Object.values(f.binding.slot_assignments)));
    return agents.filter((a) => bound.has(a.id));
  }, [agents, projectFlows]);

  const canRunSelectedFlow =
    !isProjectUnavailable &&
    activeFlowView !== null &&
    activeFlowView.ready_to_run &&
    !launching &&
    (brief.trim().length > 0 || effectiveSpecId.length > 0);

  async function submitRunFlow(): Promise<void> {
    if (!canRunSelectedFlow || activeFlowView === null) {
      return;
    }
    setLocalErrorMessages([]);
    onClearErrors?.();
    setLaunching(true);

    const request: RunProjectFlowRequest = {
      brief: brief.trim(),
      spec_id: effectiveSpecId.length > 0 ? effectiveSpecId : null,
    };

    try {
      const response = await onRunSingleAgentFlow(
        request,
        activeFlowView.template.id,
      );
      if (response !== null && response !== undefined) {
        setLaunchedFlowIds((prev) => {
          if (prev.has(activeFlowView.template.id)) return prev;
          return new Set([...prev, activeFlowView.template.id]);
        });
        setLaunchedRunState({
          projectId: project.id,
          response,
        });
      }
    } catch (err: unknown) {
      // Refused for the disclaimer: it opens, and the person runs again after accepting.
      if (!useDisclaimerStore.getState().promptIfRequired(err)) setLocalErrorMessages(collectApiErrorMessages(err));
    } finally {
      setLaunching(false);
    }
  }

  function handleRunFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitRunFlow();
  }

  return (
    <section
      data-testid="flows-tab"
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title={t('flowsTab.title')}
            count={usedFlows.length > 0 ? usedFlows.length : projectFlows.length}
            countTestId="flows-count-badge"
          />
          <p className="truncate text-xs text-muted-foreground">
            {`${t('flowsTab.lead')} `}
            <span title={project.root_path} className="font-mono text-2xs">
              {project.root_path}
            </span>
          </p>
        </div>

        <ShellFolderWarning folders={project.linked_folders} agents={boundAgents} testId="flows-shell-warning" />

        <ErrorBanner
          title={t('flowsTab.validationError')}
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="flows-error-banner"
        />

        {loading ? (
          <p
            data-testid="flows-loading"
            className="py-6 text-xs text-muted-foreground"
          >
            {t('flowsTab.loading')}
          </p>
        ) : projectFlows.length === 0 ? (
          <p
            data-testid="flows-empty-state"
            className="text-mid text-muted-foreground"
          >
            {t('flowsTab.empty')}
          </p>
        ) : (
          <>
            {(() => {
              const renderFlowRow = (flowView: ProjectFlowView): ReactElement => {
                const isSelected =
                  activeFlowView !== null &&
                  activeFlowView.template.id === flowView.template.id;
                const badgeMeta = getFlowReadinessBadge(flowView);
                const stepCount = countFlowSteps(flowView);
                const usage = flowUsageById.get(flowView.template.id);

                return (
                  <button
                    key={flowView.template.id}
                    {...part('row', { state: isSelected ? 'selected' : undefined })}
                    type="button"
                    aria-pressed={isSelected}
                    data-testid={`flow-selector-card-${flowView.template.id}`}
                    onClick={(): void => {
                      handleSelectFlow(flowView.template.id);
                    }}
                    className={
                      isSelected
                        ? 'flex w-full cursor-pointer items-center justify-between gap-3 bg-primary/10 px-3.5 py-2.5 text-left text-foreground transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/50'
                        : 'flex w-full cursor-pointer items-center justify-between gap-3 px-3.5 py-2.5 text-left text-card-foreground transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/50'
                    }
                  >
                    <span className="truncate text-mid font-medium">
                      {flowView.template.name}
                    </span>

                    <div className="flex shrink-0 items-center gap-3">
                      {usage !== undefined && (usage.sessions > 0 || usage.runs > 0) ? (
                        <span className="text-2xs tabular-nums text-muted-foreground">
                          {usage.sessions > 0
                            ? t(
                                usage.sessions === 1
                                  ? 'projectsPage.sessionCount.one'
                                  : 'projectsPage.sessionCount.other',
                                { n: formatNumber(usage.sessions, locale) },
                              )
                            : t(
                                usage.runs === 1
                                  ? 'projectsPage.overview.runsCount.one'
                                  : 'projectsPage.overview.runsCount.other',
                                { n: formatNumber(usage.runs, locale) },
                              )}
                        </span>
                      ) : null}
                      <span
                        data-testid={`flow-slots-badge-${flowView.template.id}`}
                        className="text-xs tabular-nums text-muted-foreground"
                      >
                        {t(stepCount === 1 ? 'flowsTab.steps.one' : 'flowsTab.steps.other', { n: stepCount })}
                      </span>
                      <Badge
                        tone={badgeMeta.tone}
                        testId={`flow-readiness-badge-${flowView.template.id}`}
                        className="shrink-0"
                      >
                        {t(badgeMeta.label)}
                      </Badge>
                    </div>
                  </button>
                );
              };

              if (usedFlows.length === 0) {
                return (
                  <div
                    {...part('card')}
                    role="group"
                    aria-label={t('flowsTab.aria')}
                    data-testid="base-flow-selector-grid"
                    className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-card shadow-card"
                  >
                    {projectFlows.map(renderFlowRow)}
                  </div>
                );
              }

              return (
                <div className="space-y-3" data-testid="flows-tab-used-section">
                  <div
                    {...part('card')}
                    role="group"
                    aria-label={t('flowsTab.usedInProject')}
                    data-testid="base-flow-selector-grid"
                    className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-card shadow-card"
                  >
                    {usedFlows.map(renderFlowRow)}
                  </div>
                  {otherFlows.length > 0 ? (
                    <div className="space-y-2">
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        testId="flows-tab-show-all-toggle"
                        aria-expanded={showOtherFlows}
                        onClick={(): void => {
                          setShowOtherFlows((prev) => !prev);
                        }}
                      >
                        <Icon
                          name={showOtherFlows ? 'chevron-down' : 'chevron-right'}
                          className="h-3.5 w-3.5"
                          aria-hidden="true"
                        />
                        <span>
                          {t('flowsTab.otherAvailable', {
                            n: formatNumber(otherFlows.length, locale),
                          })}
                        </span>
                      </Button>
                      {showOtherFlows ? (
                        <div
                          {...part('card')}
                          role="group"
                          aria-label={t('flowsTab.aria')}
                          data-testid="flows-tab-other-grid"
                          className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-card shadow-card"
                        >
                          {otherFlows.map(renderFlowRow)}
                        </div>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              );
            })()}

            {activeFlowView !== null ? (
              <>
                <div className="space-y-3">
                  <SectionHeading
                    title={t('flowsTab.graph', { name: activeFlowView.template.name })}
                    hint={t('flowsTab.graphHint')}
                    actions={
                      assigningSlot ? (
                        <Badge tone="info" testId="flow-assigning-badge">
                          {t('flowsTab.savingSlot')}
                        </Badge>
                      ) : undefined
                    }
                  />

                  <BaseFlowCanvas
                    project={project}
                    flowView={activeFlowView}
                    availableAgents={agents}
                    harnesses={harnesses}
                    disabled={assigningSlot}
                    onAssignSlot={handleAssignSlot}
                  />
                </div>

                <Panel
                  title={t('flowsTab.run', { name: activeFlowView.template.name })}
                  testId="single-agent-run-controls"
                >
                  <form
                    onSubmit={handleRunFormSubmit}
                    noValidate
                    className="space-y-4"
                    data-testid="single-agent-run-form"
                  >
                    <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
                      <div className="flex flex-col gap-1 lg:col-span-7">
                        <label
                          htmlFor="single-agent-brief"
                          className="text-xs font-medium text-foreground"
                        >
                          {t('flowsTab.brief')}
                        </label>
                        <textarea
                          {...part('field')}
                          id="single-agent-brief"
                          name="brief"
                          rows={3}
                          value={brief}
                          disabled={launching}
                          onChange={(
                            event: ChangeEvent<HTMLTextAreaElement>,
                          ): void => {
                            setBrief(event.currentTarget.value);
                          }}
                          placeholder={t('flowsTab.briefPlaceholder')}
                          data-testid="single-agent-brief-input"
                          className="w-full rounded-md border border-input bg-field px-2.5 py-2 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50"
                        />
                      </div>

                      <div className="flex flex-col justify-between gap-3 lg:col-span-5">
                        <NativeSelect
                          id="single-agent-spec-select"
                          label={t('flowsTab.spec')}
                          value={effectiveSpecId}
                          onChange={setSelectedSpecId}
                          options={specSelectOptions}
                          disabled={launching}
                          hint={t('flowsTab.specHint')}
                          testId="single-agent-spec-select"
                        />

                        <div className="flex flex-wrap items-center justify-end gap-2">
                          {isProjectUnavailable ? (
                            <FolderUnavailableNote testId="single-agent-unavailable-hint" />
                          ) : !activeFlowView.ready_to_run ? (
                            <span
                              data-testid="single-agent-not-ready-hint"
                              className="text-2xs text-status-warning"
                            >
                              {t('flowsTab.notReady')}
                            </span>
                          ) : null}

                          <Button
                            type="submit"
                            variant="primary"
                            disabled={!canRunSelectedFlow}
                            testId="run-single-agent-button"
                          >
                            <Icon name="play" className="h-3.5 w-3.5" aria-hidden="true" />
                            <span>
                              {launching
                                ? t('flowsTab.launching')
                                : t('flowsTab.run', { name: activeFlowView.template.name })}
                            </span>
                          </Button>
                        </div>
                      </div>
                    </div>

                    {displayedRun !== null ? (
                      <div
                        role="status"
                        data-testid="single-agent-launched-run"
                        className="flex flex-col gap-2 rounded-md bg-status-success/10 px-3.5 py-2.5 text-xs text-foreground"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-3">
                          <div className="flex flex-wrap items-center gap-2">
                            <Icon name="check-circle-2"
                              className="h-4 w-4 shrink-0 text-status-success"
                              aria-hidden="true"
                            />
                            <span className="font-semibold text-status-success">
                              {t('flowsTab.launched')}
                            </span>
                            <Badge tone="info" testId="launched-run-status">
                              {displayedRun.status}
                            </Badge>
                            <code
                              data-testid="launched-run-id"
                              className="font-mono text-2xs tabular-nums text-muted-foreground"
                            >
                              {displayedRun.run_id}
                            </code>
                          </div>

                          {onOpenRun !== undefined ? (
                            <Button
                              variant="secondary"
                              size="sm"
                              onClick={(): void => {
                                onOpenRun(displayedRun.run_id);
                              }}
                              testId="watch-launched-run-button"
                            >
                              <span>{t('flowsTab.seeInSessions')}</span>
                              <Icon name="external-link"
                                className="h-3 w-3"
                                aria-hidden="true"
                              />
                            </Button>
                          ) : null}
                        </div>

                        {resultBranches.length > 0 ? (
                          <div
                            data-testid="launched-run-result-branches"
                            className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground"
                          >
                            <span>
                              {resultBranches.length === 1
                                ? t('flowsTab.branch.one')
                                : t('flowsTab.branch.other')}
                            </span>
                            {resultBranches.map((b) => (
                              <span
                                key={`${b.folderId ?? ''}\u0000${b.branch}`}
                                className="inline-flex items-center gap-1"
                              >
                                {b.folderId !== null ? (
                                  <span data-testid="launched-run-result-branch-folder">
                                    {project.linked_folders.find((f) => f.id === b.folderId)?.label ?? b.folderId}
                                  </span>
                                ) : null}
                                <code {...part('code')} className="rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground">
                                  {b.branch}
                                </code>
                              </span>
                            ))}
                          </div>
                        ) : null}
                      </div>
                    ) : null}
                  </form>
                </Panel>
              </>
            ) : null}
          </>
        )}
      </PageContainer>
    </section>
  );
}
