import type { ReactElement } from 'react';
import type { TestCaseEntry, TestCaseState, TestIterationDelta, TestRunReport } from '@prometheon/contracts';
import { formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';

export interface TestResultsPanelProps {
  readonly runs: readonly TestRunReport[];
  readonly compact?: boolean | undefined;
  readonly testIdPrefix?: string | undefined;
}

export function formatTestDeltaLabel(delta: TestIterationDelta | null | undefined): string | null {
  if (delta === null || delta === undefined) return null;
  const parts: string[] = [];
  if (delta.fixed > 0) parts.push(translate(getLocale(), 'testResults.fixed', { count: delta.fixed }));
  if (delta.broken > 0) parts.push(translate(getLocale(), 'testResults.broke', { count: delta.broken }));
  return parts.length > 0 ? parts.join(', ') : null;
}

function stateRank(state: TestCaseState): number {
  switch (state) {
    case 'failed': return 0;
    case 'passed': return 1;
    case 'skipped': return 2;
    default: { const unreachable: never = state; return unreachable; }
  }
}

function entryStateMeta(state: TestCaseState): { readonly label: string; readonly dotClass: string; readonly textClass: string } {
  switch (state) {
    case 'failed': return { label: translate(getLocale(), 'invocation.failed'), dotClass: 'bg-status-error', textClass: 'text-status-error' };
    case 'passed': return { label: translate(getLocale(), 'testResults.passed'), dotClass: 'bg-status-success', textClass: 'text-status-success' };
    case 'skipped': return { label: translate(getLocale(), 'testResults.skipped'), dotClass: 'bg-status-idle', textClass: 'text-muted-foreground' };
    default: { const unreachable: never = state; return unreachable; }
  }
}

function formatEntryDuration(ms: number | null | undefined): string | null {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms < 0) return null;
  if (ms < 1_000) return `${String(Math.round(ms))} ms`;
  const seconds = ms / 1_000;
  const digits = seconds >= 10 ? 1 : 2;
  return `${formatNumber(seconds, getLocale(), { minimumFractionDigits: digits, maximumFractionDigits: digits })} s`;
}

function sortEntriesFailuresFirst(entries: readonly TestCaseEntry[]): readonly TestCaseEntry[] {
  return [...entries].sort((a, b) => stateRank(a.state) - stateRank(b.state));
}

function partitionRuns(runs: readonly TestRunReport[]): {
  readonly latest: readonly TestRunReport[];
  readonly previous: readonly TestRunReport[];
} {
  const seen = new Set<string>();
  const latest: TestRunReport[] = [];
  const previous: TestRunReport[] = [];
  for (const run of runs) {
    const key = `${run.card_id ?? run.turn_id}:${run.folder_id}`;
    if (!seen.has(key)) { seen.add(key); latest.push(run); } else { previous.push(run); }
  }
  return { latest, previous };
}

function TestRunBlock(props: {
  readonly run: TestRunReport;
  readonly compact: boolean;
  readonly prefix: string;
  readonly separated: boolean;
}): ReactElement {
  const { run, compact, prefix, separated } = props;
  const { t } = useI18n();
  const deltaLabel = formatTestDeltaLabel(run.delta);
  const deltaHasBreakage = (run.delta?.broken ?? 0) > 0;
  const statusLabel = run.passed
    ? t('testResults.passed')
    : run.exit_code !== null && run.exit_code !== undefined
      ? t('testResults.failedExit', { code: run.exit_code })
      : t('invocation.failed');
  const sortedEntries = run.parsed ? sortEntriesFailuresFirst(run.entries) : [];

  const entriesList = (
    <ol data-testid={`${prefix}-entries-${run.id}`} className="space-y-1">
      {sortedEntries.map((entry, idx) => {
        const meta = entryStateMeta(entry.state);
        const duration = formatEntryDuration(entry.duration_ms);
        const msg = entry.message?.trim() ?? '';
        return (
          <li key={`${entry.name}-${String(idx)}`} data-testid={`${prefix}-entry-${run.id}-${String(idx)}`} data-state={entry.state} className="space-y-1">
            <div className="flex items-center gap-2 text-2xs">
              <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${meta.dotClass}`} />
              <span className="min-w-0 flex-1 truncate font-mono text-foreground" title={entry.name}>{entry.name}</span>
              <span className={`shrink-0 font-medium ${meta.textClass}`}>{meta.label}</span>
              {duration !== null ? (
                <span data-testid={`${prefix}-entry-duration-${run.id}-${String(idx)}`} className="shrink-0 font-mono tabular-nums text-muted-foreground">{duration}</span>
              ) : null}
            </div>
            {msg.length > 0 ? (
              <pre {...part('code')} data-testid={`${prefix}-entry-message-${run.id}-${String(idx)}`} className="ml-3.5 overflow-x-auto whitespace-pre-wrap break-words rounded-sm bg-muted/50 px-2 py-1 font-mono text-2xs text-muted-foreground">{msg}</pre>
            ) : null}
          </li>
        );
      })}
    </ol>
  );

  const rawOutputBlock = (
    <pre {...part('code')} data-testid={`${prefix}-raw-${run.id}`} className="max-h-60 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted/50 p-2.5 font-mono text-2xs text-foreground">
      {run.raw_output !== null && run.raw_output !== undefined && run.raw_output.length > 0 ? run.raw_output : t('testResults.noOutput')}
    </pre>
  );

  return (
    <div data-testid={`${prefix}-run-${run.id}`} className={`space-y-1.5 ${separated ? 'border-t border-border pt-2' : ''}`}>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span data-testid={`${prefix}-status-${run.id}`} className={`rounded-sm px-1.5 py-0.5 text-2xs font-medium tabular-nums ${run.passed ? 'bg-status-success/14 text-status-success' : 'bg-status-error/14 text-status-error'}`}>
          {statusLabel}
        </span>
        {deltaLabel !== null ? (
          <span data-testid={`${prefix}-delta-${run.id}`} className={`rounded-sm px-1.5 py-0.5 text-2xs font-medium tabular-nums ${deltaHasBreakage ? 'bg-status-warning/14 text-status-warning' : 'bg-status-success/14 text-status-success'}`}>
            {deltaLabel}
          </span>
        ) : null}
        {run.parsed ? (
          <span data-testid={`${prefix}-counts-${run.id}`} className="text-2xs tabular-nums text-muted-foreground">
            {run.failed_count > 0 ? <><span className="font-medium text-status-error">{t('testResults.failedCount', { count: run.failed_count })}</span>{' · '}</> : null}
            {t('testResults.passedOf', { passed: run.passed_count, total: run.total_count })}
            {run.skipped_count > 0 ? ` · ${t('testResults.skippedCount', { count: run.skipped_count })}` : null}
          </span>
        ) : null}
        <span data-testid={`${prefix}-run-id-${run.id}`} title={t('testResults.originRun', { id: run.run_id })} className="ml-auto font-mono text-2xs tabular-nums text-muted-foreground">
          {run.run_id}
        </span>
      </div>
      {!compact && run.command.trim().length > 0 ? (
        <p className="truncate font-mono text-2xs tabular-nums text-muted-foreground" title={run.command}>
          {run.command}
          {run.runner_format !== null && run.runner_format !== undefined ? ` · ${run.runner_format}` : ''}
          {run.iteration > 0 ? ` · ${t('testResults.iter', { n: run.iteration })}` : ''}
        </p>
      ) : null}
      {run.parsed ? (
        sortedEntries.length > 0 ? (
          compact ? (
            <details className="text-2xs">
              <summary {...part('row')} className="cursor-pointer tabular-nums text-muted-foreground">{t(sortedEntries.length === 1 ? 'testResults.tests.one' : 'testResults.tests.other', { count: sortedEntries.length })}</summary>
              <div className="mt-1.5">{entriesList}</div>
            </details>
          ) : entriesList
        ) : null
      ) : compact ? (
        <details className="text-2xs">
          <summary {...part('row')} className="cursor-pointer text-muted-foreground">{t('testResults.raw')}</summary>
          <div className="mt-1.5">{rawOutputBlock}</div>
        </details>
      ) : rawOutputBlock}
    </div>
  );
}

/** Presentational panel for persisted check-command and JUnit XML test runs. */
export function TestResultsPanel(props: TestResultsPanelProps): ReactElement {
  const { runs, compact = false, testIdPrefix = 'test-results' } = props;
  const { t } = useI18n();
  if (runs.length === 0) return <></>;
  const { latest, previous } = partitionRuns(runs);
  const visible = compact ? latest.slice(0, 1) : latest;
  return (
    <div data-testid={testIdPrefix} className="space-y-2 text-xs">
      {visible.map((run, idx) => (
        <TestRunBlock key={run.id} run={run} compact={compact} prefix={testIdPrefix} separated={idx > 0} />
      ))}
      {!compact && previous.length > 0 ? (
        <details data-testid={`${testIdPrefix}-previous`} className="border-t border-border pt-2">
          <summary {...part('row')} className="cursor-pointer text-2xs tabular-nums text-muted-foreground">{t('testResults.previous', { count: previous.length })}</summary>
          <div className="mt-2 space-y-2">
            {previous.map((run, idx) => (
              <TestRunBlock key={run.id} run={run} compact={false} prefix={testIdPrefix} separated={idx > 0} />
            ))}
          </div>
        </details>
      ) : null}
    </div>
  );
}
