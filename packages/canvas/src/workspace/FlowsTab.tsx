import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  DetectedProvider,
  FlowTemplateId,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecSummary,
  RunDetailsResponse,
  RunId,
  RunProjectFlowRequest,
  RunStatus,
  StartRunResponse,
} from '@prometheon/contracts';
import { Spec002ApiError, useRunTelemetryStore } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  NativeSelect,
  PageContainer,
  Panel,
  SectionHeading,
} from '@prometheon/ui';
import type { BadgeTone, NativeSelectOption } from '@prometheon/ui';
import { CheckCircle2, ExternalLink, Play } from 'lucide-react';
import { BaseFlowCanvas } from './BaseFlowCanvas';
import { FolderUnavailableNote } from './FolderUnavailableNote';
import { resolveApiBaseUrl } from '../origin';
import { extractSubmissionError, getPrimaryFolder } from './shared';

export interface FlowsTabProps {
  readonly project: Project;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly agents: readonly AgentProfile[];
  readonly providers: readonly DetectedProvider[];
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
  readonly runDetails?: RunDetailsResponse | null | undefined;
}

interface FlowBadgeMeta {
  readonly label: string;
  readonly tone: BadgeTone;
}

interface LaunchedRunState {
  readonly projectId: ProjectId;
  readonly response: StartRunResponse;
}

function parseResultBranchNames(payload: unknown): readonly string[] {
  const raw =
    typeof payload === 'object' && payload !== null
      ? Reflect.get(payload, 'result_branches')
      : null;
  return Array.isArray(raw)
    ? raw.flatMap((entry: unknown) => {
        const b =
          typeof entry === 'object' && entry !== null
            ? Reflect.get(entry, 'branch')
            : null;
        return typeof b === 'string' && b.length > 0 ? [b] : [];
      })
    : [];
}

function getFlowReadinessBadge(flowView: ProjectFlowView): FlowBadgeMeta {
  if (flowView.ready_to_run) {
    return { label: 'Ready', tone: 'success' };
  }
  return { label: 'Needs Agents', tone: 'warning' };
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
      : [`Request failed with HTTP ${String(err.status)}.`];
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
    agents,
    providers,
    specs,
    loading = false,
    errorMessage,
    fieldErrors,
    onAssignSlot,
    onRunSingleAgentFlow,
    onOpenRun,
    onClearErrors,
    runDetails,
  } = props;

  const [selectedFlowId, setSelectedFlowId] =
    useState<FlowTemplateId | null>(null);
  const [brief, setBrief] = useState<string>('');
  const [selectedSpecId, setSelectedSpecId] = useState<string>('');
  const [assigningSlot, setAssigningSlot] = useState<boolean>(false);
  const [launching, setLaunching] = useState<boolean>(false);
  const [launchedRunState, setLaunchedRunState] =
    useState<LaunchedRunState | null>(null);
  const [fetchedBranches, setFetchedBranches] = useState<{
    readonly runId: RunId;
    readonly names: readonly string[];
  } | null>(null);
  const [localErrorMessages, setLocalErrorMessages] = useState<
    readonly string[]
  >([]);
  const telemetryRunId = useRunTelemetryStore((state) => state.activeRunId);
  const telemetryStatus = useRunTelemetryStore((state) => state.runStatus);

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
    return resolveDefaultFlowView(projectFlows);
  }, [projectFlows, selectedFlowId]);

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
      { value: '', label: 'None — use brief only' },
      ...activeSpecs.map((spec) => ({
        value: spec.id,
        label: `${spec.title} (v${String(spec.current_version)} · ${spec.status})`,
      })),
    ],
    [activeSpecs],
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
  const primaryFolder = getPrimaryFolder(project);
  const isGitWorkspace =
    primaryFolder?.git_branch !== undefined &&
    primaryFolder.git_branch !== null &&
    primaryFolder.git_branch.trim().length > 0;
  const matchedRunDetails =
    runDetails !== undefined &&
    runDetails !== null &&
    (launchedRun === null || runDetails.summary.run_id === launchedRun.run_id)
      ? runDetails
      : null;
  const liveLaunchedStatus: RunStatus | null =
    launchedRun !== null
      ? telemetryRunId === launchedRun.run_id && telemetryStatus !== null
        ? telemetryStatus
        : launchedRun.status
      : null;
  const displayedRun =
    matchedRunDetails !== null
      ? matchedRunDetails.summary
      : launchedRun !== null && liveLaunchedStatus !== null
        ? { ...launchedRun, status: liveLaunchedStatus }
        : null;
  const displayedRunId: RunId | null = displayedRun?.run_id ?? null;
  const isFinishedRun =
    displayedRun !== null &&
    (displayedRun.status === 'Succeeded' ||
      displayedRun.status === 'Failed' ||
      displayedRun.status === 'Cancelled');

  useEffect((): (() => void) | undefined => {
    if (
      runDetails !== undefined ||
      displayedRunId === null ||
      !isFinishedRun ||
      typeof fetch !== 'function'
    ) {
      return undefined;
    }
    const controller = new AbortController();
    void fetch(
      `${resolveApiBaseUrl()}/api/runs/${encodeURIComponent(displayedRunId)}`,
      { method: 'GET', signal: controller.signal },
    )
      .then(async (res) => {
        if (res.ok) {
          const parsed: unknown = await res.json();
          if (!controller.signal.aborted) {
            setFetchedBranches({
              runId: displayedRunId,
              names: parseResultBranchNames(parsed),
            });
          }
        }
      })
      .catch((): void => {});
    return (): void => {
      controller.abort();
    };
  }, [displayedRunId, isFinishedRun, runDetails]);

  const resultBranchNames: readonly string[] =
    !isFinishedRun || displayedRunId === null
      ? []
      : matchedRunDetails !== null
        ? (matchedRunDetails.result_branches?.map((b) => b.branch) ?? [])
        : fetchedBranches?.runId === displayedRunId
          ? fetchedBranches.names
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
        setLaunchedRunState({
          projectId: project.id,
          response,
        });
      }
    } catch (err: unknown) {
      setLocalErrorMessages(collectApiErrorMessages(err));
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background text-foreground"
    >
      <PageContainer width="wide" className="gap-6">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title="Project flows"
            count={projectFlows.length}
            countTestId="flows-count-badge"
          />
          <p className="truncate text-xs text-muted-foreground">
            {isGitWorkspace ? (
              'Bind saved agents on each flow. Results are published as a branch of this repository; your working folder is not changed.'
            ) : (
              <>
                {'Bind saved agents on each flow. Deliverables land in '}
                <span title={project.root_path} className="font-mono text-[11px]">
                  {project.root_path}
                </span>
              </>
            )}
          </p>
        </div>

        <ErrorBanner
          title="Flow Validation Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="flows-error-banner"
        />

        {loading ? (
          <p
            data-testid="flows-loading"
            className="py-6 text-xs text-muted-foreground"
          >
            Loading flows for this workspace...
          </p>
        ) : projectFlows.length === 0 ? (
          <p
            data-testid="flows-empty-state"
            className="text-[13px] text-muted-foreground"
          >
            No flow definitions found.
          </p>
        ) : (
          <>
            <div
              role="group"
              aria-label="Project Flow Definitions"
              data-testid="base-flow-selector-grid"
              className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-card shadow-card"
            >
              {projectFlows.map((flowView) => {
                const isSelected =
                  activeFlowView !== null &&
                  activeFlowView.template.id === flowView.template.id;
                const badgeMeta = getFlowReadinessBadge(flowView);
                const stepCount = countFlowSteps(flowView);

                return (
                  <button
                    key={flowView.template.id}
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
                    <span className="truncate text-[13px] font-medium">
                      {flowView.template.name}
                    </span>

                    <div className="flex shrink-0 items-center gap-3">
                      <span
                        data-testid={`flow-slots-badge-${flowView.template.id}`}
                        className="text-xs tabular-nums text-muted-foreground"
                      >
                        {`${String(stepCount)} step${stepCount === 1 ? '' : 's'}`}
                      </span>
                      <Badge
                        tone={badgeMeta.tone}
                        testId={`flow-readiness-badge-${flowView.template.id}`}
                        className="shrink-0"
                      >
                        {badgeMeta.label}
                      </Badge>
                    </div>
                  </button>
                );
              })}
            </div>

            {activeFlowView !== null ? (
              <>
                <div className="space-y-3">
                  <SectionHeading
                    title={`${activeFlowView.template.name} graph`}
                    hint="Read-only. Pick an agent on any role node to bind or swap it."
                    actions={
                      assigningSlot ? (
                        <Badge tone="info" testId="flow-assigning-badge">
                          Saving slot binding...
                        </Badge>
                      ) : undefined
                    }
                  />

                  <BaseFlowCanvas
                    project={project}
                    flowView={activeFlowView}
                    availableAgents={agents}
                    providers={providers}
                    disabled={assigningSlot}
                    onAssignSlot={handleAssignSlot}
                  />
                </div>

                <Panel
                  title={`Run ${activeFlowView.template.name}`}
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
                          Task brief
                        </label>
                        <textarea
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
                          placeholder="Describe the deliverable or code change to execute in this project folder..."
                          data-testid="single-agent-brief-input"
                          className="w-full rounded-md border border-input bg-field px-2.5 py-2 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50"
                        />
                      </div>

                      <div className="flex flex-col justify-between gap-3 lg:col-span-5">
                        <NativeSelect
                          id="single-agent-spec-select"
                          label="Attach active spec (optional)"
                          value={effectiveSpecId}
                          onChange={setSelectedSpecId}
                          options={specSelectOptions}
                          disabled={launching}
                          hint="Archived specs are excluded and cannot be launched."
                          testId="single-agent-spec-select"
                        />

                        <div className="flex flex-wrap items-center justify-end gap-2">
                          {isProjectUnavailable ? (
                            <FolderUnavailableNote testId="single-agent-unavailable-hint" />
                          ) : !activeFlowView.ready_to_run ? (
                            <span
                              data-testid="single-agent-not-ready-hint"
                              className="text-[11px] text-status-warning"
                            >
                              Assign ready agents to all required slots above to
                              run.
                            </span>
                          ) : null}

                          <Button
                            type="submit"
                            variant="primary"
                            disabled={!canRunSelectedFlow}
                            testId="run-single-agent-button"
                          >
                            <Play className="h-3.5 w-3.5" aria-hidden="true" />
                            <span>
                              {launching
                                ? 'Launching Flow...'
                                : `Run ${activeFlowView.template.name}`}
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
                            <CheckCircle2
                              className="h-4 w-4 shrink-0 text-status-success"
                              aria-hidden="true"
                            />
                            <span className="font-semibold text-status-success">
                              Run launched
                            </span>
                            <Badge tone="info" testId="launched-run-status">
                              {displayedRun.status}
                            </Badge>
                            <code
                              data-testid="launched-run-id"
                              className="font-mono text-[11px] tabular-nums text-muted-foreground"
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
                              <span>Watch Telemetry</span>
                              <ExternalLink
                                className="h-3 w-3"
                                aria-hidden="true"
                              />
                            </Button>
                          ) : null}
                        </div>

                        {resultBranchNames.length > 0 ? (
                          <div
                            data-testid="launched-run-result-branches"
                            className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground"
                          >
                            <span>
                              {resultBranchNames.length === 1
                                ? 'Result branch:'
                                : 'Result branches:'}
                            </span>
                            {resultBranchNames.map((branch) => (
                              <code
                                key={branch}
                                className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] text-foreground"
                              >
                                {branch}
                              </code>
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
