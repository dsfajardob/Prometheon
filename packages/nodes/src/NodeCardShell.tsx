import type { ReactElement, ReactNode } from 'react';
import type {
  FlowNode,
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
import { Handle, Position, useStore } from '@xyflow/react';
import { joinClassNames } from './classNames';
import {
  extractQuotaUiProps,
  formatBreakReason,
  getBreakReasonTone,
} from './telemetry';

export type ZoomDetailTier = 'far' | 'middle' | 'near';

export function resolveZoomDetailTier(zoom: number): ZoomDetailTier {
  if (!Number.isFinite(zoom)) return 'near';
  if (zoom < 0.55) return 'far';
  if (zoom < 0.9) return 'middle';
  return 'near';
}

export function useZoomDetailTier(): ZoomDetailTier {
  return useStore((state) => resolveZoomDetailTier(state.transform[2]));
}

export function isNodeCardDisabled(node: FlowNode): boolean {
  if ('Start' in node.kind || 'End' in node.kind) return false;
  if (node.ui_meta?.enabled === false || node.ui_meta?.override_patch?.enabled === false) {
    return true;
  }
  return 'Agent' in node.kind && node.kind.Agent.overrides?.enabled === false;
}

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
  readonly footerSlot?: ReactNode | undefined;
  readonly node?: FlowNode | undefined;
  readonly disabled?: boolean | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly middleSlot?: ReactNode | undefined;
  /** What a running node does now, from its live picture; missing: nothing live to show. */
  readonly live?: NodeCardLive | undefined;
}

/** The live state of a running node, as plain values from the host. */
export interface NodeCardLive {
  /** The state in words; `null`: not known, nothing is shown. */
  readonly stateLabel: string | null;
  /** How far the tightest limit is used, 0 to 1; `null`: no ring. */
  readonly limitRatio: number | null;
  /** Which limit the ring is about, in words (`Time limit`). */
  readonly limitLabel: string;
}

// From this share of a limit the ring warns, and from the second it reads as reached.
const LIMIT_RING_WARNING_RATIO = 0.8;
const LIMIT_RING_ERROR_RATIO = 0.95;

/** A small ring that fills as the tightest limit of a running agent is used. */
export function LimitRing(props: { readonly ratio: number; readonly label: string; readonly testId?: string | undefined }): ReactElement {
  const used = Math.min(1, Math.max(0, props.ratio));
  const tone = used >= LIMIT_RING_ERROR_RATIO ? 'error' : used >= LIMIT_RING_WARNING_RATIO ? 'warning' : 'calm';
  const title = `${props.label}: ${String(Math.round(used * 100))}% used`;
  return (
    <svg
      viewBox="0 0 16 16" role="img" aria-label={title} data-limit-tone={tone}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={joinClassNames('size-2 shrink-0 -rotate-90', tone === 'error' ? 'text-status-error' : tone === 'warning' ? 'text-status-warning' : 'text-muted-foreground')}
    >
      <title>{title}</title>
      <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity={0.25} strokeWidth={4} />
      <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth={4} pathLength={100} strokeDasharray={`${String(used * 100)} 100`} />
    </svg>
  );
}

interface StatusDotPresentation {
  readonly dotClass: string;
  readonly pulse: boolean;
}

function getQuotaBorderOverride(
  quotaKind: UiQuotaKind | undefined,
): string | null {
  if (quotaKind === undefined) {
    return null;
  }
  switch (quotaKind) {
    case 'Exhausted':
      return 'border-status-error/65';
    case 'Warning':
      return 'border-status-warning/60';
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
      return 'border-border border-l-[3px] border-l-status-error';
    case 'RolledBack':
      return 'border-border border-l-[3px] border-l-status-warning';
    case 'Running':
      return quotaKind === 'Exhausted'
        ? 'border-border border-l-[3px] border-l-status-error'
        : quotaKind === 'Warning'
          ? 'border-border border-l-[3px] border-l-status-warning'
          : 'border-status-running/55 border-l-[3px] border-l-status-running';
    case 'Succeeded':
      return quotaKind === 'Warning'
        ? 'border-border border-l-[3px] border-l-status-warning'
        : 'border-border border-l-[3px] border-l-status-success';
    case 'Pending':
    case 'Skipped':
    case 'Cancelled':
      return (
        getQuotaBorderOverride(quotaKind) ??
        'border-border hover:border-border-strong'
      );
    default:
      return status satisfies never;
  }
}

function getStatusDotPresentation(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): StatusDotPresentation {
  if (status === 'Failed' || quotaKind === 'Exhausted') {
    return { dotClass: 'bg-status-error', pulse: false };
  }
  if (status === 'RolledBack' || quotaKind === 'Warning') {
    return { dotClass: 'bg-status-warning', pulse: false };
  }
  if (status === 'Running') {
    return { dotClass: 'bg-status-running', pulse: true };
  }
  if (status === 'Succeeded') {
    return { dotClass: 'bg-status-success', pulse: false };
  }
  return { dotClass: 'bg-status-idle', pulse: false };
}

function computePortTopPercent(index: number, count: number): number {
  if (count <= 1) {
    return 50;
  }
  return Math.round((22 + (index / (count - 1)) * 56) * 10) / 10;
}

function renderInputMicroHandle(
  nodeId: NodeId,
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
      className="pointer-events-none absolute left-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center"
    >
      <Handle
        type="target"
        position={Position.Left}
        id={port.id}
        title={portTitle}
        data-port-type={port.data_type}
        data-port-direction="Input"
        data-port-node-id={nodeId}
        data-port-id={port.id}
        {...(port.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
        className="prometheon-port-handle !pointer-events-auto"
      />
      <span className="sr-only">{portTitle}</span>
    </div>
  );
}

function renderOutputMicroHandle(
  nodeId: NodeId,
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
      className="pointer-events-none absolute right-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center justify-end"
    >
      <Handle
        type="source"
        position={Position.Right}
        id={port.id}
        title={portTitle}
        data-port-type={port.data_type}
        data-port-direction="Output"
        data-port-node-id={nodeId}
        data-port-id={port.id}
        {...(port.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
        className="prometheon-port-handle !pointer-events-auto"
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
    widthClass,
    minHeightClass,
    agentId,
    headerRight,
    footerSlot,
    node,
    disabled,
    zoomTier = 'near',
    middleSlot,
    live,
  } = props;

  const isDisabled =
    disabled ?? (node !== undefined ? isNodeCardDisabled(node) : false);

  const quotaUi =
    runtime !== undefined
      ? extractQuotaUiProps(runtime.quotaStatus)
      : undefined;

  const statusBorder =
    runtime !== undefined
      ? getStatusBorderClass(runtime.status, quotaUi?.kind)
      : 'border-border hover:border-border-strong';

  const borderClass = selected ? 'border-primary' : statusBorder;
  const statusDot = getStatusDotPresentation(runtime?.status, quotaUi?.kind);

  const trimmedError =
    runtime !== undefined && runtime.error !== null
      ? runtime.error.trim()
      : '';

  const trimmedAgentId = agentId?.trim() ?? '';

  const totalTokens =
    runtime !== undefined
      ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
      : 0;
  const compactTokensLabel =
    totalTokens >= 1000
      ? `${(totalTokens / 1000).toFixed(1)}k`
      : totalTokens > 0
        ? String(totalTokens)
        : null;

  return (
    <div
      data-node-id={nodeId}
      data-node-kind={kindLabel}
      data-selected={selected ? 'true' : 'false'}
      data-disabled={isDisabled ? 'true' : 'false'}
      data-zoom-tier={zoomTier}
      data-testid={testId ?? `node-card-${nodeId}`}
      {...(trimmedAgentId.length > 0 ? { 'data-agent-id': trimmedAgentId } : {})}
      className={joinClassNames(
        'prometheon-node-card relative flex flex-col justify-between gap-1 rounded-xl border px-3 py-2 text-card-foreground shadow-2xs transition-[border-color,box-shadow,background-color]',
        isDisabled ? 'opacity-60 bg-muted/60 border-dashed' : 'bg-card',
        widthClass ?? 'w-[212px]',
        zoomTier === 'far' ? 'min-h-[42px]' : (minHeightClass ?? 'min-h-[82px]'),
        borderClass,
      )}
    >
      {inputs.map((port, index) => renderInputMicroHandle(nodeId, port, index, inputs.length))}
      {outputs.map((port, index) => renderOutputMicroHandle(nodeId, port, index, outputs.length))}

      <header className="flex min-w-0 items-center justify-between gap-1.5">
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <span
            aria-hidden="true"
            data-accent={accentClass.length > 0 ? 'true' : undefined}
            className="flex h-3.5 w-3.5 shrink-0 items-center justify-center text-muted-foreground"
          >
            {icon}
          </span>
          <span title={title} className="truncate text-xs font-semibold leading-4 tracking-tight text-card-foreground">
            {title}
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {isDisabled ? (
            <Badge tone="neutral" testId={`node-card-disabled-badge-${nodeId}`} className="px-1.5 py-0 text-[11px]">
              Disabled
            </Badge>
          ) : null}
          {zoomTier !== 'far' && compactTokensLabel !== null ? (
            <span className="font-mono text-[11px] leading-none tabular-nums text-muted-foreground">
              {compactTokensLabel}
            </span>
          ) : null}
          {zoomTier !== 'far' ? headerRight : null}
          {zoomTier !== 'far' && live?.stateLabel != null ? (
            <span data-testid={`node-live-state-${nodeId}`} title={live.stateLabel} className="max-w-[88px] truncate text-[11px] leading-none text-muted-foreground">
              {live.stateLabel}
            </span>
          ) : null}
          {live?.limitRatio != null ? <LimitRing ratio={live.limitRatio} label={live.limitLabel} testId={`node-limit-ring-${nodeId}`} /> : null}
          <span
            aria-hidden="true"
            data-testid={`node-status-dot-${nodeId}`}
            className={joinClassNames(
              'size-[7px] shrink-0 rounded-full',
              statusDot.dotClass,
              statusDot.pulse ? 'ring-2 ring-status-running/30 animate-pulse' : '',
            )}
          />
        </div>
      </header>

      {zoomTier === 'middle' ? (
        <div data-testid={`node-middle-summary-${nodeId}`} className="min-w-0 text-[11px] leading-4 text-muted-foreground">
          {middleSlot ?? <Badge tone={kindBadgeTone} className="px-1.5 py-0 text-[11px]">{kindLabel}</Badge>}
        </div>
      ) : null}

      {zoomTier === 'near' ? (
        <>
          <div className="min-w-0 text-[11px] leading-4 text-muted-foreground">{children}</div>
          {runtime !== undefined ? (
            <>
              {trimmedError.length > 0 ? (
                <p data-testid={`node-error-${nodeId}`} title={trimmedError} className="w-full truncate font-mono text-[11px] leading-4 text-status-error">
                  {trimmedError}
                </p>
              ) : null}
              <div data-testid={`node-telemetry-${nodeId}`} className="sr-only">
                <NodeStatusBadge status={runtime.status} testId={`node-status-${nodeId}`} />
                <span data-testid={`node-iteration-${nodeId}`}>
                  {maxIterations !== undefined ? `iter ${String(runtime.iteration)} / ${String(maxIterations)}` : `iter ${String(runtime.iteration)}`}
                </span>
                <TokenChip inputTokens={runtime.tokenUsage.input_tokens} outputTokens={runtime.tokenUsage.output_tokens} compact testId={`node-tokens-${nodeId}`} />
                {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
                  <QuotaStatusBadge kind={quotaUi.kind} testId={`node-quota-${nodeId}`} {...(quotaUi.detail !== undefined ? { detail: quotaUi.detail } : {})} />
                ) : null}
                {runtime.breakReason !== null ? (
                  <Badge tone={getBreakReasonTone(runtime.breakReason)} testId={`node-break-reason-${nodeId}`}>
                    {formatBreakReason(runtime.breakReason)}
                  </Badge>
                ) : null}
              </div>
            </>
          ) : null}
          {footerSlot !== undefined ? (
            <div className="nodrag nopan border-t border-border/70 pt-1">{footerSlot}</div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
