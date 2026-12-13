import type { ReactElement, ReactNode } from 'react';
import type {
  NodeId,
  NodeRunStatus,
  NodeRuntimeState,
  PortDataType,
  PortSpec,
} from '@prometheon/contracts';
import {
  Badge,
  NodeStatusBadge,
  PortPill,
  QuotaStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import { joinClassNames } from './classNames';
import {
  extractQuotaUiProps,
  formatBreakReason,
  getBreakReasonTone,
} from './telemetry';

export interface NodeCardShellProps {
  readonly nodeId: NodeId;
  readonly title: string;
  readonly kindLabel: string;
  readonly kindBadgeTone: BadgeTone;
  readonly accentClass: string;
  readonly icon: ReactNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  readonly maxIterations?: number;
  readonly children: ReactNode;
  readonly testId?: string;
}

function getStatusBorderClass(status: NodeRunStatus): string {
  switch (status) {
    case 'Pending':
    case 'Skipped':
    case 'Cancelled':
      return 'border-slate-700/90 hover:border-slate-600';
    case 'Running':
      return 'border-cyan-500/75';
    case 'Succeeded':
      return 'border-emerald-500/55';
    case 'Failed':
      return 'border-rose-500/75';
    case 'RolledBack':
      return 'border-amber-500/75';
    default:
      return status satisfies never;
  }
}

function getHandleColorClass(
  dataType: PortDataType,
  isLoopFeedback: boolean,
): string {
  if (isLoopFeedback) {
    return '!bg-amber-400';
  }
  switch (dataType) {
    case 'Text':
      return '!bg-sky-400';
    case 'Json':
      return '!bg-violet-400';
    case 'Asset':
      return '!bg-emerald-400';
    case 'Workspace':
      return '!bg-amber-400';
    case 'Any':
      return '!bg-slate-400';
    default:
      return dataType satisfies never;
  }
}

export function NodeCardShell(props: NodeCardShellProps): ReactElement {
  const {
    nodeId,
    title,
    kindLabel,
    kindBadgeTone,
    accentClass,
    icon,
    selected,
    runtime,
    inputs,
    outputs,
    maxIterations,
    children,
    testId,
  } = props;

  const borderClass = selected
    ? 'border-cyan-400 ring-2 ring-cyan-400/35'
    : runtime !== undefined
      ? getStatusBorderClass(runtime.status)
      : 'border-slate-700/90 hover:border-slate-600';

  const quotaUi =
    runtime !== undefined
      ? extractQuotaUiProps(runtime.quotaStatus)
      : undefined;

  const trimmedError =
    runtime !== undefined && runtime.error !== null
      ? runtime.error.trim()
      : '';

  return (
    <div
      data-node-id={nodeId}
      data-selected={selected ? 'true' : 'false'}
      data-testid={testId ?? `node-card-${nodeId}`}
      className={joinClassNames(
        'min-w-[270px] max-w-[320px] rounded-xl border bg-slate-900/95 text-slate-100 shadow-lg transition-colors',
        borderClass,
      )}
    >
      <header className="flex items-start justify-between gap-2 border-b border-slate-800/90 px-3 py-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <span
            aria-hidden="true"
            className={joinClassNames(
              'flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border',
              accentClass,
            )}
          >
            {icon}
          </span>
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-semibold leading-5 tracking-tight text-slate-100">
              {title}
            </div>
            <div className="mt-0.5 flex items-center gap-1.5">
              <Badge tone={kindBadgeTone}>{kindLabel}</Badge>
            </div>
          </div>
        </div>
        {runtime !== undefined ? (
          <div className="shrink-0 pt-0.5">
            <NodeStatusBadge
              status={runtime.status}
              testId={`node-status-${nodeId}`}
            />
          </div>
        ) : null}
      </header>

      <div className="px-3 py-2.5 text-xs text-slate-300">{children}</div>

      {runtime !== undefined ? (
        <div
          data-testid={`node-telemetry-${nodeId}`}
          className="flex flex-wrap items-center gap-1.5 border-t border-slate-800/80 bg-slate-950/50 px-3 py-2"
        >
          <Badge tone="neutral" testId={`node-iteration-${nodeId}`}>
            <span className="font-mono tabular-nums">
              {maxIterations !== undefined
                ? `iter ${String(runtime.iteration)} / ${String(maxIterations)}`
                : `iter ${String(runtime.iteration)}`}
            </span>
          </Badge>
          <TokenChip
            inputTokens={runtime.tokenUsage.input_tokens}
            outputTokens={runtime.tokenUsage.output_tokens}
            compact
            testId={`node-tokens-${nodeId}`}
          />
          {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
            <QuotaStatusBadge
              kind={quotaUi.kind}
              testId={`node-quota-${nodeId}`}
              {...(quotaUi.detail !== undefined
                ? { detail: quotaUi.detail }
                : {})}
            />
          ) : null}
          {runtime.breakReason !== null ? (
            <Badge
              tone={getBreakReasonTone(runtime.breakReason)}
              testId={`node-break-reason-${nodeId}`}
            >
              {formatBreakReason(runtime.breakReason)}
            </Badge>
          ) : null}
          {trimmedError.length > 0 ? (
            <p
              data-testid={`node-error-${nodeId}`}
              title={trimmedError}
              className="w-full truncate font-mono text-[11px] text-rose-300"
            >
              {trimmedError}
            </p>
          ) : null}
        </div>
      ) : null}

      {inputs.length > 0 || outputs.length > 0 ? (
        <div className="space-y-1.5 border-t border-slate-800/80 py-2">
          {inputs.length > 0 ? (
            <div className="space-y-1">
              {inputs.map((port) => (
                <div
                  key={port.id}
                  data-testid={`port-row-in-${port.id}`}
                  className="relative flex items-center justify-start px-3 py-0.5"
                >
                  <Handle
                    type="target"
                    position={Position.Left}
                    id={port.id}
                    className={joinClassNames(
                      '!h-2.5 !w-2.5 !border-2 !border-slate-950',
                      getHandleColorClass(
                        port.data_type,
                        port.is_loop_feedback,
                      ),
                    )}
                  />
                  <PortPill
                    label={port.label}
                    dataType={port.data_type}
                    direction="Input"
                    isLoopFeedback={port.is_loop_feedback}
                  />
                </div>
              ))}
            </div>
          ) : null}
          {outputs.length > 0 ? (
            <div className="space-y-1">
              {outputs.map((port) => (
                <div
                  key={port.id}
                  data-testid={`port-row-out-${port.id}`}
                  className="relative flex items-center justify-end px-3 py-0.5"
                >
                  <PortPill
                    label={port.label}
                    dataType={port.data_type}
                    direction="Output"
                    isLoopFeedback={port.is_loop_feedback}
                  />
                  <Handle
                    type="source"
                    position={Position.Right}
                    id={port.id}
                    className={joinClassNames(
                      '!h-2.5 !w-2.5 !border-2 !border-slate-950',
                      getHandleColorClass(
                        port.data_type,
                        port.is_loop_feedback,
                      ),
                    )}
                  />
                </div>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
