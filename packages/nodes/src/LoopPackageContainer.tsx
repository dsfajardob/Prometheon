import type { CSSProperties, ReactElement } from 'react';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  DataPredicate,
  FlowNode,
  LoopPolicy,
  NodeId,
  NodeRuntimeState,
  PortDataType,
  PortSpec,
} from '@prometheon/contracts';
import {
  Badge,
  NodeStatusBadge,
  QuotaStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import { Handle, NodeResizer, Position } from '@xyflow/react';
import { ArrowLeftRight, Clock, CornerDownLeft, Plus, Shield } from 'lucide-react';
import { joinClassNames } from './classNames';
import {
  extractQuotaUiProps,
  formatBreakReason,
  formatDurationMs,
  getBreakReasonTone,
} from './telemetry';

export interface LoopPackageContainerProps {
  readonly node: FlowNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly packagedStepCount?: number;
  readonly onAddStepInsideLoop?: (loopNodeId: NodeId) => void;
}

const NUMBER_FORMATTER: Intl.NumberFormat = new Intl.NumberFormat('en-US');

const LOOP_GRID_STYLE: CSSProperties = {
  backgroundImage: [
    'linear-gradient(to right, rgba(16, 185, 129, 0.08) 1px, transparent 1px)',
    'linear-gradient(to bottom, rgba(16, 185, 129, 0.08) 1px, transparent 1px)',
    'linear-gradient(to right, rgba(52, 211, 153, 0.16) 1px, transparent 1px)',
    'linear-gradient(to bottom, rgba(52, 211, 153, 0.16) 1px, transparent 1px)',
  ].join(', '),
  backgroundSize: '20px 20px, 20px 20px, 100px 100px, 100px 100px',
  backgroundPosition: '-1px -1px',
};

interface PositionedPort {
  readonly port: PortSpec;
  readonly topPercent: number;
}

interface PortRailStyle {
  readonly handleClass: string;
  readonly pillClass: string;
  readonly dotClass: string;
}

function formatTokenBudgetSummary(policy: LoopPolicy): string {
  const parts: string[] = [];
  if (
    policy.max_loop_tokens !== null &&
    policy.max_loop_tokens !== undefined
  ) {
    parts.push(`${NUMBER_FORMATTER.format(policy.max_loop_tokens)} loop tok`);
  }
  if (policy.max_run_tokens !== null && policy.max_run_tokens !== undefined) {
    parts.push(`${NUMBER_FORMATTER.format(policy.max_run_tokens)} run tok`);
  }
  return parts.length > 0 ? parts.join(' · ') : 'Unlimited tokens';
}

function formatPredicateSummary(predicate: DataPredicate): string {
  if ('JsonPointerTruthy' in predicate) {
    return `${predicate.JsonPointerTruthy.port}:${predicate.JsonPointerTruthy.pointer} truthy`;
  }
  if ('Equals' in predicate) {
    return `${predicate.Equals.port} == ${JSON.stringify(predicate.Equals.expected)}`;
  }
  if ('NumberAtLeast' in predicate) {
    return `${predicate.NumberAtLeast.port}:${predicate.NumberAtLeast.pointer} >= ${String(predicate.NumberAtLeast.min)}`;
  }
  return predicate satisfies never;
}

function formatPackagedStepLabel(count: number): string {
  if (count <= 0) {
    return 'Empty grid';
  }
  if (count === 1) {
    return '1 step packaged';
  }
  return `${String(count)} steps packaged`;
}

function sanitizeStepCount(raw: number | undefined): number {
  if (raw === undefined || !Number.isFinite(raw) || raw <= 0) {
    return 0;
  }
  return Math.floor(raw);
}

function distributePortsEvenly(
  ports: readonly PortSpec[],
): readonly PositionedPort[] {
  const count = ports.length;
  return ports.map((port, index) => {
    const topPercent =
      count <= 1 ? 50 : Math.round((22 + (index / (count - 1)) * 60) * 10) / 10;
    return { port, topPercent };
  });
}

function positionInputPorts(
  inputs: readonly PortSpec[],
): readonly PositionedPort[] {
  const seen = new Set<string>();
  const allCanonical = inputs.every((port) => {
    if (seen.has(port.id)) {
      return false;
    }
    seen.add(port.id);
    return (
      port.id === CANONICAL_PORTS.LOOP_IN ||
      port.id === CANONICAL_PORTS.LOOP_FEEDBACK
    );
  });

  if (allCanonical) {
    return inputs.map((port) => ({
      port,
      topPercent: port.id === CANONICAL_PORTS.LOOP_FEEDBACK ? 72 : 28,
    }));
  }

  return distributePortsEvenly(inputs);
}

function positionOutputPorts(
  outputs: readonly PortSpec[],
): readonly PositionedPort[] {
  const seen = new Set<string>();
  const allCanonical = outputs.every((port) => {
    if (seen.has(port.id)) {
      return false;
    }
    seen.add(port.id);
    return (
      port.id === CANONICAL_PORTS.LOOP_CONTINUE ||
      port.id === CANONICAL_PORTS.LOOP_EXIT ||
      port.id === CANONICAL_PORTS.LOOP_BREAK_REASON
    );
  });

  if (allCanonical) {
    return outputs.map((port) => {
      if (port.id === CANONICAL_PORTS.LOOP_CONTINUE) {
        return { port, topPercent: 28 };
      }
      if (port.id === CANONICAL_PORTS.LOOP_EXIT) {
        return { port, topPercent: 56 };
      }
      return { port, topPercent: 80 };
    });
  }

  return distributePortsEvenly(outputs);
}

function getFallbackPortStyle(dataType: PortDataType): PortRailStyle {
  switch (dataType) {
    case 'Text':
      return {
        handleClass: '!bg-sky-400 !border-2 !border-slate-950',
        pillClass: 'border-sky-500/45 bg-slate-950/90 text-sky-200',
        dotClass: 'bg-sky-400',
      };
    case 'Json':
      return {
        handleClass: '!bg-violet-400 !border-2 !border-slate-950',
        pillClass: 'border-violet-500/45 bg-slate-950/90 text-violet-200',
        dotClass: 'bg-violet-400',
      };
    case 'Asset':
      return {
        handleClass: '!bg-emerald-400 !border-2 !border-slate-950',
        pillClass: 'border-emerald-500/45 bg-slate-950/90 text-emerald-200',
        dotClass: 'bg-emerald-400',
      };
    case 'Workspace':
      return {
        handleClass: '!bg-amber-400 !border-2 !border-slate-950',
        pillClass: 'border-amber-500/45 bg-slate-950/90 text-amber-200',
        dotClass: 'bg-amber-400',
      };
    case 'Any':
      return {
        handleClass: '!bg-slate-400 !border-2 !border-slate-950',
        pillClass: 'border-slate-600/70 bg-slate-950/90 text-slate-200',
        dotClass: 'bg-slate-400',
      };
    default:
      return dataType satisfies never;
  }
}

function getInputPortStyle(port: PortSpec): PortRailStyle {
  if (port.is_loop_feedback || port.id === CANONICAL_PORTS.LOOP_FEEDBACK) {
    return {
      handleClass:
        '!bg-amber-400 !border-2 !border-amber-200 ring-2 ring-amber-400/30',
      pillClass:
        'border-dashed border-amber-400/70 bg-amber-950/80 text-amber-200',
      dotClass: 'bg-amber-400',
    };
  }
  if (port.id === CANONICAL_PORTS.LOOP_IN) {
    return {
      handleClass: '!bg-sky-400 !border-2 !border-slate-950',
      pillClass: 'border-sky-500/45 bg-slate-950/90 text-sky-200',
      dotClass: 'bg-sky-400',
    };
  }
  return getFallbackPortStyle(port.data_type);
}

function getOutputPortStyle(port: PortSpec): PortRailStyle {
  if (port.id === CANONICAL_PORTS.LOOP_CONTINUE) {
    return {
      handleClass: '!bg-cyan-400 !border-2 !border-slate-950',
      pillClass: 'border-cyan-500/45 bg-slate-950/90 text-cyan-200',
      dotClass: 'bg-cyan-400',
    };
  }
  if (port.id === CANONICAL_PORTS.LOOP_EXIT) {
    return {
      handleClass: '!bg-emerald-400 !border-2 !border-slate-950',
      pillClass: 'border-emerald-500/45 bg-slate-950/90 text-emerald-200',
      dotClass: 'bg-emerald-400',
    };
  }
  if (port.id === CANONICAL_PORTS.LOOP_BREAK_REASON) {
    return {
      handleClass: '!bg-violet-400 !border-2 !border-slate-950',
      pillClass: 'border-violet-500/45 bg-slate-950/90 text-violet-200',
      dotClass: 'bg-violet-400',
    };
  }
  return getFallbackPortStyle(port.data_type);
}

export function LoopPackageContainer(
  props: LoopPackageContainerProps,
): ReactElement {
  const { node, selected, runtime, packagedStepCount, onAddStepInsideLoop } =
    props;

  const resolvedPorts =
    node.inputs.length === 0 && node.outputs.length === 0
      ? createDefaultPortsForKind(node.kind)
      : { inputs: node.inputs, outputs: node.outputs };

  const positionedInputs = positionInputPorts(resolvedPorts.inputs);
  const positionedOutputs = positionOutputPorts(resolvedPorts.outputs);

  const policy =
    'LoopController' in node.kind ? node.kind.LoopController.policy : null;
  const stepCount = sanitizeStepCount(packagedStepCount);
  const loopMemberIds = node.ui_meta?.loop_member_ids ?? [];
  const loopMemberCount = loopMemberIds.length;

  const activeBreakGuards: string[] = [];
  if (policy !== null) {
    activeBreakGuards.push(`${String(policy.max_iterations)} rounds`);
    if (policy.max_duration_ms !== null && policy.max_duration_ms !== undefined) {
      activeBreakGuards.push('timeout');
    }
    if (
      (policy.max_loop_tokens !== null && policy.max_loop_tokens !== undefined) ||
      (policy.max_run_tokens !== null && policy.max_run_tokens !== undefined)
    ) {
      activeBreakGuards.push('token cap');
    }
    if (policy.until_data.length > 0) {
      activeBreakGuards.push(
        `${String(policy.until_data.length)} predicate${policy.until_data.length === 1 ? '' : 's'}`,
      );
    }
    if (policy.break_on_quota_warning) {
      activeBreakGuards.push('quota');
    }
  }

  const borderClass = selected
    ? 'border-dashed border-emerald-400/75 ring-2 ring-emerald-400/20'
    : 'border-dashed border-emerald-500/30 hover:border-emerald-400/50';
  const isLoopDone =
    runtime !== undefined &&
    (runtime.status === 'Succeeded' || runtime.breakReason !== null);

  const quotaUi =
    runtime !== undefined
      ? extractQuotaUiProps(runtime.quotaStatus)
      : undefined;

  const trimmedError =
    runtime !== undefined && runtime.error !== null ? runtime.error.trim() : '';

  const maxIterations =
    policy !== null ? Math.max(1, policy.max_iterations) : undefined;
  const currentIteration =
    runtime !== undefined ? Math.max(0, runtime.iteration) : 0;
  const progressPercent =
    maxIterations !== undefined
      ? Math.min(100, Math.max(0, Math.round((currentIteration / maxIterations) * 100)))
      : 0;

  const predicateCount = policy !== null ? policy.until_data.length : 0;
  const firstPredicate = policy !== null ? policy.until_data[0] : undefined;
  const timeoutText =
    policy !== null &&
    policy.max_duration_ms !== null &&
    policy.max_duration_ms !== undefined
      ? formatDurationMs(policy.max_duration_ms)
      : 'No timeout';
  const tokenBudgetText =
    policy !== null ? formatTokenBudgetSummary(policy) : 'Unlimited tokens';

  return (
    <div
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`node-card-${node.id}`}
      className={joinClassNames(
        'relative flex h-full w-full min-h-[300px] min-w-[460px] flex-col rounded-2xl border-2 bg-[#0d1514]/80 text-zinc-100 shadow-2xl backdrop-blur-xs transition-colors',
        borderClass,
      )}
    >
      <NodeResizer
        isVisible={selected}
        minWidth={460}
        minHeight={300}
        color="#34d399"
        handleClassName="!h-2.5 !w-2.5 !rounded-sm !border-emerald-300 !bg-[#0d1514]"
        lineClassName="!border-emerald-400/50"
      />

      {/* Top Package Header */}
      <header className="space-y-2 rounded-t-2xl border-b border-emerald-500/20 bg-[#101a18]/90 px-3.5 py-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          {/* Left: Identity & packaged step count */}
          <div className="flex min-w-0 items-center gap-2">
            <span
              aria-hidden="true"
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-emerald-500/35 bg-emerald-500/15 text-emerald-300"
            >
              <ArrowLeftRight className="h-3.5 w-3.5" aria-hidden="true" />
            </span>
            <span className="truncate text-sm font-semibold leading-5 tracking-tight text-zinc-100">
              {node.label}
            </span>
            {isLoopDone ? (
              <span
                aria-hidden="true"
                className="text-xs font-semibold text-emerald-400"
              >
                ✓
              </span>
            ) : null}
            <Badge tone="accent">Loop</Badge>
            <Badge
              tone={stepCount > 0 ? 'info' : 'neutral'}
              testId={`loop-step-count-${node.id}`}
            >
              {formatPackagedStepLabel(stepCount)}
            </Badge>
            {loopMemberCount > 0 ? (
              <Badge
                tone="neutral"
                testId={`loop-member-count-${node.id}`}
              >
                {`${String(loopMemberCount)} ${loopMemberCount === 1 ? 'agent' : 'agents'} in loop`}
              </Badge>
            ) : null}
          </div>

          {/* Center/Right: Iteration progress, runtime telemetry, and + Add Step */}
          <div className="flex flex-wrap items-center justify-end gap-1.5">
            {maxIterations !== undefined ? (
              <div className="inline-flex items-center gap-1.5 rounded-full border border-violet-500/35 bg-slate-950/80 px-2 py-0.5">
                <span
                  data-testid={`node-iteration-${node.id}`}
                  className="font-mono text-[11px] font-medium leading-4 whitespace-nowrap tabular-nums text-violet-200"
                >
                  {`iter ${String(currentIteration)} / ${String(maxIterations)}`}
                </span>
                <div
                  role="progressbar"
                  aria-label="Loop iteration progress"
                  aria-valuemin={0}
                  aria-valuemax={maxIterations}
                  aria-valuenow={Math.min(currentIteration, maxIterations)}
                  data-testid={`loop-iteration-progress-${node.id}`}
                  className="h-1.5 w-14 overflow-hidden rounded-full bg-slate-800"
                >
                  <div
                    className={joinClassNames(
                      'h-full rounded-full transition-all duration-300',
                      runtime !== undefined && runtime.breakReason !== null
                        ? 'bg-emerald-400'
                        : 'bg-violet-400',
                    )}
                    style={{ width: `${String(progressPercent)}%` }}
                  />
                </div>
              </div>
            ) : runtime !== undefined ? (
              <Badge tone="neutral" testId={`node-iteration-${node.id}`}>
                <span className="font-mono tabular-nums">
                  {`iter ${String(currentIteration)}`}
                </span>
              </Badge>
            ) : null}

            {runtime !== undefined ? (
              <NodeStatusBadge
                status={runtime.status}
                testId={`node-status-${node.id}`}
              />
            ) : null}

            {runtime !== undefined ? (
              <TokenChip
                inputTokens={runtime.tokenUsage.input_tokens}
                outputTokens={runtime.tokenUsage.output_tokens}
                compact
                testId={`node-tokens-${node.id}`}
              />
            ) : null}

            {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
              <QuotaStatusBadge
                kind={quotaUi.kind}
                testId={`node-quota-${node.id}`}
                {...(quotaUi.detail !== undefined
                  ? { detail: quotaUi.detail }
                  : {})}
              />
            ) : null}

            {runtime !== undefined && runtime.breakReason !== null ? (
              <Badge
                tone={getBreakReasonTone(runtime.breakReason)}
                testId={`node-break-reason-${node.id}`}
              >
                {formatBreakReason(runtime.breakReason)}
              </Badge>
            ) : null}

            {onAddStepInsideLoop !== undefined ? (
              <button
                type="button"
                data-testid={`loop-add-step-${node.id}`}
                onMouseDown={(event) => {
                  event.stopPropagation();
                }}
                onClick={(event) => {
                  event.stopPropagation();
                  onAddStepInsideLoop(node.id);
                }}
                className="nodrag nopan inline-flex cursor-pointer items-center gap-1 rounded-md border border-violet-400/50 bg-violet-500/20 px-2 py-0.5 text-[11px] font-medium leading-4 text-violet-100 transition-colors hover:border-violet-300 hover:bg-violet-500/35 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-violet-400"
              >
                <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
                <span>Add Step</span>
              </button>
            ) : null}
          </div>
        </div>

        {/* Policy Breaker Metadata Strip */}
        {policy !== null ? (
          <div className="flex flex-wrap items-center gap-1.5 border-t border-slate-800/80 pt-2 text-[11px]">
            <Badge tone="accent" testId={`loop-max-iters-${node.id}`}>
              <span className="font-mono tabular-nums">
                max {String(policy.max_iterations)}{' '}
                {policy.max_iterations === 1 ? 'iter' : 'iters'}
              </span>
            </Badge>
            <Badge tone="neutral" testId={`loop-timeout-${node.id}`}>
              <Clock
                className="h-3 w-3 shrink-0 text-slate-400"
                aria-hidden="true"
              />
              <span className="font-mono tabular-nums">{timeoutText}</span>
            </Badge>
            <span
              data-testid={`loop-token-budget-${node.id}`}
              className="inline-flex items-center rounded-full border border-slate-800 bg-slate-950/75 px-2 py-0.5 font-mono text-[10px] leading-4 text-slate-300"
            >
              {tokenBudgetText}
            </span>
            <span
              data-testid={`loop-predicate-count-${node.id}`}
              className="inline-flex items-center rounded-full border border-slate-800 bg-slate-950/75 px-2 py-0.5 font-mono text-[10px] leading-4 text-slate-300"
            >
              {String(predicateCount)}{' '}
              {predicateCount === 1 ? 'predicate' : 'predicates'}
            </span>
            <Badge
              tone={policy.break_on_quota_warning ? 'warning' : 'neutral'}
              testId={`loop-quota-warn-policy-${node.id}`}
            >
              <Shield className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
              <span>
                {policy.break_on_quota_warning
                  ? 'Break on quota warn'
                  : 'Quota warn: continue'}
              </span>
            </Badge>
            {firstPredicate !== undefined ? (
              <span
                data-testid={`loop-predicate-preview-${node.id}`}
                title={formatPredicateSummary(firstPredicate)}
                className="max-w-[200px] truncate rounded border border-slate-800 bg-slate-950/70 px-1.5 py-0.5 font-mono text-[10px] leading-4 text-slate-400"
              >
                {formatPredicateSummary(firstPredicate)}
              </span>
            ) : null}
            {activeBreakGuards.length > 0 ? (
              <span
                data-testid={`loop-guards-summary-${node.id}`}
                className="text-[10px] text-zinc-400"
              >
                {`Guards: ${activeBreakGuards.join(' · ')}`}
              </span>
            ) : null}
          </div>
        ) : (
          <p className="border-t border-slate-800/80 pt-1.5 text-xs text-rose-300">
            Mismatched node kind for LoopController plugin.
          </p>
        )}

        {trimmedError.length > 0 ? (
          <p
            data-testid={`node-error-${node.id}`}
            title={trimmedError}
            className="truncate rounded border border-rose-500/40 bg-rose-950/40 px-2 py-1 font-mono text-[10px] text-rose-300"
          >
            {trimmedError}
          </p>
        ) : null}
      </header>

      {/* Recessed Execution Grid & Edge Handle Rails */}
      <div className="relative flex min-h-[200px] flex-1">
        <div
          data-testid={`loop-package-grid-${node.id}`}
          style={LOOP_GRID_STYLE}
          className="prometheon-loop-grid relative flex-1 overflow-hidden rounded-b-2xl bg-[#0a100f]/75 shadow-inner"
        >
          {/* Top-left grid HUD chip */}
          <div className="pointer-events-none absolute top-2.5 left-3 z-10 inline-flex items-center gap-1.5 rounded border border-emerald-500/25 bg-[#0d1514]/85 px-2 py-0.5 font-mono text-[10px] tracking-wider text-emerald-300/80">
            <span
              aria-hidden="true"
              className="h-1.5 w-1.5 rounded-full bg-emerald-400/80"
            />
            <span>LOOP EXECUTION GRID • 20px</span>
          </div>

          {/* Empty-grid hint when no steps are packaged */}
          {stepCount === 0 ? (
            <div
              data-testid={`loop-empty-grid-hint-${node.id}`}
              className="pointer-events-none absolute inset-0 flex items-center justify-center px-16 py-10"
            >
              <div className="max-w-sm rounded-xl border border-dashed border-emerald-500/30 bg-[#0d1514]/85 px-4 py-3 text-center text-xs leading-relaxed text-zinc-400">
                No steps packaged in this loop yet — click + Add Step or wire
                continue → Harness → feedback
              </div>
            </div>
          ) : null}

          {/* Bottom-left LoopBack feedback indicator chip */}
          <div className="pointer-events-none absolute bottom-2.5 left-3 z-10 inline-flex items-center gap-1.5 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-0.5 font-mono text-[10px] tracking-wide text-amber-300/90">
            <CornerDownLeft
              className="h-3 w-3 shrink-0"
              aria-hidden="true"
            />
            <span>LoopBack → feedback</span>
          </div>
        </div>

        {/* Outer Left Input Handles */}
        {positionedInputs.map(({ port, topPercent }) => {
          const portStyle = getInputPortStyle(port);
          return (
            <div
              key={port.id}
              data-testid={`port-row-in-${port.id}`}
              style={{ top: `${String(topPercent)}%` }}
              className="pointer-events-none absolute left-0 z-20 flex -translate-y-1/2 items-center"
            >
              <Handle
                type="target"
                position={Position.Left}
                id={port.id}
                className={joinClassNames(
                  '!pointer-events-auto !h-3 !w-3',
                  portStyle.handleClass,
                )}
              />
              <span
                data-port-type={port.data_type}
                data-direction="Input"
                data-loop-feedback={port.is_loop_feedback ? 'true' : 'false'}
                className={joinClassNames(
                  'ml-3 inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-[11px] font-medium leading-4 shadow-sm backdrop-blur-xs',
                  portStyle.pillClass,
                )}
              >
                <span
                  aria-hidden="true"
                  className={joinClassNames(
                    'h-1.5 w-1.5 shrink-0 rounded-full',
                    portStyle.dotClass,
                  )}
                />
                <span className="whitespace-nowrap">{port.label}</span>
                {port.is_loop_feedback ? (
                  <span className="rounded border border-amber-400/50 bg-amber-500/20 px-1 font-mono text-[9px] uppercase tracking-wider text-amber-300">
                    Loop
                  </span>
                ) : null}
              </span>
            </div>
          );
        })}

        {/* Outer Right Output Handles */}
        {positionedOutputs.map(({ port, topPercent }) => {
          const portStyle = getOutputPortStyle(port);
          return (
            <div
              key={port.id}
              data-testid={`port-row-out-${port.id}`}
              style={{ top: `${String(topPercent)}%` }}
              className="pointer-events-none absolute right-0 z-20 flex -translate-y-1/2 items-center justify-end"
            >
              <span
                data-port-type={port.data_type}
                data-direction="Output"
                data-loop-feedback={port.is_loop_feedback ? 'true' : 'false'}
                className={joinClassNames(
                  'mr-3 inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-[11px] font-medium leading-4 shadow-sm backdrop-blur-xs',
                  portStyle.pillClass,
                )}
              >
                <span className="whitespace-nowrap">{port.label}</span>
                <span
                  aria-hidden="true"
                  className={joinClassNames(
                    'h-1.5 w-1.5 shrink-0 rounded-full',
                    portStyle.dotClass,
                  )}
                />
              </span>
              <Handle
                type="source"
                position={Position.Right}
                id={port.id}
                className={joinClassNames(
                  '!pointer-events-auto !h-3 !w-3',
                  portStyle.handleClass,
                )}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}
