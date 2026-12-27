import type { ReactElement, ReactNode } from 'react';
import type { FindingSeverity, FlowValue, OutputCheckResult, Value } from '@prometheon/contracts';
import { ScrollArea, useI18n } from '@prometheon/ui';

export interface OutputFrameProps {
  readonly value: FlowValue | null;
  readonly check: OutputCheckResult | null;
  readonly testId: string;
  readonly children: ReactNode;
}

const SEVERITY_CLASS: Readonly<Record<FindingSeverity, string>> = {
  error: 'text-status-error',
  warning: 'text-status-warning',
};

export function ProseBlock({ text }: { readonly text: string }): ReactElement {
  return (
    <ScrollArea className="max-h-96">
      <p className="max-w-[65ch] whitespace-pre-wrap break-words text-sm leading-relaxed text-foreground">
        {text}
      </p>
    </ScrollArea>
  );
}

export function JsonBlock({ value }: { readonly value: Value }): ReactElement {
  return (
    <ScrollArea className="max-h-96 rounded-md bg-muted/50 p-3">
      <pre className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground">
        {JSON.stringify(value, null, 2)}
      </pre>
    </ScrollArea>
  );
}

export function OutputFrame({ value, check, testId, children }: OutputFrameProps): ReactElement {
  const findings = check?.findings ?? [];
  const { t } = useI18n();
  return (
    <div data-testid={testId} className="flex min-w-0 flex-col gap-2">
      {value === null ? (
        <p className="text-xs text-muted-foreground">{t('outputFrame.none')}</p>
      ) : value === 'Skip' ? (
        <p className="text-xs text-muted-foreground">{t('outputFrame.skipped')}</p>
      ) : (
        children
      )}
      {findings.length > 0 ? (
        <ul className="flex flex-col gap-1 text-xs">
          {findings.map((finding, index) => (
            <li key={`${String(index)}-${finding.severity}`} className={SEVERITY_CLASS[finding.severity]}>
              {finding.message}
              {finding.path ? (
                <span className="ml-1.5 font-mono text-muted-foreground">{finding.path}</span>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
