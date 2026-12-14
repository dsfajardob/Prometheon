import type { ReactElement, ReactNode } from 'react';
import type {
  NodeId,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
} from '@prometheon/contracts';
import {
  Badge,
  NodeStatusBadge,
  QuotaStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import type { BadgeTone, UiQuotaKind } from '@prometheon/ui';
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
  readonly widthClass?: string | undefined;
  readonly minHeightClass?: string | undefined;
  readonly agentId?: string | null | undefined;
  readonly headerRight?: ReactNode | undefined;
}

function getQuotaBorderOverride(
  quotaKind: UiQuotaKind | undefined,
): string | null {
  if (quotaKind === undefined) {
    return null;
  }
  switch (quotaKind) {
    case 'Exhausted':
      return 'border-rose-500/50';
    case 'Warning':
      return 'border-amber-500/45';
    case 'Healthy':
      return null;
    default:
      return quotaKind satisfies never;
  }
}

function getStatusBorderClass(
  status: NodeRunStatus,
  quotaKind: UiQuotaKind | undefined,
): string {
  switch (status) {
    case 'Failed':
    case 'RolledBack':
      return 'border-rose-500/50';
    case 'Running':
      return getQuotaBorderOverride(quotaKind) ?? 'border-sky-500/45';
    case 'Succeeded':
      return getQuotaBorderOverride(quotaKind) ?? 'border-emerald-500/35';
    case 'Pending':
    case 'Skipped':
    case 'Cancelled':
      return (
        getQuotaBorderOverride(quotaKind) ??
        'border-zinc-800/95 hover:border-zinc-700'
      );
    default:
      return status satisfies never;
  }
}

function computePortTopPercent(index: number, count: number): number {
  if (count <= 1) {
    return 50;
  }
  return Math.round((22 + (index / (count - 1)) * 56) * 10) / 10;
}

function renderInputMicroHandle(
  port: PortSpec,
  index: number,
  count: number,
): ReactElement {
  const portTitle = `${port.label} (${port.data_type})`;
  const topPercent = computePortTopPercent(index, count);

  return (
    <div
      key={port.id}
      data-testid={`port-row-in-${port.id}`}
      style={{ top: `${String(topPercent)}%` }}
      className="pointer-events-none absolute left-0 z-20 flex h-2 w-2 -translate-y-1/2 items-center"
    >
      <Handle
        type="target"
        position={Position.Left}
        id={port.id}
        title={portTitle}
        className={joinClassNames(
          '!pointer-events-auto !h-1.5 !w-1.5 !min-h-0 !min-w-0 !border !border-zinc-950 transition-transform hover:!scale-150',
          port.is_loop_feedback
            ? '!bg-amber-400 hover:!bg-amber-300'
            : '!bg-zinc-500 hover:!bg-zinc-200',
        )}
      />
      <span className="sr-only">{portTitle}</span>
    </div>
  );
}

function renderOutputMicroHandle(
  port: PortSpec,
  index: number,
  count: number,
): ReactElement {
  const portTitle = `${port.label} (${port.data_type})`;
  const topPercent = computePortTopPercent(index, count);

  return (
    <div
      key={port.id}
      data-testid={`port-row-out-${port.id}`}
      style={{ top: `${String(topPercent)}%` }}
      className="pointer-events-none absolute right-0 z-20 flex h-2 w-2 -translate-y-1/2 items-center justify-end"
    >
      <Handle
        type="source"
        position={Position.Right}
        id={port.id}
        title={portTitle}
        className={joinClassNames(
          '!pointer-events-auto !h-1.5 !w-1.5 !min-h-0 !min-w-0 !border !border-zinc-950 transition-transform hover:!scale-150',
          port.is_loop_feedback
            ? '!bg-amber-400 hover:!bg-amber-300'
            : '!bg-zinc-500 hover:!bg-zinc-200',
        )}
      />
      <span className="sr-only">{portTitle}</span>
    </div>
  );
}

export function NodeCardShell(props: NodeCardShellProps): ReactElement {
  const {
    nodeId,
    title,
    kindLabel,
    accentClass,
    icon,
    selected,
    runtime,
    inputs,
    outputs,
    maxIterations,
    children,
    testId,
    widthClass,
    minHeightClass,
    agentId,
    headerRight,
  } = props;

  const quotaUi =
    runtime !== undefined
      ? extractQuotaUiProps(runtime.quotaStatus)
      : undefined;

  const borderClass = selected
    ? 'border-zinc-400 ring-1 ring-zinc-400/25 shadow-[0_8px_24px_rgba(0,0,0,0.55)]'
    : runtime !== undefined
      ? getStatusBorderClass(runtime.status, quotaUi?.kind)
      : 'border-zinc-800/95 hover:border-zinc-700';

  const trimmedError =
    runtime !== undefined && runtime.error !== null
      ? runtime.error.trim()
      : '';

  const trimmedAgentId = agentId?.trim() ?? '';

  return (
    <div
      data-node-id={nodeId}
      data-node-kind={kindLabel}
      data-selected={selected ? 'true' : 'false'}
      data-testid={testId ?? `node-card-${nodeId}`}
      {...(trimmedAgentId.length > 0 ? { 'data-agent-id': trimmedAgentId } : {})}
      className={joinClassNames(
        'relative flex flex-col justify-between gap-1 rounded-xl border bg-[#16171c] px-2.5 py-2 text-zinc-100 shadow-[0_6px_18px_rgba(0,0,0,0.4)] transition-colors',
        widthClass ?? 'w-[212px]',
        minHeightClass ?? 'min-h-[88px]',
        borderClass,
      )}
    >
      {inputs.map((port, index) =>
        renderInputMicroHandle(port, index, inputs.length),
      )}
      {outputs.map((port, index) =>
        renderOutputMicroHandle(port, index, outputs.length),
      )}

      <header className="flex min-w-0 items-center justify-between gap-1.5">
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <span
            aria-hidden="true"
            className={joinClassNames(
              'flex h-4 w-4 shrink-0 items-center justify-center rounded border',
              accentClass,
            )}
          >
            {icon}
          </span>
          <span
            title={title}
            className="truncate text-xs font-semibold leading-4 tracking-tight text-zinc-100"
          >
            {title}
          </span>
        </div>
        {headerRight !== undefined ? (
          headerRight
        ) : runtime?.status === 'Succeeded' ? (
          <span
            aria-hidden="true"
            className="shrink-0 text-[11px] font-semibold leading-none text-emerald-400"
          >
            ✓
          </span>
        ) : null}
      </header>

      <div className="min-w-0 text-[10px] leading-4 text-zinc-400">
        {children}
      </div>

      {runtime !== undefined ? (
        <div
          data-testid={`node-telemetry-${nodeId}`}
          className="flex flex-wrap items-center gap-1 pt-0.5 text-[10px] leading-4"
        >
          <NodeStatusBadge
            status={runtime.status}
            testId={`node-status-${nodeId}`}
          />
          <span
            data-testid={`node-iteration-${nodeId}`}
            className="rounded border border-zinc-800/90 bg-[#101116] px-1 py-0 font-mono text-[9px] leading-4 tabular-nums text-zinc-400"
          >
            {maxIterations !== undefined
              ? `iter ${String(runtime.iteration)} / ${String(maxIterations)}`
              : `iter ${String(runtime.iteration)}`}
          </span>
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
              className="px-1.5 py-0 text-[9px] leading-4"
            >
              {formatBreakReason(runtime.breakReason)}
            </Badge>
          ) : null}
          {trimmedError.length > 0 ? (
            <p
              data-testid={`node-error-${nodeId}`}
              title={trimmedError}
              className="w-full truncate font-mono text-[10px] leading-3.5 text-rose-300"
            >
              {trimmedError}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
