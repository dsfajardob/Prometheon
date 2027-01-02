import type { ReactElement } from 'react';
import type { NodeRunStatus, RunStatus } from '@prometheon/contracts';
import { Badge } from './Badge';
import type { BadgeTone } from './Badge';
import { cn } from './classNames';
import { useI18n } from './i18n';
import type { MessageKey } from './i18n';
import {
  STATUS_GLYPH_FAMILIES,
  STATUS_SHAPES,
  StatusGlyph,
  statusShapeToStatus,
} from './statusGlyphs';
import type { StatusGlyphFamily, StatusGlyphProps, StatusShape } from './statusGlyphs';
import { part } from './theming/part';
import { useEffectsLevel, useThemeSlot } from './theming/runtime';

export { STATUS_GLYPH_FAMILIES, STATUS_SHAPES, StatusGlyph };
export type { StatusGlyphFamily, StatusGlyphProps, StatusShape };

export type UiRunStatus = RunStatus;

export type UiNodeStatus = NodeRunStatus;

export type UiQuotaKind = 'Healthy' | 'Warning' | 'Exhausted';

export interface RunStatusBadgeProps {
  readonly status: UiRunStatus;
  readonly testId?: string | undefined;
}

export interface NodeStatusBadgeProps {
  readonly status: UiNodeStatus;
  readonly testId?: string | undefined;
}

export interface QuotaStatusBadgeProps {
  readonly kind: UiQuotaKind;
  readonly detail?: string | undefined;
  readonly testId?: string | undefined;
}

interface QuotaPresentation {
  readonly tone: BadgeTone;
  readonly label: MessageKey;
  readonly dotClass: string;
  readonly glyphClass: string;
  readonly shape: StatusShape;
}

interface ShapedPresentation {
  readonly tone: BadgeTone;
  readonly label: MessageKey;
  readonly shape: StatusShape;
}

export interface StatusIndicatorProps {
  readonly shape: StatusShape;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** A small status glyph following `status.glyph` and `data-effects`; only `running` pulses. */
export function StatusIndicator(props: StatusIndicatorProps): ReactElement {
  const { shape, className, testId } = props;
  const family = useThemeSlot('status.glyph');
  const effectsLevel = useEffectsLevel();
  return (
    <StatusGlyph
      family={family}
      shape={shape}
      effectsLevel={effectsLevel}
      partAttrs={part('status-glyph', { variant: family, status: statusShapeToStatus(shape) })}
      className={className}
      testId={testId}
    />
  );
}

function getRunStatusPresentation(status: UiRunStatus): ShapedPresentation {
  switch (status) {
    case 'Queued':
      return {
        tone: 'neutral',
        label: 'status.queued',
        shape: 'waiting',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'status.running',
        shape: 'running',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'status.succeeded',
        shape: 'done',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'status.failed',
        shape: 'failed',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'status.cancelled',
        shape: 'skipped',
      };
    case 'Interrupted':
      return {
        tone: 'warning',
        label: 'status.interrupted',
        shape: 'stuck',
      };
    default:
      return status satisfies never;
  }
}

function getNodeStatusPresentation(status: UiNodeStatus): ShapedPresentation {
  switch (status) {
    case 'Pending':
      return {
        tone: 'neutral',
        label: 'status.pending',
        shape: 'idle',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'status.running',
        shape: 'running',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'status.succeeded',
        shape: 'done',
      };
    case 'Skipped':
      return {
        tone: 'neutral',
        label: 'status.skipped',
        shape: 'skipped',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'status.failed',
        shape: 'failed',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'status.cancelled',
        shape: 'skipped',
      };
    case 'RolledBack':
      return {
        tone: 'warning',
        label: 'status.rolledBack',
        shape: 'blocked',
      };
    default:
      return status satisfies never;
  }
}

function getQuotaPresentation(kind: UiQuotaKind): QuotaPresentation {
  switch (kind) {
    case 'Healthy':
      return {
        tone: 'success',
        label: 'status.quotaHealthy',
        dotClass: 'bg-status-success',
        glyphClass: 'text-status-success-glyph',
        shape: 'done',
      };
    case 'Warning':
      return {
        tone: 'warning',
        label: 'status.quotaWarning',
        dotClass: 'bg-status-warning',
        glyphClass: 'text-status-warning-glyph',
        shape: 'blocked',
      };
    case 'Exhausted':
      return {
        tone: 'danger',
        label: 'status.quotaExhausted',
        dotClass: 'bg-status-error',
        glyphClass: 'text-status-error-glyph',
        shape: 'failed',
      };
    default:
      return kind satisfies never;
  }
}

export function RunStatusBadge(props: RunStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const { t } = useI18n();
  const labelMode = useThemeSlot('status.label');
  const presentation = getRunStatusPresentation(status);
  const foldedStatus = statusShapeToStatus(presentation.shape);

  return (
    <Badge
      tone={presentation.tone}
      part={part('status', { status: foldedStatus })}
      {...(testId !== undefined ? { testId } : {})}
    >
      <StatusIndicator shape={presentation.shape} />
      <span data-status-label={labelMode}>{t(presentation.label)}</span>
    </Badge>
  );
}

export function NodeStatusBadge(props: NodeStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const { t } = useI18n();
  const labelMode = useThemeSlot('status.label');
  const presentation = getNodeStatusPresentation(status);
  const foldedStatus = statusShapeToStatus(presentation.shape);

  return (
    <Badge
      tone={presentation.tone}
      part={part('status', { status: foldedStatus })}
      {...(testId !== undefined ? { testId } : {})}
    >
      <StatusIndicator shape={presentation.shape} />
      <span data-status-label={labelMode}>{t(presentation.label)}</span>
    </Badge>
  );
}

export function QuotaStatusBadge(props: QuotaStatusBadgeProps): ReactElement {
  const { kind, detail, testId } = props;
  const { t } = useI18n();
  const family = useThemeSlot('status.glyph');
  const labelMode = useThemeSlot('status.label');
  const effectsLevel = useEffectsLevel();
  const presentation = getQuotaPresentation(kind);
  const trimmedDetail = detail?.trim();

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      {family === 'dot' ? (
        <span
          aria-hidden="true"
          {...part('status-glyph', { variant: 'dot', tone: presentation.tone })}
          className={cn(
            'size-2 shrink-0 rounded-full',
            presentation.dotClass,
          )}
        />
      ) : (
        <StatusGlyph
          family={family}
          shape={presentation.shape}
          effectsLevel={effectsLevel}
          partAttrs={part('status-glyph', { variant: family, tone: presentation.tone })}
          colorClass={presentation.glyphClass}
        />
      )}
      <span data-status-label={labelMode}>{t(presentation.label)}</span>
      {trimmedDetail !== undefined && trimmedDetail.length > 0 ? (
        <span
          className="max-w-[180px] truncate font-mono text-3xs opacity-85"
          title={trimmedDetail}
        >
          {trimmedDetail}
        </span>
      ) : null}
    </Badge>
  );
}
