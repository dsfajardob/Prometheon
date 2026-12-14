import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { computeSessionUsage } from '@prometheon/domain';
import {
  formatDurationCompact,
  formatTokensCompact,
  formatTokensInteger,
  formatUsd,
} from './sessionFormatters';

export interface UsageViewProps {
  readonly session: Session;
  readonly onOpenGlobalDashboard?: (() => void) | undefined;
}

export function UsageView(props: UsageViewProps): ReactElement {
  const { session, onOpenGlobalDashboard } = props;

  const usage = useMemo(() => computeSessionUsage(session), [session]);
  const totalTokens = usage.inputTokens + usage.outputTokens;

  return (
    <div
      data-testid="session-view-usage"
      className="mx-auto max-w-6xl space-y-5 px-6 py-5 text-foreground"
    >
      {onOpenGlobalDashboard !== undefined ? (
        <div className="flex justify-end">
          <button
            type="button"
            onClick={onOpenGlobalDashboard}
            className="text-xs text-secondary-foreground underline decoration-border-strong underline-offset-4 hover:text-foreground"
          >
            Open in the dashboard
          </button>
        </div>
      ) : null}

      {/* Top row: 5 KPI cards, second row: 2 KPI cards (matches usage.png) */}
      <div className="grid grid-cols-5 gap-3">
        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Tokens
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {formatTokensCompact(totalTokens)}
          </div>
          <div className="mt-1.5 text-[11px] tabular-nums text-muted-foreground">
            {formatTokensCompact(usage.inputTokens)} in &middot;{' '}
            {formatTokensCompact(usage.outputTokens)} out &middot;{' '}
            {formatTokensCompact(usage.cachedTokens)} from cache
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Wall time
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {formatDurationCompact(usage.wallTimeMs)}
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Cards done
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {String(usage.cardsDone)} of {String(usage.cardsTotal)}
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Passed QA at once
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {String(usage.passedQaAtOnce)} of {String(usage.cardsDone)}
          </div>
          <div className="mt-1.5 text-[11px] tabular-nums text-muted-foreground">
            {String(usage.passedOnRetry)} on retry &middot;{' '}
            {String(usage.notPassed)} not passed
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Cards sent back
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {String(usage.cardsSentBack)}
          </div>
        </div>
      </div>

      <div className="grid grid-cols-5 gap-3">
        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            Billed
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {formatUsd(usage.billedUsd)}
          </div>
        </div>

        <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
          <div className="inline-block border-b border-dotted border-border-strong pb-0.5 text-[11px] text-muted-foreground">
            API-equivalent
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums text-card-foreground">
            {formatUsd(usage.apiEquivalentUsd)}
          </div>
          <div className="mt-1.5 text-[11px] text-muted-foreground">
            What the same tokens would cost on the API
          </div>
        </div>
      </div>

      {usage.incompleteAgentNames.length > 0 ? (
        <div
          data-testid="usage-incomplete-warning"
          className="space-y-1 pt-1 text-xs"
        >
          <p className="font-medium text-status-warning">
            This agent does not report all of its metrics. The totals shown may be incomplete.
          </p>
          <p className="text-muted-foreground">
            {usage.incompleteAgentNames.join(', ')}
          </p>
        </div>
      ) : null}

      {/* Agents table */}
      <section className="space-y-2.5 pt-1">
        <h3 className="text-xs font-medium text-secondary-foreground">
          Agents
        </h3>
        <div className="overflow-x-auto rounded-xl border border-border bg-card shadow-2xs">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-border text-[11px] text-muted-foreground">
                <th className="px-3 py-2.5 font-medium">Agent</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Work</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Answers</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Input</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Output</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Cached</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Time</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Average</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Turns</th>
                <th className="px-2.5 py-2.5 text-right font-medium">
                  Valid outputs
                </th>
                <th className="px-2.5 py-2.5 text-right font-medium">Errors</th>
                <th className="px-2.5 py-2.5 text-right font-medium">
                  Limit hits
                </th>
                <th className="px-2.5 py-2.5 text-right font-medium">Billed</th>
                <th className="px-3 py-2.5 text-right font-medium">API-equ</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border font-mono text-[11px] tabular-nums text-card-foreground">
              {usage.agents.length === 0 ? (
                <tr>
                  <td
                    colSpan={14}
                    className="px-4 py-6 text-center font-sans text-xs text-muted-foreground"
                  >
                    No agent usage recorded in this session yet.
                  </td>
                </tr>
              ) : (
                usage.agents.map((row) => (
                  <tr
                    key={row.agentName}
                    className="transition-colors hover:bg-accent/50"
                  >
                    <td className="px-3 py-2.5 font-sans">
                      <span className="font-medium text-card-foreground">
                        {row.agentName}
                      </span>
                      {row.incomplete ? (
                        <span className="ml-2 text-[10px] text-status-warning">
                          incomplete
                        </span>
                      ) : null}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-secondary-foreground">
                      {String(row.workCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-secondary-foreground">
                      {String(row.answersCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-card-foreground">
                      {formatTokensInteger(row.inputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-card-foreground">
                      {formatTokensInteger(row.outputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-secondary-foreground">
                      {formatTokensInteger(row.cachedTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right font-sans tabular-nums text-card-foreground">
                      {formatDurationCompact(row.durationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right font-sans tabular-nums text-secondary-foreground">
                      {formatDurationCompact(row.avgDurationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-card-foreground">
                      {String(row.turnsCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-card-foreground">
                      {String(row.validOutputPercent)}%
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-muted-foreground">
                      {row.errorsCount > 0 ? String(row.errorsCount) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-muted-foreground">
                      {row.limitHits > 0 ? String(row.limitHits) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-card-foreground">
                      {formatUsd(row.billedUsd)}
                    </td>
                    <td className="px-3 py-2.5 text-right text-card-foreground">
                      {formatUsd(row.apiEquivalentUsd)}
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
