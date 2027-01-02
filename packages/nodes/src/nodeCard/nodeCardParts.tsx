import type { ReactElement, ReactNode } from 'react';
import type {
  NodeRunStatus,
  NodeRuntimeState,
  ThemePartVariant,
} from '@prometheon/contracts';
import {
  Badge,
  FlipCard,
  QuotaStatusBadge,
  StatusIndicator,
  formatNumber,
  part,
  joinClassNames,
  useI18n,
} from '@prometheon/ui';
import type { FlipCardFaceAttributes, MessageKey, StatusShape, UiQuotaKind } from '@prometheon/ui';
import {
  extractQuotaUiProps,
  formatBreakReason,
  getBreakReasonTone,
} from '../telemetry';
import type { NodeCardFrameProps, ZoomDetailTier } from './types';

export type { NodeCardFrameProps } from './types';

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

function formatCompactTokens(runtime: NodeRuntimeState | undefined): string | null {
  const totalTokens =
    runtime !== undefined
      ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
      : 0;
  if (totalTokens >= 1000) {
    return `${(totalTokens / 1000).toFixed(1)}k`;
  }
  return totalTokens > 0 ? String(totalTokens) : null;
}

/** The run status in one word, as the status badge says it. */
function statusWordKey(status: NodeRunStatus): MessageKey {
  switch (status) {
    case 'Pending': return 'status.pending';
    case 'Running': return 'status.running';
    case 'Succeeded': return 'status.succeeded';
    case 'Failed': return 'status.failed';
    case 'RolledBack': return 'status.rolledBack';
    case 'Skipped': return 'status.skipped';
    case 'Cancelled': return 'status.cancelled';
    default: return status satisfies never;
  }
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
): FlipCardFaceAttributes {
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

import { NodeCardPorts } from './ports';

export { NodeCardPorts };

/**
 * The card's surface with its ports. A card that turns over (`frame.turn`) draws the surface on
 * both faces of a `FlipCard` and keeps the ports outside them, on a root the card's width that
 * never changes size: wiring, drag-time port feedback and React Flow's measured box stay as they
 * are, whichever face shows. The front's surface keeps the card's test id; the back's has its own.
 */
export function NodeCardSurface(props: {
  readonly frame: NodeCardFrameProps;
  readonly attributes: FlipCardFaceAttributes;
  readonly className: string;
  readonly children: ReactNode;
}): ReactElement {
  const { frame, attributes, className, children } = props;
  const { turn } = frame;
  if (turn === undefined) {
    return (
      <div {...attributes} className={className}>
        <NodeCardPorts frame={frame} />
        {children}
      </div>
    );
  }
  return (
    <div data-testid={`node-turn-root-${frame.nodeId}`} className={joinClassNames('relative', frame.widthClass ?? 'w-[212px]')}>
      <NodeCardPorts frame={frame} />
      <FlipCard
        turned={turn.turned}
        onTurnedChange={turn.onTurnedChange}
        label={turn.label}
        corner="top"
        minHeight={turn.minHeight}
        faceClassName={className}
        faceAttributes={attributes}
        backFaceAttributes={{ ...attributes, 'data-testid': `node-card-back-${frame.nodeId}` }}
        front={children}
        renderBack={turn.renderBack}
        testId={`node-flip-${frame.nodeId}`}
      />
    </div>
  );
}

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
        {frame.zoomTier === 'middle' && compactTokensLabel !== null ? (
          <span className="font-mono text-2xs leading-none tabular-nums text-muted-foreground">
            {compactTokensLabel}
          </span>
        ) : null}
        {frame.zoomTier !== 'far' ? frame.headerRight : null}
        <StatusIndicator
          shape={statusShape}
          testId={`node-status-dot-${frame.nodeId}`}
        />
        {/* The turn button sits in this corner, over both faces. */}
        {frame.turn !== undefined ? <span aria-hidden="true" data-turn-room="" className="w-3.5 shrink-0" /> : null}
      </div>
    </>
  );
}

/** The run at near zoom, in plain words on one line: its status, round and tokens; a limit or a stop as its pill. */
function RunRow(props: {
  readonly frame: NodeCardFrameProps;
  readonly runtime: NodeRuntimeState;
  readonly quotaUi: ReturnType<typeof extractQuotaUiProps> | undefined;
  readonly locale: ReturnType<typeof useI18n>['locale'];
  readonly t: ReturnType<typeof useI18n>['t'];
}): ReactElement {
  const { frame, runtime, quotaUi, locale, t } = props;
  const id = frame.nodeId;
  const input = Math.max(0, runtime.tokenUsage.input_tokens), output = Math.max(0, runtime.tokenUsage.output_tokens);
  const tokens = input + output;
  const words = [
    <span key="status" data-testid={`node-status-${id}`}>{t(statusWordKey(runtime.status))}</span>,
    <span key="iteration" data-testid={`node-iteration-${id}`}>
      {frame.maxIterations !== undefined
        ? t('nodes.run.iterOf', { n: runtime.iteration, max: frame.maxIterations })
        : t('nodes.run.iter', { n: runtime.iteration })}
    </span>,
    ...(tokens > 0 ? [
      <span
        key="tokens" data-testid={`node-tokens-${id}`} className="font-mono"
        title={t('ui.tokens.breakdown', { input: formatNumber(input, locale), output: formatNumber(output, locale), total: formatNumber(tokens, locale) })}
      >
        {t('ui.tokens.total', { count: formatNumber(tokens, locale) })}
      </span>,
    ] : []),
  ];
  return (
    <div data-testid={`node-telemetry-${id}`} className="flex min-w-0 flex-wrap items-center gap-x-1 gap-y-0.5 text-2xs leading-4 tabular-nums text-muted-foreground">
      {words.map((word, index) => (
        <span key={word.key ?? index} className="inline-flex items-center gap-1">
          {index > 0 ? <span aria-hidden="true">·</span> : null}
          {word}
        </span>
      ))}
      {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
        <QuotaStatusBadge
          kind={quotaUi.kind}
          testId={`node-quota-${id}`}
          {...(quotaUi.detail !== undefined ? { detail: quotaUi.detail } : {})}
        />
      ) : null}
      {runtime.breakReason !== null ? (
        <Badge tone={getBreakReasonTone(runtime.breakReason)} testId={`node-break-reason-${id}`}>
          {formatBreakReason(runtime.breakReason)}
        </Badge>
      ) : null}
    </div>
  );
}

export function NodeCardBodyContent(props: {
  readonly frame: NodeCardFrameProps;
  readonly quotaUi: ReturnType<typeof extractQuotaUiProps> | undefined;
}): ReactElement | null {
  const { frame, quotaUi } = props;
  const { locale, t } = useI18n();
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
          <RunRow frame={frame} runtime={frame.runtime} quotaUi={quotaUi} locale={locale} t={t} />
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
