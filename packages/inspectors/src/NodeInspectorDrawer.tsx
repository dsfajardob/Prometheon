import { useId, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import {
  getFlowNodeAgentId,
  getNodeKindTag,
  getOutputContractKind,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  BreakReason,
  DataPredicate,
  FlowNode,
  InspectorPanelProps,
  NodeKindTag,
  QuotaStatus,
} from '@prometheon/contracts';
import {
  Badge,
  DrawerShell,
  ErrorBanner,
  NodeStatusBadge,
  Panel,
  PortPill,
  QuotaStatusBadge,
  TokenChip,
  cn,
} from '@prometheon/ui';
import type { UiQuotaKind } from '@prometheon/ui';
import {
  AssetAndDiffPanel,
  extractAssetHandles,
  extractWorkspaceSnapshots,
} from './AssetAndDiffPanel';
import { XtermLogViewer } from './XtermLogViewer';

type InspectorTab = 'logs' | 'assets' | 'details';

const INSPECTOR_TAB_ORDER: readonly InspectorTab[] = [
  'logs',
  'assets',
  'details',
];

interface QuotaPresentation {
  readonly kind: UiQuotaKind;
  readonly detail: string | undefined;
}

function formatNodeKindDisplayLabel(tag: NodeKindTag): string {
  switch (tag) {
    case 'Start':
      return 'Start';
    case 'End':
      return 'End';
    case 'Input':
      return 'Input';
    case 'Agent':
      return 'Agent';
    case 'LoopController':
      return 'Loop';
    default:
      return tag satisfies never;
  }
}

function presentQuotaStatus(quota: QuotaStatus): QuotaPresentation {
  if (quota === 'Healthy') {
    return { kind: 'Healthy', detail: undefined };
  }
  if ('Warning' in quota) {
    return { kind: 'Warning', detail: quota.Warning.message };
  }
  if ('Exhausted' in quota) {
    const resetMs = quota.Exhausted.reset_unix_ms;
    if (resetMs !== undefined && resetMs !== null) {
      return {
        kind: 'Exhausted',
        detail: `${quota.Exhausted.provider} (resets ${new Date(resetMs).toISOString()})`,
      };
    }
    return { kind: 'Exhausted', detail: quota.Exhausted.provider };
  }
  return quota satisfies never;
}

export function formatBreakReason(reason: BreakReason): string {
  if (typeof reason === 'string') {
    switch (reason) {
      case 'MaxIterationsReached':
        return 'Max iterations reached';
      case 'TimeoutReached':
        return 'Wall-clock timeout reached';
      case 'LoopTokenBudgetReached':
        return 'Loop token budget reached';
      case 'RunTokenBudgetReached':
        return 'Run token budget reached';
      default:
        return reason satisfies never;
    }
  }
  if ('DataConditionMet' in reason) {
    return `Data condition #${String(reason.DataConditionMet.predicate_index)} met`;
  }
  if ('QuotaTriggered' in reason) {
    const quota = presentQuotaStatus(reason.QuotaTriggered.status);
    if (quota.detail !== undefined && quota.detail.length > 0) {
      return `Quota triggered (${quota.kind}: ${quota.detail})`;
    }
    return `Quota triggered (${quota.kind})`;
  }
  return reason satisfies never;
}

function formatDataPredicate(predicate: DataPredicate): string {
  if ('Equals' in predicate) {
    return `${predicate.Equals.port} === ${JSON.stringify(predicate.Equals.expected)}`;
  }
  if ('JsonPointerTruthy' in predicate) {
    return `${predicate.JsonPointerTruthy.port}:${predicate.JsonPointerTruthy.pointer} is truthy`;
  }
  if ('NumberAtLeast' in predicate) {
    return `${predicate.NumberAtLeast.port}:${predicate.NumberAtLeast.pointer} >= ${String(predicate.NumberAtLeast.min)}`;
  }
  return predicate satisfies never;
}

function renderOutputGlobsRow(outputGlobs: readonly string[]): ReactElement {
  return (
    <div>
      <dt className="text-muted-foreground">Output Globs</dt>
      <dd className="mt-1 flex flex-wrap gap-1.5">
        {outputGlobs.length > 0 ? (
          outputGlobs.map((glob, index) => (
            <Badge
              key={`glob-${String(index)}-${glob}`}
              tone="neutral"
              className="font-mono"
            >
              {glob}
            </Badge>
          ))
        ) : (
          <span className="font-mono text-muted-foreground">(none)</span>
        )}
      </dd>
    </div>
  );
}

function renderNodeKindMetadata(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[] | undefined,
): ReactElement {
  const { kind } = node;
  if ('Start' in kind) {
    return (
      <p className="text-xs text-muted-foreground">
        Flow entry anchor (`▷ Start`). Initiates the first turn of the flow.
      </p>
    );
  }

  if ('End' in kind) {
    return (
      <p className="text-xs text-muted-foreground">
        Flow terminal anchor (`□ End`). Marks completion after all turns and
        rounds pass.
      </p>
    );
  }

  if ('Input' in kind) {
    return (
      <div className="space-y-2">
        <p className="text-xs text-muted-foreground">
          Configured input payload:
        </p>
        <pre className="max-h-48 overflow-auto rounded-md bg-muted p-2.5 font-mono text-[11px] leading-5 text-foreground">
          {JSON.stringify(kind.Input.value, null, 2)}
        </pre>
      </div>
    );
  }

  if ('Agent' in kind || 'Harness' in kind) {
    const agentId = getFlowNodeAgentId(node);
    const matchedAgent =
      agentId !== null
        ? rosterAgents?.find((entry) => entry.id === agentId)
        : undefined;
    const outputGlobs =
      'Agent' in kind && kind.Agent !== undefined
        ? kind.Agent.output_globs
        : (kind.Harness?.output_globs ?? []);
    const stepTask =
      'Agent' in kind && kind.Agent !== undefined
        ? (kind.Agent.overrides?.main_prompt?.trim() ?? '')
        : '';

    return (
      <dl className="space-y-2 text-xs">
        <div>
          <dt className="text-muted-foreground">Agent</dt>
          <dd
            data-testid="inspector-agent-name"
            className="mt-0.5 font-medium text-card-foreground"
          >
            {agentId === null ? (
              'No agent chosen'
            ) : matchedAgent !== undefined ? (
              matchedAgent.name
            ) : (
              <>
                <span>Unknown agent</span>
                <span
                  data-testid="inspector-agent-unknown-id"
                  className="ml-1.5 font-mono font-normal text-muted-foreground"
                >
                  {agentId}
                </span>
              </>
            )}
          </dd>
        </div>
        {matchedAgent !== undefined ? (
          <>
            <div>
              <dt className="text-muted-foreground">Role</dt>
              <dd
                data-testid="inspector-agent-role"
                className="mt-0.5 text-card-foreground"
              >
                {matchedAgent.role}
              </dd>
            </div>
            <div>
              <dt className="text-muted-foreground">Output</dt>
              <dd
                data-testid="inspector-agent-output-kind"
                className="mt-0.5 font-mono text-muted-foreground"
              >
                {getOutputContractKind(matchedAgent.output_contract)}
              </dd>
            </div>
          </>
        ) : null}
        {stepTask.length > 0 ? (
          <div>
            <dt className="text-muted-foreground">Task for this step</dt>
            <dd className="mt-0.5">
              <pre className="max-h-36 overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] leading-5 text-foreground whitespace-pre-wrap break-words">
                {stepTask}
              </pre>
            </dd>
          </div>
        ) : null}
        {renderOutputGlobsRow(outputGlobs)}
      </dl>
    );
  }

  if ('LoopController' in kind) {
    const { policy } = kind.LoopController;
    return (
      <div className="space-y-2.5 text-xs">
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
          <dt className="text-muted-foreground">Max Iterations</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {String(policy.max_iterations)}
          </dd>
          <dt className="text-muted-foreground">Max Duration</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_duration_ms !== undefined &&
            policy.max_duration_ms !== null
              ? `${String(policy.max_duration_ms)} ms`
              : 'Unlimited'}
          </dd>
          <dt className="text-muted-foreground">Max Loop Tokens</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_loop_tokens !== undefined &&
            policy.max_loop_tokens !== null
              ? String(policy.max_loop_tokens)
              : 'Unlimited'}
          </dd>
          <dt className="text-muted-foreground">Max Run Tokens</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_run_tokens !== undefined &&
            policy.max_run_tokens !== null
              ? String(policy.max_run_tokens)
              : 'Unlimited'}
          </dd>
          <dt className="text-muted-foreground">Break on Quota Warning</dt>
          <dd className="font-mono text-card-foreground">
            {policy.break_on_quota_warning ? 'Yes' : 'No'}
          </dd>
        </dl>

        <div className="border-t border-border pt-2">
          <p className="tabular-nums text-muted-foreground">
            Data Predicates ({String(policy.until_data.length)})
          </p>
          {policy.until_data.length === 0 ? (
            <p className="mt-1 font-mono text-muted-foreground">
              None configured
            </p>
          ) : (
            <ul className="mt-1 space-y-1">
              {policy.until_data.map((predicate, index) => (
                <li
                  key={`predicate-${String(index)}`}
                  className="rounded-sm bg-muted px-2 py-1 font-mono text-[11px] tabular-nums text-foreground"
                >
                  #{String(index)}: {formatDataPredicate(predicate)}
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    );
  }

  return kind satisfies never;
}

export function NodeInspectorDrawer(props: InspectorPanelProps): ReactElement {
  const { node, runtime, logs, apiBaseUrl, onClose, rosterAgents } = props;
  const [activeTab, setActiveTab] = useState<InspectorTab>('logs');
  const instanceId = useId();
  const tabRefs = useRef<Record<InspectorTab, HTMLButtonElement | null>>({
    logs: null,
    assets: null,
    details: null,
  });

  const nodeKindTag = getNodeKindTag(node.kind);
  const nodeKindLabel = formatNodeKindDisplayLabel(nodeKindTag);
  const resolvedAgentId = getFlowNodeAgentId(node);
  const matchedDrawerAgent =
    resolvedAgentId !== null
      ? rosterAgents?.find((entry) => entry.id === resolvedAgentId)
      : undefined;
  const drawerTitle =
    ('Agent' in node.kind || 'Harness' in node.kind) &&
    (node.ui_meta?.gate_role ?? null) === null
      ? matchedDrawerAgent !== undefined
        ? matchedDrawerAgent.name
        : resolvedAgentId !== null
          ? 'Unknown agent'
          : node.label
      : node.label;
  const snapshots = extractWorkspaceSnapshots(runtime);
  const assets = extractAssetHandles(runtime);
  const artifactCount = snapshots.length + assets.length;

  const getTabId = (tab: InspectorTab): string => `${instanceId}-tab-${tab}`;
  const getPanelId = (tab: InspectorTab): string =>
    `${instanceId}-panel-${tab}`;

  const handleTabKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    currentTab: InspectorTab,
  ): void => {
    const currentIndex = INSPECTOR_TAB_ORDER.indexOf(currentTab);
    if (currentIndex < 0) {
      return;
    }

    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') {
      nextIndex = (currentIndex + 1) % INSPECTOR_TAB_ORDER.length;
    } else if (event.key === 'ArrowLeft') {
      nextIndex =
        (currentIndex - 1 + INSPECTOR_TAB_ORDER.length) %
        INSPECTOR_TAB_ORDER.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = INSPECTOR_TAB_ORDER.length - 1;
    }

    if (nextIndex === null) {
      return;
    }

    const nextTab = INSPECTOR_TAB_ORDER[nextIndex];
    if (nextTab === undefined) {
      return;
    }

    event.preventDefault();
    setActiveTab(nextTab);
    tabRefs.current[nextTab]?.focus();
  };

  const headerActions: ReactElement =
    runtime !== undefined ? (
      <NodeStatusBadge status={runtime.status} />
    ) : (
      <Badge tone="neutral">Idle</Badge>
    );

  const renderTelemetryHeader = (): ReactElement => {
    if (runtime === undefined) {
      return (
        <Panel title="Runtime Telemetry" testId="inspector-telemetry-panel">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="neutral" testId="inspector-node-status">
              Idle
            </Badge>
            <span className="text-xs text-muted-foreground">
              Run this flow to stream live telemetry and terminal logs.
            </span>
          </div>
        </Panel>
      );
    }

    const quotaPresentation = presentQuotaStatus(runtime.quotaStatus);

    return (
      <Panel title="Runtime Telemetry" testId="inspector-telemetry-panel">
        <div className="space-y-2.5">
          <div className="flex flex-wrap items-center gap-2">
            <NodeStatusBadge
              status={runtime.status}
              testId="inspector-node-status"
            />
            <QuotaStatusBadge
              kind={quotaPresentation.kind}
              {...(quotaPresentation.detail !== undefined
                ? { detail: quotaPresentation.detail }
                : {})}
              testId="inspector-quota-status"
            />
            <Badge
              tone="info"
              className="tabular-nums"
              testId="inspector-iteration"
            >
              {`Iteration ${String(runtime.iteration)}`}
            </Badge>
            <TokenChip
              inputTokens={runtime.tokenUsage.input_tokens}
              outputTokens={runtime.tokenUsage.output_tokens}
              testId="inspector-token-chip"
            />
          </div>

          {runtime.breakReason !== null ? (
            <div
              data-testid="inspector-break-reason"
              className="flex flex-wrap items-center gap-2 rounded-md bg-status-warning/12 px-2.5 py-1.5 text-xs text-foreground"
            >
              <span className="text-[11px] font-medium text-status-warning">
                Break Reason
              </span>
              <span className="font-mono tabular-nums">
                {formatBreakReason(runtime.breakReason)}
              </span>
            </div>
          ) : null}
        </div>
      </Panel>
    );
  };

  const renderTabContent = (): ReactElement => {
    switch (activeTab) {
      case 'logs':
        return (
          <div
            id={getPanelId('logs')}
            role="tabpanel"
            aria-labelledby={getTabId('logs')}
            className="space-y-3"
          >
            {renderTelemetryHeader()}
            {runtime !== undefined &&
            runtime.error !== null &&
            runtime.error.length > 0 ? (
              <ErrorBanner
                title="Execution Error"
                messages={[runtime.error]}
                testId="inspector-error-banner"
              />
            ) : null}
            <XtermLogViewer
              nodeId={node.id}
              logs={logs}
              testId="inspector-xterm-logs"
            />
          </div>
        );

      case 'assets':
        return (
          <div
            id={getPanelId('assets')}
            role="tabpanel"
            aria-labelledby={getTabId('assets')}
          >
            <AssetAndDiffPanel runtime={runtime} apiBaseUrl={apiBaseUrl} />
          </div>
        );

      case 'details': {
        const outputsJson =
          runtime !== undefined && Object.keys(runtime.outputs).length > 0
            ? JSON.stringify(runtime.outputs, null, 2)
            : null;
        return (
          <div
            id={getPanelId('details')}
            role="tabpanel"
            aria-labelledby={getTabId('details')}
            className="space-y-3"
          >
            <Panel title="Node Metadata" testId="inspector-node-metadata">
              <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
                <dt className="text-muted-foreground">Node ID</dt>
                <dd className="truncate font-mono text-card-foreground">
                  {node.id}
                </dd>
                <dt className="text-muted-foreground">Label</dt>
                <dd className="truncate text-card-foreground">{node.label}</dd>
                <dt className="text-muted-foreground">Kind</dt>
                <dd>
                  <Badge tone="accent">{nodeKindLabel}</Badge>
                </dd>
                <dt className="text-muted-foreground">Position</dt>
                <dd className="font-mono tabular-nums text-muted-foreground">
                  {`(${String(Math.round(node.position.x))}, ${String(Math.round(node.position.y))})`}
                </dd>
              </dl>
            </Panel>

            <Panel
              title={`${nodeKindLabel} Configuration`}
              testId="inspector-kind-metadata"
            >
              {renderNodeKindMetadata(node, rosterAgents)}
            </Panel>

            <Panel title="Ports" testId="inspector-ports-panel">
              <div className="space-y-2.5 text-xs">
                <div>
                  <p className="mb-1.5 tabular-nums text-muted-foreground">
                    Inputs ({String(node.inputs.length)})
                  </p>
                  {node.inputs.length === 0 ? (
                    <p className="font-mono text-muted-foreground">None</p>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {node.inputs.map((port) => (
                        <PortPill
                          key={`in-${port.id}`}
                          label={port.label}
                          dataType={port.data_type}
                          direction="Input"
                          isLoopFeedback={port.is_loop_feedback}
                        />
                      ))}
                    </div>
                  )}
                </div>
                <div className="border-t border-border pt-2">
                  <p className="mb-1.5 tabular-nums text-muted-foreground">
                    Outputs ({String(node.outputs.length)})
                  </p>
                  {node.outputs.length === 0 ? (
                    <p className="font-mono text-muted-foreground">None</p>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {node.outputs.map((port) => (
                        <PortPill
                          key={`out-${port.id}`}
                          label={port.label}
                          dataType={port.data_type}
                          direction="Output"
                          isLoopFeedback={port.is_loop_feedback}
                        />
                      ))}
                    </div>
                  )}
                </div>
              </div>
            </Panel>

            <Panel title="Raw Outputs JSON" testId="inspector-raw-outputs-panel">
              {outputsJson !== null ? (
                <pre
                  data-testid="inspector-raw-outputs"
                  className="max-h-64 overflow-auto rounded-md bg-muted p-2.5 font-mono text-[11px] leading-5 text-foreground"
                >
                  {outputsJson}
                </pre>
              ) : (
                <p className="text-xs text-muted-foreground">
                  No outputs produced yet.
                </p>
              )}
            </Panel>
          </div>
        );
      }

      default:
        return activeTab satisfies never;
    }
  };

  return (
    <DrawerShell
      title={drawerTitle}
      subtitle={`${nodeKindLabel} · ${node.id}`}
      onClose={onClose}
      headerActions={headerActions}
      testId="node-inspector-drawer"
    >
      <div className="space-y-4">
        <div
          role="tablist"
          aria-label="Node inspector sections"
          className="flex items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          <button
            ref={(element): void => {
              tabRefs.current.logs = element;
            }}
            id={getTabId('logs')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'logs' ? 0 : -1}
            aria-selected={activeTab === 'logs'}
            aria-controls={getPanelId('logs')}
            data-testid="inspector-tab-logs"
            onClick={(): void => {
              setActiveTab('logs');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'logs');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'logs'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            Logs &amp; Telemetry
          </button>

          <button
            ref={(element): void => {
              tabRefs.current.assets = element;
            }}
            id={getTabId('assets')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'assets' ? 0 : -1}
            aria-selected={activeTab === 'assets'}
            aria-controls={getPanelId('assets')}
            data-testid="inspector-tab-assets"
            onClick={(): void => {
              setActiveTab('assets');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'assets');
            }}
            className={cn(
              'inline-flex flex-1 items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'assets'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            <span>Diffs &amp; Assets</span>
            <Badge
              tone={artifactCount > 0 ? 'info' : 'neutral'}
              className="tabular-nums"
              testId="inspector-assets-count"
            >
              {String(artifactCount)}
            </Badge>
          </button>

          <button
            ref={(element): void => {
              tabRefs.current.details = element;
            }}
            id={getTabId('details')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'details' ? 0 : -1}
            aria-selected={activeTab === 'details'}
            aria-controls={getPanelId('details')}
            data-testid="inspector-tab-details"
            onClick={(): void => {
              setActiveTab('details');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'details');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'details'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            Details
          </button>
        </div>

        {renderTabContent()}
      </div>
    </DrawerShell>
  );
}

export default NodeInspectorDrawer;
