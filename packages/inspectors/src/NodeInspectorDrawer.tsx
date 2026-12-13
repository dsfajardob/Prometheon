import { useState } from 'react';
import type { ReactElement } from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  BreakReason,
  DataPredicate,
  InspectorPanelProps,
  NodeKind,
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
} from '@prometheon/ui';
import type { UiQuotaKind } from '@prometheon/ui';
import {
  AssetAndDiffPanel,
  extractAssetHandles,
  extractWorkspaceSnapshots,
} from './AssetAndDiffPanel';
import { XtermLogViewer } from './XtermLogViewer';

type InspectorTab = 'logs' | 'assets' | 'details';

interface QuotaPresentation {
  readonly kind: UiQuotaKind;
  readonly detail: string | undefined;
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

function renderNodeKindMetadata(kind: NodeKind): ReactElement {
  if ('Start' in kind) {
    return (
      <p className="text-xs text-zinc-400">
        Flow entry anchor (`▷ Start`). Initiates the first turn of the flow.
      </p>
    );
  }

  if ('End' in kind) {
    return (
      <p className="text-xs text-zinc-400">
        Flow terminal anchor (`□ End`). Marks completion after all turns and rounds pass.
      </p>
    );
  }

  if ('Input' in kind) {
    return (
      <div className="space-y-2">
        <p className="text-xs text-slate-400">Configured input payload:</p>
        <pre className="max-h-48 overflow-auto rounded-md border border-slate-800 bg-slate-950 p-2.5 font-mono text-[11px] leading-5 text-slate-200">
          {JSON.stringify(kind.Input.value, null, 2)}
        </pre>
      </div>
    );
  }

  if ('Harness' in kind) {
    const { cli_bin, args_template, prompt_template, output_globs } =
      kind.Harness;
    return (
      <dl className="space-y-2 text-xs">
        <div>
          <dt className="text-slate-400">CLI Harness Binary</dt>
          <dd className="mt-0.5 font-mono text-cyan-300">{cli_bin}</dd>
        </div>
        <div>
          <dt className="text-slate-400">Arguments Template</dt>
          <dd className="mt-0.5 font-mono text-slate-200">
            {args_template.length > 0 ? args_template.join(' ') : '(none)'}
          </dd>
        </div>
        <div>
          <dt className="text-slate-400">Prompt Template</dt>
          <dd className="mt-0.5">
            <pre className="max-h-36 overflow-auto rounded-md border border-slate-800 bg-slate-950 p-2 font-mono text-[11px] leading-5 text-slate-200 whitespace-pre-wrap break-words">
              {prompt_template.length > 0 ? prompt_template : '(empty)'}
            </pre>
          </dd>
        </div>
        <div>
          <dt className="text-slate-400">Output Globs</dt>
          <dd className="mt-1 flex flex-wrap gap-1.5">
            {output_globs.length > 0 ? (
              output_globs.map((glob, index) => (
                <Badge
                  key={`glob-${String(index)}-${glob}`}
                  tone="neutral"
                  className="font-mono"
                >
                  {glob}
                </Badge>
              ))
            ) : (
              <span className="font-mono text-slate-500">(none)</span>
            )}
          </dd>
        </div>
      </dl>
    );
  }

  if ('LoopController' in kind) {
    const { policy } = kind.LoopController;
    return (
      <div className="space-y-2.5 text-xs">
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
          <dt className="text-slate-400">Max Iterations</dt>
          <dd className="font-mono text-slate-200">
            {String(policy.max_iterations)}
          </dd>
          <dt className="text-slate-400">Max Duration</dt>
          <dd className="font-mono text-slate-200">
            {policy.max_duration_ms !== undefined &&
            policy.max_duration_ms !== null
              ? `${String(policy.max_duration_ms)} ms`
              : 'Unlimited'}
          </dd>
          <dt className="text-slate-400">Max Loop Tokens</dt>
          <dd className="font-mono text-slate-200">
            {policy.max_loop_tokens !== undefined &&
            policy.max_loop_tokens !== null
              ? String(policy.max_loop_tokens)
              : 'Unlimited'}
          </dd>
          <dt className="text-slate-400">Max Run Tokens</dt>
          <dd className="font-mono text-slate-200">
            {policy.max_run_tokens !== undefined &&
            policy.max_run_tokens !== null
              ? String(policy.max_run_tokens)
              : 'Unlimited'}
          </dd>
          <dt className="text-slate-400">Break on Quota Warning</dt>
          <dd className="font-mono text-slate-200">
            {policy.break_on_quota_warning ? 'Yes' : 'No'}
          </dd>
        </dl>

        <div className="border-t border-slate-800/80 pt-2">
          <p className="text-slate-400">
            Data Predicates ({String(policy.until_data.length)})
          </p>
          {policy.until_data.length === 0 ? (
            <p className="mt-1 font-mono text-slate-500">None configured</p>
          ) : (
            <ul className="mt-1 space-y-1">
              {policy.until_data.map((predicate, index) => (
                <li
                  key={`predicate-${String(index)}`}
                  className="rounded border border-slate-800 bg-slate-950 px-2 py-1 font-mono text-[11px] text-slate-200"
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
  const { node, runtime, logs, apiBaseUrl, onClose } = props;
  const [activeTab, setActiveTab] = useState<InspectorTab>('logs');

  const nodeKindTag = getNodeKindTag(node.kind);
  const snapshots = extractWorkspaceSnapshots(runtime);
  const assets = extractAssetHandles(runtime);
  const artifactCount = snapshots.length + assets.length;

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
            <span className="text-xs text-slate-400">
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
            <Badge tone="info" testId="inspector-iteration">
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
              className="flex flex-wrap items-center gap-2 rounded-md border border-amber-500/35 bg-amber-500/10 px-2.5 py-1.5 text-xs text-amber-200"
            >
              <span className="font-semibold uppercase tracking-wider text-[10px] text-amber-300">
                Break Reason
              </span>
              <span className="font-mono">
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
            role="tabpanel"
            aria-label="Logs & Telemetry"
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
          <div role="tabpanel" aria-label="Diffs & Assets">
            <AssetAndDiffPanel runtime={runtime} apiBaseUrl={apiBaseUrl} />
          </div>
        );

      case 'details': {
        const outputsJson =
          runtime !== undefined && Object.keys(runtime.outputs).length > 0
            ? JSON.stringify(runtime.outputs, null, 2)
            : null;
        return (
          <div role="tabpanel" aria-label="Details" className="space-y-3">
            <Panel title="Node Metadata" testId="inspector-node-metadata">
              <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
                <dt className="text-slate-400">Node ID</dt>
                <dd className="truncate font-mono text-slate-200">{node.id}</dd>
                <dt className="text-slate-400">Label</dt>
                <dd className="truncate text-slate-200">{node.label}</dd>
                <dt className="text-slate-400">Kind</dt>
                <dd>
                  <Badge tone="accent">{nodeKindTag}</Badge>
                </dd>
                <dt className="text-slate-400">Position</dt>
                <dd className="font-mono text-slate-300">
                  {`(${String(Math.round(node.position.x))}, ${String(Math.round(node.position.y))})`}
                </dd>
              </dl>
            </Panel>

            <Panel
              title={`${nodeKindTag} Configuration`}
              testId="inspector-kind-metadata"
            >
              {renderNodeKindMetadata(node.kind)}
            </Panel>

            <Panel title="Ports" testId="inspector-ports-panel">
              <div className="space-y-2.5 text-xs">
                <div>
                  <p className="mb-1.5 text-slate-400">
                    Inputs ({String(node.inputs.length)})
                  </p>
                  {node.inputs.length === 0 ? (
                    <p className="font-mono text-slate-500">None</p>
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
                <div className="border-t border-slate-800/80 pt-2">
                  <p className="mb-1.5 text-slate-400">
                    Outputs ({String(node.outputs.length)})
                  </p>
                  {node.outputs.length === 0 ? (
                    <p className="font-mono text-slate-500">None</p>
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
                  className="max-h-64 overflow-auto rounded-md border border-slate-800 bg-slate-950 p-2.5 font-mono text-[11px] leading-5 text-slate-200"
                >
                  {outputsJson}
                </pre>
              ) : (
                <p className="text-xs text-slate-400">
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
      title={node.label}
      subtitle={`${nodeKindTag} · ${node.id}`}
      onClose={onClose}
      headerActions={headerActions}
      testId="node-inspector-drawer"
    >
      <div className="space-y-4">
        <div
          role="tablist"
          aria-label="Node inspector sections"
          className="flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] p-1"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'logs'}
            data-testid="inspector-tab-logs"
            onClick={(): void => {
              setActiveTab('logs');
            }}
            className={
              activeTab === 'logs'
                ? 'flex-1 rounded-md bg-zinc-800 px-2.5 py-1.5 text-xs font-semibold text-zinc-100 transition-colors'
                : 'flex-1 rounded-md px-2.5 py-1.5 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
          >
            Logs &amp; Telemetry
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'assets'}
            data-testid="inspector-tab-assets"
            onClick={(): void => {
              setActiveTab('assets');
            }}
            className={
              activeTab === 'assets'
                ? 'inline-flex flex-1 items-center justify-center gap-1.5 rounded-md bg-zinc-800 px-2.5 py-1.5 text-xs font-semibold text-zinc-100 transition-colors'
                : 'inline-flex flex-1 items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
          >
            <span>Diffs &amp; Assets</span>
            <Badge
              tone={artifactCount > 0 ? 'info' : 'neutral'}
              testId="inspector-assets-count"
            >
              {String(artifactCount)}
            </Badge>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'details'}
            data-testid="inspector-tab-details"
            onClick={(): void => {
              setActiveTab('details');
            }}
            className={
              activeTab === 'details'
                ? 'flex-1 rounded-md bg-zinc-800 px-2.5 py-1.5 text-xs font-semibold text-zinc-100 transition-colors'
                : 'flex-1 rounded-md px-2.5 py-1.5 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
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
