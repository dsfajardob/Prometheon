import type { ReactElement } from 'react';
import type {
  CustomAgentKpi,
  CustomAgentReportedToolCall,
  InvocationRecord,
} from '@prometheon/contracts';
import { Badge, Button, Panel } from '@prometheon/ui';
import { AlertTriangle, Terminal } from 'lucide-react';

export interface PluginTraceEntry {
  readonly label: string;
  readonly step: number;
  readonly target: string;
  readonly detail?: string | undefined;
}

export interface CustomMetricsSectionProps {
  readonly invocation?: InvocationRecord | null | undefined;
  readonly partialTotals?:
    | {
        readonly inputTokens: number;
        readonly outputTokens: number;
      }
    | null
    | undefined;
  readonly pluginTraceTitle?: string | undefined;
  readonly pluginTraceEntries?: readonly PluginTraceEntry[] | undefined;
  readonly onViewStderrLogs?: (() => void) | undefined;
}

const NUMBER_FORMATTER = new Intl.NumberFormat('en-US', {
  maximumFractionDigits: 4,
});

function formatNumber(value: number): string {
  if (!Number.isFinite(value)) {
    return String(value);
  }
  return NUMBER_FORMATTER.format(value);
}

function formatTokenCount(value: number): string {
  if (!Number.isFinite(value) || value < 0) {
    return '0';
  }
  return NUMBER_FORMATTER.format(Math.round(value));
}

function formatDurationMs(durationMs: number): string {
  if (!Number.isFinite(durationMs) || durationMs < 0) {
    return '0ms';
  }
  if (durationMs < 1000) {
    return `${String(Math.round(durationMs))}ms`;
  }
  if (durationMs < 60_000) {
    return `${(durationMs / 1000).toFixed(1)}s`;
  }
  const mins = Math.floor(durationMs / 60_000);
  const secs = Math.round((durationMs % 60_000) / 1000);
  return `${String(mins)}m ${String(secs)}s`;
}

function renderIncompleteMetrics(
  invocation: InvocationRecord,
  partialTotals: CustomMetricsSectionProps['partialTotals'],
): ReactElement {
  const noInvocationUsage =
    invocation.input_tokens === 0 && invocation.output_tokens === 0;
  const hasExplicitPartial =
    partialTotals != null &&
    (partialTotals.inputTokens > 0 || partialTotals.outputTokens > 0);
  const showPartialTotals = !noInvocationUsage || hasExplicitPartial;
  const partialInput =
    partialTotals != null && hasExplicitPartial
      ? partialTotals.inputTokens
      : invocation.input_tokens;
  const partialOutput =
    partialTotals != null && hasExplicitPartial
      ? partialTotals.outputTokens
      : invocation.output_tokens;
  const partialSum = partialInput + partialOutput;

  return (
    <div className="space-y-2">
      <div
        role="status"
        data-testid="custom-metrics-incomplete-banner"
        className="flex items-start gap-2 rounded-md border border-status-warning/35 bg-status-warning/12 px-2.5 py-2 text-xs text-foreground"
      >
        <AlertTriangle
          aria-hidden="true"
          className="mt-0.5 size-3.5 shrink-0 text-status-warning"
        />
        <span className="leading-4">
          Totals may be incomplete — custom program did not report token usage.
        </span>
      </div>

      <div className="flex flex-wrap items-center gap-2 text-xs">
        {noInvocationUsage ? (
          <Badge tone="warning" testId="custom-metrics-no-usage">
            No usage reported
          </Badge>
        ) : null}
        {showPartialTotals ? (
          <span
            data-testid="custom-metrics-partial-totals"
            className="inline-flex items-center gap-1.5 rounded-sm bg-muted px-2 py-0.5 font-mono text-[11px] leading-4 tabular-nums text-foreground"
          >
            {`${formatTokenCount(partialInput)}+ in / ${formatTokenCount(partialOutput)}+ out · ${formatTokenCount(partialSum)}+ tok`}
          </span>
        ) : null}
      </div>
    </div>
  );
}

function renderKpiGrid(kpis: readonly CustomAgentKpi[]): ReactElement {
  return (
    <div data-testid="custom-metrics-kpis" className="space-y-1.5">
      <p className="text-[11px] font-medium text-muted-foreground">KPIs</p>
      <dl className="grid grid-cols-2 gap-2">
        {kpis.map((kpi, index) => (
          <div
            key={`kpi-${String(index)}-${kpi.label}`}
            className="rounded-md border border-border bg-muted/40 px-2.5 py-1.5"
          >
            <dt className="truncate text-[11px] text-muted-foreground">
              {kpi.label}
            </dt>
            <dd className="mt-0.5 flex items-baseline gap-1 font-mono text-xs font-semibold tabular-nums text-foreground">
              <span>{formatNumber(kpi.value)}</span>
              {kpi.unit !== undefined &&
              kpi.unit !== null &&
              kpi.unit.trim().length > 0 ? (
                <span className="text-[11px] font-normal text-muted-foreground">
                  {kpi.unit}
                </span>
              ) : null}
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

function renderToolCalls(
  toolCalls: readonly CustomAgentReportedToolCall[],
): ReactElement {
  return (
    <div data-testid="custom-metrics-tool-calls" className="space-y-1.5">
      <p className="text-[11px] font-medium text-muted-foreground">
        Reported tool calls ({String(toolCalls.length)})
      </p>
      <ul className="space-y-1.5">
        {toolCalls.map((call, index) => (
          <li
            key={`tool-call-${String(index)}-${call.name}`}
            className="rounded-md border border-border bg-muted/40 px-2.5 py-1.5 text-xs"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="truncate font-mono font-medium text-foreground">
                {call.name}
              </span>
              {call.duration_ms !== undefined && call.duration_ms !== null ? (
                <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                  {formatDurationMs(call.duration_ms)}
                </span>
              ) : null}
            </div>
            {call.summary !== undefined &&
            call.summary !== null &&
            call.summary.trim().length > 0 ? (
              <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                {call.summary}
              </p>
            ) : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

function renderPluginTrace(
  title: string,
  entries: readonly PluginTraceEntry[],
): ReactElement {
  const ordered = [...entries].sort((a, b) => a.step - b.step);
  return (
    <div data-testid="plugin-inspector-trace" className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-[11px] font-medium text-muted-foreground">{title}</p>
        <Badge tone="neutral" className="tabular-nums">
          {String(ordered.length)}
        </Badge>
      </div>
      <ol className="space-y-1.5">
        {ordered.map((entry, index) => (
          <li
            key={`trace-${String(entry.step)}-${String(index)}-${entry.target}`}
            className="rounded-md border border-border bg-muted/40 px-2.5 py-1.5 text-xs"
          >
            <div className="flex items-baseline gap-2">
              <span className="shrink-0 font-mono text-[11px] font-semibold tabular-nums text-muted-foreground">
                #{String(entry.step)}
              </span>
              {entry.label.trim().length > 0 ? (
                <span className="shrink-0 text-[11px] font-medium text-muted-foreground">
                  {entry.label}
                </span>
              ) : null}
              <span className="min-w-0 truncate font-mono text-foreground">
                {entry.target}
              </span>
            </div>
            {entry.detail !== undefined && entry.detail.trim().length > 0 ? (
              <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                {entry.detail}
              </p>
            ) : null}
          </li>
        ))}
      </ol>
    </div>
  );
}

export function CustomMetricsSection(
  props: CustomMetricsSectionProps,
): ReactElement | null {
  const {
    invocation,
    partialTotals,
    pluginTraceTitle = 'Plugin trace',
    pluginTraceEntries,
    onViewStderrLogs,
  } = props;

  const hasTrace =
    pluginTraceEntries !== undefined && pluginTraceEntries.length > 0;
  if (invocation == null && !hasTrace) {
    return null;
  }

  const kpis = invocation?.custom_kpis ?? [];
  const toolCalls = invocation?.reported_tool_calls ?? [];
  const reasoningText = invocation?.reasoning_text?.trim() ?? '';
  const isIncomplete = invocation?.incomplete_metrics === true;
  const hasStderrAction = invocation != null && onViewStderrLogs !== undefined;

  if (
    !isIncomplete &&
    kpis.length === 0 &&
    toolCalls.length === 0 &&
    reasoningText.length === 0 &&
    !hasStderrAction &&
    !hasTrace
  ) {
    return null;
  }

  const resolvedTraceTitle =
    pluginTraceTitle.trim().length > 0 ? pluginTraceTitle : 'Plugin trace';

  return (
    <Panel
      title="Execution Telemetry & Custom Metrics"
      testId="custom-metrics-section"
      headerRight={
        hasStderrAction ? (
          <Button
            variant="outline"
            size="xs"
            onClick={onViewStderrLogs}
            testId="custom-metrics-view-logs"
          >
            <Terminal aria-hidden="true" />
            <span>View raw stderr log</span>
          </Button>
        ) : undefined
      }
    >
      <div className="space-y-3">
        {invocation != null && isIncomplete
          ? renderIncompleteMetrics(invocation, partialTotals)
          : null}

        {kpis.length > 0 ? renderKpiGrid(kpis) : null}

        {toolCalls.length > 0 ? renderToolCalls(toolCalls) : null}

        {reasoningText.length > 0 ? (
          <div data-testid="custom-metrics-reasoning" className="space-y-1">
            <p className="text-[11px] font-medium text-muted-foreground">
              Reasoning
            </p>
            <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-muted p-2.5 text-xs leading-5 text-foreground">
              {reasoningText}
            </pre>
          </div>
        ) : null}

        {hasTrace && pluginTraceEntries !== undefined
          ? renderPluginTrace(resolvedTraceTitle, pluginTraceEntries)
          : null}
      </div>
    </Panel>
  );
}
