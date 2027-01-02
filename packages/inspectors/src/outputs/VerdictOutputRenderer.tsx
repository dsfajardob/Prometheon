import type { ComponentType, ReactElement } from 'react';
import type { FlowValue, OutputRendererProps, Value } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';
import { JsonBlock, OutputFrame } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

/** The typed verdict `{ passed, reason }` an agent submits; nothing else is read as an outcome. */
interface TypedVerdict { readonly passed: boolean; readonly reason: string | null; }

function typedVerdict(raw: Value): TypedVerdict | null {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return null;
  const passed = raw['passed'];
  if (typeof passed !== 'boolean') return null;
  const reason = raw['reason'];
  return { passed, reason: typeof reason === 'string' && reason.trim().length > 0 ? reason.trim() : null };
}

function renderVerdictBody(value: Exclude<FlowValue, 'Skip'>, apiBaseUrl: string): ReactElement {
  if (!('Json' in value)) return renderPlainValue(value, apiBaseUrl);
  const verdict = typedVerdict(value.Json);
  if (verdict === null) return <JsonBlock value={value.Json} />;
  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex items-center gap-2">
        <Badge tone={verdict.passed ? 'success' : 'danger'} testId="verdict-badge">{verdict.passed ? 'approved' : 'rejected'}</Badge>
      </div>
      {verdict.reason !== null ? <p data-testid="verdict-summary" className="max-w-[65ch] whitespace-pre-wrap break-words text-sm leading-relaxed text-foreground">{verdict.reason}</p> : null}
    </div>
  );
}

export const VerdictOutputRenderer: ComponentType<OutputRendererProps> = ({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement => (
  <OutputFrame value={value} check={check} testId="output-renderer-verdict">
    {value !== null && value !== 'Skip' ? renderVerdictBody(value, apiBaseUrl) : null}
  </OutputFrame>
);

export default VerdictOutputRenderer;
