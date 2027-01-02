import type { ReactElement } from 'react';
import type {
  HarnessCommandDisplayProps,
  HarnessReportSection,
  HarnessScreenModule,
} from '@prometheon/contracts';
import {
  DefaultHarnessCommandDisplay,
  ReportMeterItem,
  ReportOutcomeFooter,
  renderReportSection,
} from './DefaultHarnessScreen';

export function AntigravityUsageDisplay(props: HarnessCommandDisplayProps): ReactElement {
  const { report } = props;
  const meterSections = report.sections.filter(
    (s): s is Extract<HarnessReportSection, { readonly kind: 'meters' }> =>
      s.kind === 'meters' && s.meters.length > 0,
  );
  if (meterSections.length === 0) return <DefaultHarnessCommandDisplay {...props} />;
  const otherSections = report.sections.filter(
    (s) => s.kind !== 'meters' || s.meters.length === 0,
  );

  return (
    <div data-testid="antigravity-usage-display" className="space-y-4">
      {meterSections.map((section, idx) => (
        <div key={`${section.title}-${String(idx)}`} data-testid="usage-family-group" className="space-y-2">
          {section.title.trim().length > 0 ? <h3 className="text-xs font-medium text-foreground">{section.title}</h3> : null}
          <div className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2">
            {section.meters.map((meter, mIdx) => (
              <ReportMeterItem
                key={`${meter.label}-${String(mIdx)}`}
                meter={meter}
                testId="usage-window-meter"
                fillTestId="usage-meter-fill"
              />
            ))}
          </div>
        </div>
      ))}
      {otherSections.map((section, idx) => (
        <div key={`${section.kind}-${String(idx)}`}>{renderReportSection(section)}</div>
      ))}
      <ReportOutcomeFooter report={report} />
    </div>
  );
}

export const ANTIGRAVITY_COMMAND_DISPLAYS: HarnessScreenModule['commandDisplays'] = {
  '/usage': AntigravityUsageDisplay,
};
