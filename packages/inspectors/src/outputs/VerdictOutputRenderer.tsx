import type { ReactElement } from 'react';
import type { FlowValue, OutputRendererProps } from '@prometheon/contracts';
import { Badge, cn } from '@prometheon/ui';
import { AlertTriangle, CheckCircle2, Info, XCircle } from 'lucide-react';
import {
  AssetValueSummary,
  OutputFrame,
  WorkspaceValueSummary,
} from './OutputFrame';
import type { ParsedVerdict, VerdictOutcome } from './outputHelpers';
import {
  formatCompactValue,
  formatScalarValue,
  getVerdictOutcomeLabel,
  getVerdictOutcomeTone,
  isScalarJsonValue,
  parseVerdictOutput,
} from './outputHelpers';

function getOutcomeIconClass(outcome: VerdictOutcome): string {
  switch (outcome) {
    case 'approved':
      return 'text-status-success';
    case 'rejected':
      return 'text-status-error';
    case 'changes_requested':
      return 'text-status-warning';
    case 'unknown':
      return 'text-muted-foreground';
    default:
      return outcome satisfies never;
  }
}

function OutcomeIcon(props: {
  readonly outcome: VerdictOutcome;
}): ReactElement {
  const { outcome } = props;
  const toneClass = getOutcomeIconClass(outcome);
  switch (outcome) {
    case 'approved':
      return (
        <CheckCircle2
          className={cn('size-4 shrink-0', toneClass)}
          aria-hidden="true"
        />
      );
    case 'rejected':
      return (
        <XCircle
          className={cn('size-4 shrink-0', toneClass)}
          aria-hidden="true"
        />
      );
    case 'changes_requested':
      return (
        <AlertTriangle
          className={cn('size-4 shrink-0', toneClass)}
          aria-hidden="true"
        />
      );
    case 'unknown':
      return (
        <Info className={cn('size-4 shrink-0', toneClass)} aria-hidden="true" />
      );
    default:
      return outcome satisfies never;
  }
}

function normalizeForLabelComparison(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[\s_-]+/g, '');
}

function VerdictDetails(props: {
  readonly verdict: ParsedVerdict;
}): ReactElement {
  const { verdict } = props;
  const canonicalLabel = getVerdictOutcomeLabel(verdict.outcome);
  const showRawLabel =
    verdict.rawLabel.trim().length > 0 &&
    normalizeForLabelComparison(verdict.rawLabel) !==
      normalizeForLabelComparison(canonicalLabel);

  return (
    <div className="flex flex-col gap-3">
      <div
        data-testid="verdict-output-banner"
        className="flex flex-wrap items-center gap-2 rounded-md bg-muted/50 px-3.5 py-2.5"
      >
        <OutcomeIcon outcome={verdict.outcome} />
        <Badge
          tone={getVerdictOutcomeTone(verdict.outcome)}
          testId="verdict-outcome-badge"
        >
          {canonicalLabel}
        </Badge>
        {showRawLabel ? (
          <span
            data-testid="verdict-raw-label"
            className="font-mono text-[11px] text-muted-foreground"
          >
            {verdict.rawLabel}
          </span>
        ) : null}
      </div>

      {verdict.summary !== null && verdict.summary.length > 0 ? (
        <p
          data-testid="verdict-output-summary"
          className="max-w-[65ch] whitespace-pre-wrap break-words text-[13px] leading-relaxed text-foreground"
        >
          {verdict.summary}
        </p>
      ) : null}

      {verdict.criteria.length > 0 ? (
        <ul
          data-testid="verdict-output-criteria"
          className="flex flex-col gap-1.5 rounded-md bg-muted/50 px-3.5 py-3"
        >
          {verdict.criteria.map((criterion, index) => (
            <li
              key={`${criterion.label}-${String(index)}`}
              className="flex items-start gap-2 text-xs"
            >
              {criterion.passed === true ? (
                <CheckCircle2
                  className="mt-0.5 size-3.5 shrink-0 text-status-success"
                  aria-hidden="true"
                />
              ) : criterion.passed === false ? (
                <XCircle
                  className="mt-0.5 size-3.5 shrink-0 text-status-error"
                  aria-hidden="true"
                />
              ) : (
                <span
                  aria-hidden="true"
                  className="mt-1.5 size-1.5 shrink-0 rounded-full bg-muted-foreground"
                />
              )}
              <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className="font-medium text-foreground">
                  {criterion.label}
                </span>
                {criterion.detail !== undefined &&
                criterion.detail.length > 0 ? (
                  <span className="text-muted-foreground">
                    {criterion.detail}
                  </span>
                ) : null}
              </div>
            </li>
          ))}
        </ul>
      ) : null}

      {verdict.notes.length > 0 ? (
        <ul
          data-testid="verdict-output-notes"
          className="flex flex-col gap-1 rounded-md bg-muted/50 px-3.5 py-3"
        >
          {verdict.notes.map((note, index) => (
            <li
              key={`${String(index)}-${note}`}
              className="flex items-baseline gap-2 text-xs leading-relaxed text-foreground"
            >
              <span
                aria-hidden="true"
                className="text-muted-foreground select-none"
              >
                ·
              </span>
              <span className="min-w-0 flex-1 break-words">{note}</span>
            </li>
          ))}
        </ul>
      ) : null}

      {verdict.extras.length > 0 ? (
        <dl
          data-testid="verdict-output-extras"
          className="grid grid-cols-[minmax(8rem,auto)_1fr] gap-x-4 gap-y-1.5 rounded-md bg-muted/50 px-3.5 py-3 text-xs"
        >
          {verdict.extras.map((extra) => (
            <div key={extra.key} className="contents">
              <dt className="truncate font-mono text-muted-foreground">
                {extra.key}
              </dt>
              <dd className="min-w-0 break-words tabular-nums text-foreground">
                {isScalarJsonValue(extra.value)
                  ? formatScalarValue(extra.value)
                  : formatCompactValue(extra.value)}
              </dd>
            </div>
          ))}
        </dl>
      ) : null}
    </div>
  );
}

function renderNonTextVerdictFallback(
  value: Exclude<FlowValue, 'Skip'>,
  apiBaseUrl: string,
): ReactElement | null {
  if ('Asset' in value) {
    return <AssetValueSummary asset={value.Asset} apiBaseUrl={apiBaseUrl} />;
  }
  if ('Workspace' in value) {
    return (
      <WorkspaceValueSummary
        snapshot={value.Workspace}
        apiBaseUrl={apiBaseUrl}
      />
    );
  }
  if ('Text' in value || 'Json' in value) {
    return null;
  }
  return value satisfies never;
}

export function VerdictOutputRenderer(
  props: OutputRendererProps,
): ReactElement {
  const { kind, name, value, check, apiBaseUrl } = props;
  const parsed = parseVerdictOutput(value);

  return (
    <OutputFrame
      kind={kind}
      name={name}
      value={value}
      check={check}
      testId="output-renderer-verdict"
    >
      {parsed !== null ? (
        <VerdictDetails verdict={parsed} />
      ) : value !== null && value !== 'Skip' ? (
        renderNonTextVerdictFallback(value, apiBaseUrl)
      ) : null}
    </OutputFrame>
  );
}

export default VerdictOutputRenderer;
