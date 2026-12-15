import type { ReactElement } from 'react';
import type {
  HarnessCommandDisplayProps,
  HarnessScreenModule,
  ReportMeter,
} from '@prometheon/contracts';
import {
  DefaultHarnessCommandDisplay,
  MeterBar,
  ReportOutcomeFooter,
  clampPercent,
  formatResetTime,
  getMeterFillClass,
} from './DefaultHarnessScreen';

export interface UsageFamilyGroup {
  readonly family: string;
  readonly meters: readonly { readonly windowLabel: string; readonly meter: ReportMeter }[];
}

export function groupMetersByFamily(meters: readonly ReportMeter[]): readonly UsageFamilyGroup[] {
  const order: string[] = [];
  const byFamily = new Map<string, { readonly windowLabel: string; readonly meter: ReportMeter }[]>();
  for (const meter of meters) {
    const sep = meter.label.indexOf(' · ');
    const family = sep > 0 ? meter.label.slice(0, sep).trim() : '';
    const windowLabel = sep > 0 ? meter.label.slice(sep + 3).trim() : meter.label.trim();
    let bucket = byFamily.get(family);
    if (bucket === undefined) {
      bucket = [];
      byFamily.set(family, bucket);
      order.push(family);
    }
    bucket.push({ windowLabel, meter });
  }
  return order.map((family) => ({ family, meters: byFamily.get(family) ?? [] }));
}

export function AntigravityUsageDisplay(props: HarnessCommandDisplayProps): ReactElement {
  const { report } = props;
  const allMeters = report.sections.flatMap((s) => (s.kind === 'meters' ? s.meters : []));
  if (allMeters.length === 0) return <DefaultHarnessCommandDisplay {...props} />;

  return (
    <div data-testid="antigravity-usage-display" className="space-y-4 pt-1">
      {groupMetersByFamily(allMeters).map((group) => (
        <div key={group.family} data-testid="usage-family-group" className="space-y-2">
          {group.family.length > 0 ? <h4 className="text-xs font-medium text-foreground">{group.family}</h4> : null}
          <div className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2">
            {group.meters.map(({ windowLabel, meter }) => {
              const remaining = 100 - clampPercent(meter.used_percent);
              const pctLabel = `${String(remaining)}% remaining`;
              const pctClass =
                meter.tone === 'critical' || remaining <= 5
                  ? 'text-status-error'
                  : meter.tone === 'warning' || remaining < 20
                    ? 'text-status-warning'
                    : 'text-foreground';
              return (
                <div key={meter.label} data-testid="usage-window-meter" className="space-y-1.5">
                  <div className="flex items-baseline justify-between gap-2 text-xs">
                    <span className="text-muted-foreground">{windowLabel}</span>
                    <span className={`font-medium tabular-nums ${pctClass}`}>{pctLabel}</span>
                  </div>
                  <MeterBar
                    ariaLabel={meter.label}
                    value={remaining}
                    valueText={pctLabel}
                    fillClass={getMeterFillClass(meter.used_percent, meter.tone)}
                    fillTestId="usage-meter-fill"
                  />
                  {meter.resets_at_utc_ms !== undefined && meter.resets_at_utc_ms !== null ? (
                    <p className="text-[11px] tabular-nums text-muted-foreground">
                      {`Resets ${formatResetTime(meter.resets_at_utc_ms)}`}
                    </p>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>
      ))}
      <ReportOutcomeFooter report={report} />
    </div>
  );
}

export const ANTIGRAVITY_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/usage': AntigravityUsageDisplay,
};
