import { useCallback, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import { FLOW_TEMPLATE_SINGLE_AGENT } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  DetectedProvider,
  FlowTemplateId,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecSummary,
  RunId,
  RunSingleAgentFlowRequest,
  StartRunResponse,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  NativeSelect,
  Panel,
} from '@prometheon/ui';
import type { BadgeTone, NativeSelectOption } from '@prometheon/ui';
import {
  CheckCircle2,
  ExternalLink,
  GitBranch,
  Play,
  Sparkles,
  Users,
  Workflow,
} from 'lucide-react';
import { BaseFlowCanvas } from './BaseFlowCanvas';
import { extractSubmissionError } from './shared';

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
    req: RunSingleAgentFlowRequest,
  ) => Promise<StartRunResponse | null | void>;
  readonly onOpenRun?: ((runId: RunId) => void) | undefined;
  readonly onClearErrors?: (() => void) | undefined;
}

interface FlowBadgeMeta {
  readonly label: string;
  readonly tone: BadgeTone;
}

interface LaunchedRunState {
  readonly projectId: ProjectId;
  readonly response: StartRunResponse;
}

const SPEC_003_PREVIEW_NOTICE: string =
  'Multi-turn team execution arrives in SPEC-003';

function getFlowReadinessBadge(flowView: ProjectFlowView): FlowBadgeMeta {
  if (!flowView.template.runnable_in_current_tier) {
    return { label: 'SPEC-003 Preview', tone: 'accent' };
  }
  if (flowView.ready_to_run) {
    return { label: 'Ready', tone: 'success' };
  }
  return { label: 'Needs Agents', tone: 'warning' };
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

function resolveDefaultFlowId(
  projectFlows: readonly ProjectFlowView[],
): FlowTemplateId | null {
  const singleAgent = projectFlows.find(
    (item) => item.template.id === FLOW_TEMPLATE_SINGLE_AGENT,
  );
  if (singleAgent !== undefined) {
    return singleAgent.template.id;
  }
  const first = projectFlows[0];
  return first !== undefined ? first.template.id : null;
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
  } = props;

  const [selectedFlowId, setSelectedFlowId] = useState<FlowTemplateId | null>(
    () => resolveDefaultFlowId(projectFlows),
  );
  const [brief, setBrief] = useState<string>('');
  const [selectedSpecId, setSelectedSpecId] = useState<string>('');
  const [assigningSlot, setAssigningSlot] = useState<boolean>(false);
  const [launching, setLaunching] = useState<boolean>(false);
  const [launchedRunState, setLaunchedRunState] =
    useState<LaunchedRunState | null>(null);
  const [localErrorMessages, setLocalErrorMessages] = useState<
    readonly string[]
  >([]);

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
    const defaultId = resolveDefaultFlowId(projectFlows);
    if (defaultId !== null) {
      return (
        projectFlows.find((item) => item.template.id === defaultId) ??
        projectFlows[0] ??
        null
      );
    }
    return projectFlows[0] ?? null;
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

  const canRunSingleAgent =
    activeFlowView !== null &&
    activeFlowView.template.runnable_in_current_tier &&
    activeFlowView.ready_to_run &&
    !launching &&
    (brief.trim().length > 0 || effectiveSpecId.length > 0);

  async function submitRunSingleAgent(): Promise<void> {
    if (!canRunSingleAgent) {
      return;
    }
    setLocalErrorMessages([]);
    onClearErrors?.();
    setLaunching(true);

    const request: RunSingleAgentFlowRequest = {
      brief: brief.trim(),
      spec_id: effectiveSpecId.length > 0 ? effectiveSpecId : null,
    };

    try {
      const response = await onRunSingleAgentFlow(request);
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
    void submitRunSingleAgent();
  }

  return (
    <section
      data-testid="flows-tab"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-6"
    >
      <div className="mx-auto max-w-6xl space-y-5">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-4">
          <div className="space-y-1.5">
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="flex h-7 w-7 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <Workflow className="h-4 w-4" />
              </span>
              <h2 className="text-lg font-semibold tracking-tight text-slate-100">
                Base Flows
              </h2>
              <Badge tone="neutral" testId="flows-count-badge">
                {`${String(projectFlows.length)} built-in`}
              </Badge>
            </div>
            <p className="max-w-2xl text-xs text-slate-400">
              Bind saved Agent Profiles directly on each Base Flow graph.
              Deliverables materialize inside{' '}
              <code className="font-mono text-cyan-300/90">
                {project.root_path}
              </code>
              .
            </p>
          </div>
        </header>

        <ErrorBanner
          title="Flow Validation Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="flows-error-banner"
        />

        {loading ? (
          <p data-testid="flows-loading" className="py-6 text-xs text-slate-400">
            Loading Base Flows for this workspace...
          </p>
        ) : projectFlows.length === 0 ? (
          <div
            data-testid="flows-empty-state"
            className="rounded-xl border border-dashed border-slate-800 bg-slate-900/50 p-8 text-center space-y-2"
          >
            <p className="text-sm font-medium text-slate-200">
              No Base Flows available
            </p>
            <p className="text-xs text-slate-400">
              Base Flows are seeded automatically when the daemon initializes
              this project workspace.
            </p>
          </div>
        ) : (
          <>
            {/* Base Flow Selector Cards */}
            <div
              role="group"
              aria-label="Built-in Base Flows"
              data-testid="base-flow-selector-grid"
              className="grid grid-cols-1 gap-4 md:grid-cols-2"
            >
              {projectFlows.map((flowView) => {
                const isSelected =
                  activeFlowView !== null &&
                  activeFlowView.template.id === flowView.template.id;
                const badgeMeta = getFlowReadinessBadge(flowView);
                const totalSlots = flowView.template.role_slots.length;
                const validSlots = flowView.slot_readiness.filter(
                  (item) => item.valid,
                ).length;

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
                        ? 'flex w-full cursor-pointer flex-col gap-2.5 rounded-xl border border-cyan-400/70 bg-cyan-950/20 p-4 text-left shadow-lg ring-1 ring-cyan-400/30 transition-colors'
                        : 'flex w-full cursor-pointer flex-col gap-2.5 rounded-xl border border-slate-800 bg-slate-900/70 p-4 text-left transition-colors hover:border-slate-700 hover:bg-slate-900'
                    }
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="flex min-w-0 items-center gap-2">
                        <span
                          aria-hidden="true"
                          className={
                            flowView.template.kind === 'SingleAgent'
                              ? 'flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-sky-500/40 bg-sky-500/15 text-sky-300'
                              : 'flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-violet-500/40 bg-violet-500/15 text-violet-300'
                          }
                        >
                          {flowView.template.kind === 'SingleAgent' ? (
                            <Sparkles className="h-3.5 w-3.5" />
                          ) : (
                            <Users className="h-3.5 w-3.5" />
                          )}
                        </span>
                        <div className="min-w-0">
                          <h3 className="truncate text-sm font-semibold text-slate-100">
                            {flowView.template.name}
                          </h3>
                          <p className="font-mono text-[10px] text-slate-500">
                            {flowView.template.id}
                          </p>
                        </div>
                      </div>

                      <div className="flex shrink-0 flex-wrap items-center justify-end gap-1.5">
                        <Badge
                          tone={badgeMeta.tone}
                          testId={`flow-readiness-badge-${flowView.template.id}`}
                        >
                          {badgeMeta.label}
                        </Badge>
                        {!flowView.template.runnable_in_current_tier ? (
                          <Badge
                            tone={
                              validSlots === totalSlots && totalSlots > 0
                                ? 'success'
                                : 'warning'
                            }
                            testId={`flow-slots-badge-${flowView.template.id}`}
                          >
                            {validSlots === totalSlots && totalSlots > 0
                              ? 'Ready'
                              : 'Needs Agents'}
                          </Badge>
                        ) : null}
                      </div>
                    </div>

                    <p className="text-xs leading-relaxed text-slate-400">
                      {flowView.template.summary}
                    </p>

                    <div className="flex items-center justify-between gap-2 border-t border-slate-800/80 pt-2 text-[11px] text-slate-400">
                      <span>
                        {`${String(validSlots)} / ${String(totalSlots)} role slot${totalSlots === 1 ? '' : 's'} ready`}
                      </span>
                      <span className="font-medium text-cyan-300">
                        {isSelected ? 'Viewing Graph' : 'Inspect & Bind'}
                      </span>
                    </div>
                  </button>
                );
              })}
            </div>

            {activeFlowView !== null ? (
              <>
                {/* Read-only React Flow Topology Preview with Inline Slot Pickers */}
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <h3 className="text-xs font-semibold uppercase tracking-wider text-slate-300">
                        {`${activeFlowView.template.name} Topology`}
                      </h3>
                      <Badge tone="neutral">Read-Only Graph</Badge>
                      {assigningSlot ? (
                        <Badge tone="info" testId="flow-assigning-badge">
                          Saving slot binding...
                        </Badge>
                      ) : null}
                    </div>
                    <span className="text-[11px] text-slate-400">
                      Select an agent directly on any role node to bind or swap.
                    </span>
                  </div>

                  <BaseFlowCanvas
                    project={project}
                    flowView={activeFlowView}
                    availableAgents={agents}
                    providers={providers}
                    disabled={assigningSlot}
                    onAssignSlot={handleAssignSlot}
                  />
                </div>

                {/* Run Controls Bar */}
                {activeFlowView.template.runnable_in_current_tier ? (
                  <Panel
                    title="Run Single Agent Flow"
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
                            className="text-xs font-medium text-slate-200"
                          >
                            Task Brief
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
                            className="w-full rounded-md border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 transition-colors hover:border-slate-600 focus:border-cyan-400 focus:outline-none focus:ring-2 focus:ring-cyan-400/25 disabled:cursor-not-allowed disabled:opacity-50"
                          />
                        </div>

                        <div className="flex flex-col justify-between gap-3 lg:col-span-5">
                          <NativeSelect
                            id="single-agent-spec-select"
                            label="Attach Active Spec (optional)"
                            value={effectiveSpecId}
                            onChange={setSelectedSpecId}
                            options={specSelectOptions}
                            disabled={launching}
                            hint="Archived specs are excluded and cannot be launched."
                            testId="single-agent-spec-select"
                          />

                          <div className="flex flex-wrap items-center justify-end gap-2">
                            {!activeFlowView.ready_to_run ? (
                              <span
                                data-testid="single-agent-not-ready-hint"
                                className="text-[11px] text-amber-300"
                              >
                                Assign a ready worker agent above to run.
                              </span>
                            ) : null}

                            <Button
                              type="submit"
                              variant="primary"
                              disabled={!canRunSingleAgent}
                              testId="run-single-agent-button"
                            >
                              <Play
                                className="h-3.5 w-3.5"
                                aria-hidden="true"
                              />
                              <span>
                                {launching
                                  ? 'Launching Flow...'
                                  : 'Run Single Agent Flow'}
                              </span>
                            </Button>
                          </div>
                        </div>
                      </div>

                      {launchedRun !== null ? (
                        <div
                          role="status"
                          data-testid="single-agent-launched-run"
                          className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-emerald-500/40 bg-emerald-950/35 px-3.5 py-2.5 text-xs text-emerald-100"
                        >
                          <div className="flex flex-wrap items-center gap-2">
                            <CheckCircle2
                              className="h-4 w-4 shrink-0 text-emerald-400"
                              aria-hidden="true"
                            />
                            <span className="font-semibold text-emerald-200">
                              Run launched
                            </span>
                            <Badge tone="info" testId="launched-run-status">
                              {launchedRun.status}
                            </Badge>
                            <code
                              data-testid="launched-run-id"
                              className="rounded border border-emerald-500/30 bg-slate-950/80 px-2 py-0.5 font-mono text-[11px] text-emerald-200"
                            >
                              {launchedRun.run_id}
                            </code>
                          </div>

                          {onOpenRun !== undefined ? (
                            <Button
                              variant="secondary"
                              size="sm"
                              onClick={(): void => {
                                onOpenRun(launchedRun.run_id);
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
                      ) : null}
                    </form>
                  </Panel>
                ) : (
                  <Panel
                    title="Software Team Run Controls"
                    testId="software-team-run-controls"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-4">
                      <div className="space-y-1.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <Badge
                            tone="accent"
                            testId="software-team-tier-badge"
                          >
                            <GitBranch
                              className="h-3 w-3 shrink-0"
                              aria-hidden="true"
                            />
                            <span>{SPEC_003_PREVIEW_NOTICE}</span>
                          </Badge>
                        </div>
                        <p className="text-xs text-slate-400">
                          Bind and validate all 4 team role slots now; your team
                          configuration is persisted per project and ready when
                          multi-turn loop execution lands.
                        </p>
                      </div>

                      <Button
                        type="button"
                        variant="secondary"
                        disabled
                        title={SPEC_003_PREVIEW_NOTICE}
                        testId="run-software-team-button"
                      >
                        <Play className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>Run Software Team Flow</span>
                      </Button>
                    </div>
                  </Panel>
                )}
              </>
            ) : null}
          </>
        )}
      </div>
    </section>
  );
}
