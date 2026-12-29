import type { ReactElement } from 'react';
import { THEME_STATUSES } from '@prometheon/contracts';
import {
  NodeStatusBadge,
  QuotaStatusBadge,
  RunStatusBadge,
  STATUS_GLYPH_FAMILIES,
  STATUS_SHAPES,
  StatusGlyph,
  part,
  useEffectsLevel,
  useThemeSlot,
} from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

const STATUS_TO_SHAPE: Readonly<Record<(typeof THEME_STATUSES)[number], StatusShape>> = {
  idle: 'idle',
  running: 'running',
  blocked: 'blocked',
  done: 'done',
  failed: 'failed',
};

function StatusSpecimen(): ReactElement {
  const activeFamily = useThemeSlot('status.glyph');
  const labelMode = useThemeSlot('status.label');
  const effectsLevel = useEffectsLevel();

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
        <span>Active glyph: <strong className="font-medium text-foreground">{activeFamily}</strong></span>
        <span>Label slot: <strong className="font-medium text-foreground">{labelMode}</strong></span>
        <span>Effects: <strong className="font-medium text-foreground">{effectsLevel}</strong></span>
      </div>

      <div className="flex flex-col gap-2">
        {STATUS_GLYPH_FAMILIES.map((family) => (
          <div key={family} className="flex flex-col gap-1">
            <span className="font-mono text-2xs text-muted-foreground">{family}</span>
            <div className="flex flex-wrap items-center gap-2">
              {STATUS_SHAPES.map((shape) => (
                <span
                  key={`${family}-${shape}`}
                  className="inline-flex items-center gap-1.5 rounded-pill border border-border bg-card px-2 py-0.5 text-2xs text-foreground"
                  {...part('status', { status: shape === 'waiting' || shape === 'skipped' ? 'idle' : shape === 'stuck' ? 'blocked' : shape })}
                >
                  <StatusGlyph family={family} shape={shape} effectsLevel={effectsLevel} />
                  <span>{shape}</span>
                </span>
              ))}
            </div>
          </div>
        ))}
      </div>

      <div className="flex flex-col gap-1">
        <span className="font-mono text-2xs text-muted-foreground">lamp (full vs reduced glow)</span>
        <div className="flex flex-wrap items-center gap-3">
          {(['full', 'reduced'] as const).map((level) => (
            <div key={level} className="flex items-center gap-1.5 rounded-md border border-border px-2 py-1 text-2xs">
              <span className="text-muted-foreground">{level}:</span>
              {THEME_STATUSES.map((status) => (
                <StatusGlyph
                  key={`${level}-${status}`}
                  family="lamp"
                  shape={STATUS_TO_SHAPE[status]}
                  effectsLevel={level}
                />
              ))}
            </div>
          ))}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <RunStatusBadge status="Queued" />
        <RunStatusBadge status="Running" />
        <RunStatusBadge status="Succeeded" />
        <RunStatusBadge status="Interrupted" />
        <RunStatusBadge status="Failed" />
        <RunStatusBadge status="Cancelled" />
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <NodeStatusBadge status="Pending" />
        <NodeStatusBadge status="Running" />
        <NodeStatusBadge status="Succeeded" />
        <NodeStatusBadge status="RolledBack" />
        <NodeStatusBadge status="Skipped" />
        <NodeStatusBadge status="Failed" />
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <QuotaStatusBadge kind="Healthy" />
        <QuotaStatusBadge kind="Warning" detail="85% used" />
        <QuotaStatusBadge kind="Exhausted" detail="429" />
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'status',
  title: 'Status glyph families',
  order: 32,
  parts: ['status', 'status-glyph'],
  render: (): ReactElement => <StatusSpecimen />,
};
