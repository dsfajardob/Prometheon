import type { ReactElement } from 'react';
import {
  THEME_PART_TONES, THEME_PART_VARIANTS, THEME_STATUSES,
} from '@prometheon/contracts';
import {
  Alert, AlertDescription, AlertTitle, Badge, IdenticonAvatar, Kbd,
  NodeStatusBadge, PortPill, QuotaStatusBadge, RunStatusBadge, StatusIndicator,
  TokenChip, part, useI18n,
} from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

const PORT_TYPES = ['Text', 'Json', 'Asset', 'Workspace', 'Any'] as const;

function DataSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-1.5">
        {THEME_PART_TONES.badge.map((tone) => <Badge key={tone} tone={tone}>{tone}</Badge>)}
        {THEME_PART_VARIANTS.badge.map((variant) => <Badge key={variant} variant={variant}>{variant}</Badge>)}
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {THEME_PART_TONES.pill.map((tone) => (
          <span key={tone} {...part('pill', { tone })} className="inline-flex items-center rounded-pill border border-border bg-secondary px-2 py-0.5 text-3xs text-secondary-foreground">{tone}</span>
        ))}
        <Kbd>⌘K</Kbd>
        <TokenChip inputTokens={1200} outputTokens={340} />
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        {PORT_TYPES.map((dataType) => (
          <PortPill key={dataType} label={dataType.toLowerCase()} dataType={dataType} direction="Input" />
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <IdenticonAvatar seed="specimen-agent" name={heading} size={28} />
        <span {...part('avatar', { variant: 'monogram' })} className="inline-flex size-7 items-center justify-center rounded-md border border-border bg-muted text-2xs font-semibold text-foreground">PA</span>
        {THEME_STATUSES.map((status) => (
          <span key={status} {...part('status', { status })} className="inline-flex items-center gap-1 rounded-pill border border-border bg-card px-2 py-0.5 text-2xs">
            <StatusIndicator shape={status === 'blocked' ? 'blocked' : status} />
            <span>{status}</span>
          </span>
        ))}
        <RunStatusBadge status="Running" />
        <NodeStatusBadge status="Succeeded" />
        <QuotaStatusBadge kind="Warning" />
      </div>
      <div className="grid grid-cols-2 gap-2">
        {(['default', 'success', 'warning', 'destructive'] as const).map((variant) => (
          <Alert key={variant} variant={variant}>
            <AlertTitle>{variant}</AlertTitle>
            <AlertDescription>{body}</AlertDescription>
          </Alert>
        ))}
      </div>
      <div {...part('progress')} role="progressbar" aria-valuenow={64} aria-valuemin={0} aria-valuemax={100} className="h-2 w-full overflow-hidden rounded-pill bg-muted">
        <div className="h-full w-2/3 rounded-pill bg-primary" />
      </div>
      <pre {...part('code')} className="overflow-x-auto rounded-md border border-border bg-muted px-2.5 py-2 font-mono text-2xs text-foreground">
        {`const ok = true; // ${heading}`}
      </pre>
      <table {...part('table')} className="w-full border-collapse text-left text-xs">
        <thead>
          <tr {...part('table-row')}>
            <th {...part('table-cell', { variant: 'head' })} className="border-b border-border px-2 py-1 font-medium text-muted-foreground">Key</th>
            <th {...part('table-cell', { variant: 'head' })} className="border-b border-border px-2 py-1 font-medium text-muted-foreground">Value</th>
          </tr>
        </thead>
        <tbody>
          <tr {...part('table-row', { state: 'current' })}>
            <td {...part('table-cell', { variant: 'body' })} className="border-b border-border px-2 py-1">{t('themes.specimen.item', { n: 1 })}</td>
            <td {...part('table-cell', { variant: 'body' })} className="border-b border-border px-2 py-1 font-mono tabular-nums">42</td>
          </tr>
        </tbody>
      </table>
      <div {...part('kv-row')} className="flex items-center justify-between gap-2 text-xs">
        <span className="text-muted-foreground">{t('themes.specimen.field')}</span>
        <span className="font-mono tabular-nums text-foreground">128</span>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'data',
  title: 'Data & status',
  order: 30,
  parts: [
    'badge', 'pill', 'kbd', 'alert', 'progress', 'avatar', 'status', 'status-glyph',
    'token-chip', 'port-pill', 'code', 'table', 'table-row', 'table-cell', 'kv-row',
  ],
  render: (): ReactElement => <DataSpecimen />,
};
