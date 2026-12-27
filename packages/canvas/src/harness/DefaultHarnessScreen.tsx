import type { ReactElement } from 'react';
import type {
  HarnessCommandDisplayProps,
  HarnessCommandReport,
  HarnessReportSection,
  HarnessScreenModule,
  HarnessScreenProps,
  ReportMeter,
  ReportTone,
} from '@prometheon/contracts';
import { getLocale, useI18n } from '@prometheon/ui';

const METER_FILL_CLASS: Readonly<Record<ReportTone, string>> = {
  critical: 'bg-status-error',
  warning: 'bg-status-warning',
  good: 'bg-status-success',
  neutral: 'bg-status-running',
};

const METER_TEXT_CLASS: Readonly<Record<ReportTone, string>> = {
  critical: 'text-status-error',
  warning: 'text-status-warning',
  good: 'text-foreground',
  neutral: 'text-foreground',
};

const FACT_TONE_CLASS: Readonly<Record<ReportTone, string>> = {
  neutral: 'text-foreground',
  good: 'text-status-success',
  warning: 'text-status-warning',
  critical: 'text-status-error',
};

export function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, Math.round(value))) : 0;
}

export function resolveMeterTone(usedPercent: number, tone: ReportTone): ReportTone {
  const remaining = 100 - clampPercent(usedPercent);
  if (tone === 'critical' || remaining <= 5) return 'critical';
  if (tone === 'warning' || remaining < 20) return 'warning';
  return tone;
}

export function formatResetTime(utcMs: number): string {
  return new Intl.DateTimeFormat(getLocale(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(utcMs));
}

export function ReportMeterItem(props: {
  readonly meter: ReportMeter;
  readonly testId?: string | undefined;
  readonly fillTestId?: string | undefined;
}): ReactElement {
  const { meter, testId, fillTestId } = props;
  const { t } = useI18n();
  const remaining = 100 - clampPercent(meter.used_percent);
  const pctLabel = t('harnessMeter.remaining', { pct: remaining });
  const tone = resolveMeterTone(meter.used_percent, meter.tone);
  const note = meter.note?.trim() ?? '';

  return (
    <div {...(testId !== undefined ? { 'data-testid': testId } : {})} className="space-y-1.5">
      <div className="flex flex-wrap items-baseline justify-between gap-2 text-xs">
        <span className="text-muted-foreground">{meter.label}</span>
        <span className={`font-medium tabular-nums ${METER_TEXT_CLASS[tone]}`}>{pctLabel}</span>
      </div>
      <div
        role="progressbar"
        aria-label={meter.label}
        aria-valuenow={remaining}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuetext={pctLabel}
        className="h-1.5 w-full overflow-hidden rounded-full bg-muted-foreground/15"
      >
        <div
          {...(fillTestId !== undefined ? { 'data-testid': fillTestId } : {})}
          className={`h-full rounded-full transition-[width] duration-200 ${METER_FILL_CLASS[tone]}`}
          style={{ width: `${String(remaining)}%` }}
        />
      </div>
      {meter.resets_at_utc_ms !== undefined && meter.resets_at_utc_ms !== null ? (
        <p className="text-xs tabular-nums text-muted-foreground">{t('harnessMeter.resets', { when: formatResetTime(meter.resets_at_utc_ms) })}</p>
      ) : note.length > 0 ? (
        <p className="text-xs text-muted-foreground">{note}</p>
      ) : null}
    </div>
  );
}

export function ReportOutcomeFooter(props: { readonly report: HarnessCommandReport }): ReactElement {
  const { report } = props;
  const { t } = useI18n();
  const label = report.timed_out
    ? t('harnessMeter.timedOut')
    : report.exit_code === null || report.exit_code === undefined
      ? t('harnessMeter.signal')
      : t('harnessMeter.exitCode', { code: report.exit_code });
  const toneClass = report.timed_out
    ? 'text-status-warning'
    : report.exit_code === 0 ? 'text-muted-foreground' : 'text-status-error';

  return (
    <div data-testid="harness-command-outcome" className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
      <span className="font-mono">{report.invoked}</span>
      <span aria-hidden="true">·</span>
      <span className={`tabular-nums ${toneClass}`}>{label}</span>
    </div>
  );
}

export function renderReportSection(section: HarnessReportSection): ReactElement {
  const heading = section.title.trim().length > 0 ? <h3 className="text-xs font-medium text-foreground">{section.title}</h3> : null;
  switch (section.kind) {
    case 'meters':
      return (
        <div className="space-y-2.5">
          {heading}
          {section.meters.map((meter, idx) => (
            <ReportMeterItem key={`${meter.label}-${String(idx)}`} meter={meter} />
          ))}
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
                <dd className={`text-right font-medium tabular-nums ${FACT_TONE_CLASS[item.tone]}`}>{item.value}</dd>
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
              <tr>{section.columns.map((col, i) => <th key={`${col}-${String(i)}`} className="pb-1.5 pr-4 text-xs font-medium text-muted-foreground">{col}</th>)}</tr>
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
          <pre className="max-h-72 overflow-auto font-mono text-xs leading-relaxed text-foreground">{section.patch}</pre>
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
  const { t } = useI18n();
  return (
    <div data-testid="default-harness-command-display" className="space-y-3">
      {report.sections.length === 0 ? (
        report.raw.length > 0 ? (
          <pre data-testid="harness-command-raw" className="max-h-72 overflow-auto font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground">
            {report.raw}
          </pre>
        ) : (
          <p className="text-xs text-muted-foreground">{t('harnessScreen.noOutput')}</p>
        )
      ) : (
        <div className="space-y-4">
          {report.sections.map((section, idx) => <div key={`${section.kind}-${String(idx)}`}>{renderReportSection(section)}</div>)}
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
