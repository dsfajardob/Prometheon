import type { ReactElement, ReactNode } from 'react';
import type {
  NodeId,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
  ThemePartKind,
  ThemePartVariant,
  ThemeSlotValues,
  ThemeStatusName,
} from '@prometheon/contracts';
import {
  Badge,
  NodeStatusBadge,
  QuotaStatusBadge,
  StatusIndicator,
  TokenChip,
  part,
} from '@prometheon/ui';
import type { BadgeTone, StatusShape, UiQuotaKind } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import {
  extractQuotaUiProps,
  formatBreakReason,
  getBreakReasonTone,
} from '../telemetry';
import type { ZoomDetailTier } from '../NodeCardShell';

export interface NodeCardFrameProps {
  readonly nodeId: NodeId;
  readonly title: string;
  readonly kindLabel: string;
  readonly kindBadgeTone: BadgeTone;
  readonly accentClass: string;
  readonly icon: ReactNode;
  readonly selected: boolean;
  readonly isDisabled: boolean;
  readonly dragging: boolean;
  readonly partKind: ThemePartKind<'node-card'> | undefined;
  readonly partStatus: ThemeStatusName;
  readonly portShape: ThemePartVariant<'port'>;
  readonly portsPlace?: ThemeSlotValues['node.ports'] | undefined;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  readonly maxIterations: number | undefined;
  readonly children: ReactNode;
  readonly testId: string | undefined;
  readonly widthClass: string | undefined;
  readonly minHeightClass: string | undefined;
  readonly trimmedAgentId: string;
  readonly headerRight: ReactNode | undefined;
  readonly footerSlot: ReactNode | undefined;
  readonly zoomTier: ZoomDetailTier;
  readonly middleSlot: ReactNode | undefined;
}

export interface StatusDotPresentation {
  readonly dotClass: string;
  readonly pulse: boolean;
}

export function getQuotaBorderOverride(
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

export function getStatusBorderClass(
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

/** Outer 1px border for the banner card so the top header band spans cleanly edge-to-edge. */
export function getBannerOuterBorderClass(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): string {
  if (status === undefined) {
    return 'border-border hover:border-border-strong';
  }
  switch (status) {
    case 'Running':
      return quotaKind === 'Exhausted'
        ? 'border-status-error/65'
        : quotaKind === 'Warning'
          ? 'border-status-warning/60'
          : 'border-status-running/55';
    case 'Failed':
    case 'RolledBack':
    case 'Succeeded':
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

/** 2px semantic run-status rule drawn directly under the banner card header band. */
export function getBannerStatusRuleClass(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): string {
  if (status === 'Failed' || quotaKind === 'Exhausted') {
    return 'border-b-status-error';
  }
  if (status === 'RolledBack' || quotaKind === 'Warning') {
    return 'border-b-status-warning';
  }
  if (status === 'Running') {
    return 'border-b-status-running';
  }
  if (status === 'Succeeded') {
    return 'border-b-status-success';
  }
  return 'border-b-border';
}

export function resolveNodeStatusShape(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): StatusShape {
  if (status === 'Failed' || quotaKind === 'Exhausted') {
    return 'failed';
  }
  if (status === 'RolledBack' || quotaKind === 'Warning') {
    return 'blocked';
  }
  if (status === 'Running') {
    return 'running';
  }
  if (status === 'Succeeded') {
    return 'done';
  }
  if (status === 'Skipped' || status === 'Cancelled') {
    return 'skipped';
  }
  return 'idle';
}

export function getStatusDotPresentation(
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

export function formatCompactTokens(runtime: NodeRuntimeState | undefined): string | null {
  const totalTokens =
    runtime !== undefined
      ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
      : 0;
  if (totalTokens >= 1000) {
    return `${(totalTokens / 1000).toFixed(1)}k`;
  }
  return totalTokens > 0 ? String(totalTokens) : null;
}

export function resolveNodeCardBoxClasses(
  widthClass: string | undefined,
  minHeightClass: string | undefined,
  zoomTier: ZoomDetailTier,
  isDisabled: boolean,
): string {
  return joinClassNames(
    isDisabled ? 'opacity-60 bg-muted/60 border-dashed' : 'bg-card',
    widthClass ?? 'w-[212px]',
    zoomTier === 'far' ? 'min-h-[42px]' : (minHeightClass ?? 'min-h-[82px]'),
  );
}

export function resolveNodeCardDataProps(
  frame: NodeCardFrameProps,
  variant: ThemePartVariant<'node-card'>,
): Record<string, string | undefined> {
  return {
    ...part('node-card', {
      variant,
      kind: frame.partKind,
      state: {
        selected: frame.selected,
        disabled: frame.isDisabled,
        dragging: frame.dragging,
      },
      status: frame.partStatus,
    }),
    'data-node-id': frame.nodeId,
    'data-node-kind': frame.kindLabel,
    'data-selected': frame.selected ? 'true' : 'false',
    'data-disabled': frame.isDisabled ? 'true' : 'false',
    'data-zoom-tier': frame.zoomTier,
    'data-testid': frame.testId ?? `node-card-${frame.nodeId}`,
    ...(frame.trimmedAgentId.length > 0 ? { 'data-agent-id': frame.trimmedAgentId } : {}),
  };
}

export {
  NodeCardPorts,
  PORT_HIT_BOX_STYLE,
  computeFootInputLeftPercent,
  computeFootOutputRightPercent,
  computeFootPortOffsetPercent,
  computePortTopPercent,
  renderInputMicroHandle,
  renderOutputMicroHandle,
  resolvePortPlacement,
} from './ports';
export type { NodePortsPlace, PortPlacementSpec } from './ports';

export function NodeCardHeaderContent(props: {
  readonly frame: NodeCardFrameProps;
  readonly quotaKind: UiQuotaKind | undefined;
  readonly titleClassName: string;
}): ReactElement {
  const { frame, quotaKind, titleClassName } = props;
  const compactTokensLabel = formatCompactTokens(frame.runtime);
  const statusShape = resolveNodeStatusShape(frame.runtime?.status, quotaKind);

  return (
    <>
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <span
          aria-hidden="true"
          data-accent={frame.accentClass.length > 0 ? 'true' : undefined}
          className="flex h-3.5 w-3.5 shrink-0 items-center justify-center text-muted-foreground"
        >
          {frame.icon}
        </span>
        <span
          title={frame.title}
          className={joinClassNames(
            'truncate text-xs font-semibold leading-4 tracking-tight',
            titleClassName,
          )}
        >
          {frame.title}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {frame.isDisabled ? (
          <Badge tone="neutral" testId={`node-card-disabled-badge-${frame.nodeId}`} className="px-1.5 py-0 text-2xs">
            Disabled
          </Badge>
        ) : null}
        {frame.zoomTier !== 'far' && compactTokensLabel !== null ? (
          <span className="font-mono text-2xs leading-none tabular-nums text-muted-foreground">
            {compactTokensLabel}
          </span>
        ) : null}
        {frame.zoomTier !== 'far' ? frame.headerRight : null}
        <StatusIndicator
          shape={statusShape}
          testId={`node-status-dot-${frame.nodeId}`}
        />
      </div>
    </>
  );
}

export function NodeCardBodyContent(props: {
  readonly frame: NodeCardFrameProps;
  readonly quotaUi: ReturnType<typeof extractQuotaUiProps> | undefined;
}): ReactElement | null {
  const { frame, quotaUi } = props;
  if (frame.zoomTier === 'far') {
    return null;
  }

  if (frame.zoomTier === 'middle') {
    return (
      <div data-testid={`node-middle-summary-${frame.nodeId}`} className="min-w-0 text-2xs leading-4 text-muted-foreground">
        {frame.middleSlot ?? (
          <Badge tone={frame.kindBadgeTone} className="px-1.5 py-0 text-2xs">
            {frame.kindLabel}
          </Badge>
        )}
      </div>
    );
  }

  const trimmedError =
    frame.runtime !== undefined && frame.runtime.error !== null
      ? frame.runtime.error.trim()
      : '';

  return (
    <>
      <div className="min-w-0 text-2xs leading-4 text-muted-foreground">{frame.children}</div>
      {frame.runtime !== undefined ? (
        <>
          {trimmedError.length > 0 ? (
            <p data-testid={`node-error-${frame.nodeId}`} title={trimmedError} className="w-full truncate font-mono text-2xs leading-4 text-status-error">
              {trimmedError}
            </p>
          ) : null}
          <div data-testid={`node-telemetry-${frame.nodeId}`} className="sr-only">
            <NodeStatusBadge status={frame.runtime.status} testId={`node-status-${frame.nodeId}`} />
            <span data-testid={`node-iteration-${frame.nodeId}`}>
              {frame.maxIterations !== undefined
                ? `iter ${String(frame.runtime.iteration)} / ${String(frame.maxIterations)}`
                : `iter ${String(frame.runtime.iteration)}`}
            </span>
            <TokenChip
              inputTokens={frame.runtime.tokenUsage.input_tokens}
              outputTokens={frame.runtime.tokenUsage.output_tokens}
              compact
              testId={`node-tokens-${frame.nodeId}`}
            />
            {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
              <QuotaStatusBadge
                kind={quotaUi.kind}
                testId={`node-quota-${frame.nodeId}`}
                {...(quotaUi.detail !== undefined ? { detail: quotaUi.detail } : {})}
              />
            ) : null}
            {frame.runtime.breakReason !== null ? (
              <Badge tone={getBreakReasonTone(frame.runtime.breakReason)} testId={`node-break-reason-${frame.nodeId}`}>
                {formatBreakReason(frame.runtime.breakReason)}
              </Badge>
            ) : null}
          </div>
        </>
      ) : null}
      {frame.footerSlot !== undefined ? (
        <div {...part('node-footer')} className="nodrag nopan border-t border-border/70 pt-1">
          {frame.footerSlot}
        </div>
      ) : null}
    </>
  );
}
