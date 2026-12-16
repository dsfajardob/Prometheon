import type { ComponentType, ReactElement } from 'react';
import type { FindingSeverity, FlowValue, OutputRendererProps, Value } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { JsonBlock, OutputFrame, ProseBlock } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

interface VerdictBadgeSpec { readonly label: string; readonly tone: BadgeTone; }
interface ParsedFinding { readonly severity: FindingSeverity; readonly message: string; readonly path: string | null; }

const APPROVE_WORDS = new Set(['approved', 'approve', 'pass', 'passed']);
const REJECT_WORDS = new Set(['rejected', 'reject', 'fail', 'failed']);

function isJsonObject(value: Value | undefined): value is { [key in string]: Value } {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function classifyVerdict(raw: Value | undefined): VerdictBadgeSpec | null {
  if (typeof raw === 'boolean') return raw ? { label: 'approved', tone: 'success' } : { label: 'rejected', tone: 'danger' };
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (trimmed.length === 0) return null;
  const lower = trimmed.toLowerCase();
  if (APPROVE_WORDS.has(lower)) return { label: trimmed, tone: 'success' };
  if (REJECT_WORDS.has(lower)) return { label: trimmed, tone: 'danger' };
  return { label: trimmed, tone: 'warning' };
}

function parseFindings(raw: Value | undefined): readonly ParsedFinding[] {
  if (!Array.isArray(raw)) return [];
  const out: ParsedFinding[] = [];
  for (const item of raw) {
    if (typeof item === 'string' && item.trim().length > 0) {
      out.push({ severity: 'error', message: item.trim(), path: null });
    } else if (isJsonObject(item) && typeof item['message'] === 'string' && item['message'].trim().length > 0) {
      const path = typeof item['path'] === 'string' && item['path'].trim().length > 0 ? item['path'].trim() : null;
      out.push({ severity: item['severity'] === 'warning' ? 'warning' : 'error', message: item['message'].trim(), path });
    }
  }
  return out;
}

function renderVerdictBody(value: Exclude<FlowValue, 'Skip'>, apiBaseUrl: string): ReactElement {
  if ('Asset' in value || 'Workspace' in value) return renderPlainValue(value, apiBaseUrl);
  if ('Text' in value) {
    const lower = value.Text.trim().toLowerCase();
    const badge = APPROVE_WORDS.has(lower) || REJECT_WORDS.has(lower) ? classifyVerdict(value.Text) : null;
    return badge !== null
      ? <div className="flex items-center gap-2"><Badge tone={badge.tone} testId="verdict-badge">{badge.label}</Badge></div>
      : <ProseBlock text={value.Text} />;
  }
  if ('Json' in value) {
    const obj = isJsonObject(value.Json) ? value.Json : null;
    const badge = classifyVerdict(obj !== null ? obj['verdict'] : value.Json);
    const summaryRaw = obj !== null ? (obj['summary'] ?? obj['brief'] ?? obj['reason']) : undefined;
    const summary = typeof summaryRaw === 'string' && summaryRaw.trim().length > 0 ? summaryRaw.trim() : null;
    const findings = parseFindings(obj?.['findings']);
    if (badge === null && summary === null && findings.length === 0) return <JsonBlock value={value.Json} />;
    return (
      <div className="flex flex-col gap-2.5">
        {badge !== null ? <div className="flex items-center gap-2"><Badge tone={badge.tone} testId="verdict-badge">{badge.label}</Badge></div> : null}
        {summary !== null ? <p data-testid="verdict-summary" className="max-w-[65ch] whitespace-pre-wrap break-words text-sm leading-relaxed text-foreground">{summary}</p> : null}
        {findings.length > 0 ? (
          <ul data-testid="verdict-findings" className="flex flex-col gap-1.5">
            {findings.map((finding, idx) => (
              <li key={`${String(idx)}-${finding.severity}`} className="flex flex-wrap items-baseline gap-2 rounded-md border border-border bg-muted/30 px-2.5 py-1.5 text-xs">
                <Badge tone={finding.severity === 'error' ? 'danger' : 'warning'} testId={`verdict-finding-severity-${String(idx)}`}>{finding.severity}</Badge>
                <span className="text-foreground">{finding.message}</span>
                {finding.path !== null ? <code className="font-mono text-[11px] text-muted-foreground">{finding.path}</code> : null}
              </li>
            ))}
          </ul>
        ) : null}
      </div>
    );
  }
  return value satisfies never;
}

export const VerdictOutputRenderer: ComponentType<OutputRendererProps> = ({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement => (
  <OutputFrame value={value} check={check} testId="output-renderer-verdict">
    {value !== null && value !== 'Skip' ? renderVerdictBody(value, apiBaseUrl) : null}
  </OutputFrame>
);

export default VerdictOutputRenderer;
