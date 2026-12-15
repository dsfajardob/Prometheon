import type { ReactElement } from 'react';
import type {
  HarnessCommandDisplayProps,
  HarnessCommandReport,
  HarnessReportSection,
  HarnessScreenModule,
  HarnessScreenProps,
  ReportTone,
} from '@prometheon/contracts';

export function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, Math.round(value))) : 0;
}

export function getMeterFillClass(usedPercent: number, tone: ReportTone): string {
  const remaining = 100 - clampPercent(usedPercent);
  if (tone === 'critical' || remaining <= 5) return 'bg-status-error';
  if (tone === 'warning' || remaining < 20) return 'bg-status-warning';
  if (tone === 'good') return 'bg-status-success';
  if (tone === 'neutral') return 'bg-status-running';
  return tone satisfies never;
}

function getToneTextClass(tone: ReportTone): string {
  switch (tone) {
    case 'neutral': return 'text-foreground';
    case 'good': return 'text-status-success';
    case 'warning': return 'text-status-warning';
    case 'critical': return 'text-status-error';
    default: return tone satisfies never;
  }
}

export function formatResetTime(utcMs: number): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(utcMs));
}

export function MeterBar(props: {
  readonly ariaLabel: string;
  readonly value: number;
  readonly valueText: string;
  readonly fillClass: string;
  readonly fillTestId?: string | undefined;
}): ReactElement {
  return (
    <div
      role="progressbar"
      aria-label={props.ariaLabel}
      aria-valuenow={props.value}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuetext={props.valueText}
      className="h-1.5 w-full overflow-hidden rounded-full bg-secondary"
    >
      <div
        {...(props.fillTestId !== undefined ? { 'data-testid': props.fillTestId } : {})}
        className={`h-full rounded-full transition-[width] duration-200 ${props.fillClass}`}
        style={{ width: `${String(props.value)}%` }}
      />
    </div>
  );
}

export function ReportOutcomeFooter(props: { readonly report: HarnessCommandReport }): ReactElement {
  const { report } = props;
  const label = report.timed_out
    ? 'Timed out'
    : report.exit_code === null || report.exit_code === undefined
      ? 'Ended by signal'
      : `Exit code ${String(report.exit_code)}`;
  const toneClass = report.timed_out
    ? 'text-status-warning'
    : report.exit_code === 0 ? 'text-muted-foreground' : 'text-status-error';

  return (
    <div data-testid="harness-command-outcome" className="flex flex-wrap items-center gap-x-2 text-[11px] text-muted-foreground">
      <span className="font-mono">{report.invoked}</span>
      <span aria-hidden="true">·</span>
      <span className={`tabular-nums ${toneClass}`}>{label}</span>
    </div>
  );
}

function renderSection(section: HarnessReportSection): ReactElement {
  const heading = section.title.trim().length > 0 ? <h4 className="text-xs font-medium text-foreground">{section.title}</h4> : null;
  switch (section.kind) {
    case 'meters':
      return (
        <div className="space-y-2.5">
          {heading}
          {section.meters.map((m) => {
            const used = clampPercent(m.used_percent);
            const note = m.note?.trim() ?? '';
            return (
              <div key={m.label} className="space-y-1">
                <div className="flex flex-wrap items-baseline justify-between gap-2 text-xs">
                  <span className="text-foreground">{m.label}</span>
                  <span className="tabular-nums text-muted-foreground">{note.length > 0 ? `${String(used)}% · ${note}` : `${String(used)}%`}</span>
                </div>
                <MeterBar ariaLabel={m.label} value={used} valueText={`${String(used)}%`} fillClass={getMeterFillClass(m.used_percent, m.tone)} />
                {m.resets_at_utc_ms !== undefined && m.resets_at_utc_ms !== null ? (
                  <p className="text-[11px] tabular-nums text-muted-foreground">{`Resets ${formatResetTime(m.resets_at_utc_ms)}`}</p>
                ) : null}
              </div>
            );
          })}
        </div>
      );
    case 'facts':
      return (
        <div className="space-y-2">
          {heading}
          <dl className="grid grid-cols-1 gap-x-8 gap-y-1.5 sm:grid-cols-2">
            {section.items.map((item) => (
              <div key={`${item.label}:${item.value}`} className="flex items-baseline justify-between gap-3 text-xs">
                <dt className="text-muted-foreground">{item.label}</dt>
                <dd className={`text-right font-medium tabular-nums ${getToneTextClass(item.tone)}`}>{item.value}</dd>
              </div>
            ))}
          </dl>
        </div>
      );
    case 'table':
      return (
        <div className="space-y-2 overflow-x-auto">
          {heading}
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr>{section.columns.map((col, i) => <th key={`${col}-${String(i)}`} className="pb-1.5 pr-4 text-[11px] font-medium text-muted-foreground">{col}</th>)}</tr>
            </thead>
            <tbody>
              {section.rows.map((row, r) => (
                <tr key={`r-${String(r)}`} className="border-t border-border">
                  {row.map((cell, c) => <td key={`c-${String(r)}-${String(c)}`} className="py-1.5 pr-4 tabular-nums text-foreground">{cell}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case 'diff':
      return (
        <div className="space-y-1.5">
          {heading}
          <pre className="max-h-72 overflow-auto rounded-md bg-muted p-3 font-mono text-xs leading-relaxed text-foreground">{section.patch}</pre>
        </div>
      );
    case 'text':
      return (
        <div className="space-y-1.5">
          {heading}
          <p className="text-xs leading-relaxed whitespace-pre-wrap text-foreground">{section.body}</p>
        </div>
      );
    default:
      return section satisfies never;
  }
}

export function DefaultHarnessCommandDisplay(props: HarnessCommandDisplayProps): ReactElement {
  const { report } = props;
  return (
    <div data-testid="default-harness-command-display" className="space-y-3 pt-1">
      {report.sections.length === 0 ? (
        report.raw.length > 0 ? (
          <pre data-testid="harness-command-raw" className="max-h-72 overflow-auto rounded-md bg-muted p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground">
            {report.raw}
          </pre>
        ) : (
          <p className="text-xs text-muted-foreground">No output.</p>
        )
      ) : (
        <div className="space-y-4">
          {report.sections.map((section, idx) => <div key={`${section.kind}-${String(idx)}`}>{renderSection(section)}</div>)}
        </div>
      )}
      <ReportOutcomeFooter report={report} />
    </div>
  );
}

export function DefaultHarnessScreen(_props: HarnessScreenProps): ReactElement | null {
  return null;
}

export const defaultHarnessScreenModule: HarnessScreenModule = {
  Screen: DefaultHarnessScreen,
  commandDisplays: {},
};
