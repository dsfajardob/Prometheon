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
      className="mx-auto max-w-6xl space-y-5 px-6 py-5"
    >
      {onOpenGlobalDashboard !== undefined ? (
        <div className="flex justify-end">
          <button
            type="button"
            onClick={onOpenGlobalDashboard}
            className="text-xs text-zinc-300 underline decoration-zinc-600 underline-offset-4 hover:text-white"
          >
            Open in the dashboard
          </button>
        </div>
      ) : null}

      {/* Top row: 5 KPI cards, second row: 2 KPI cards (matches usage.png) */}
      <div className="grid grid-cols-5 gap-3">
        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Tokens
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {formatTokensCompact(totalTokens)}
          </div>
          <div className="mt-1.5 text-[11px] text-zinc-500">
            {formatTokensCompact(usage.inputTokens)} in &middot;{' '}
            {formatTokensCompact(usage.outputTokens)} out &middot;{' '}
            {formatTokensCompact(usage.cachedTokens)} from cache
          </div>
        </div>

        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Wall time
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {formatDurationCompact(usage.wallTimeMs)}
          </div>
        </div>

        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Cards done
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {String(usage.cardsDone)} of {String(usage.cardsTotal)}
          </div>
        </div>

        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Passed QA at once
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {String(usage.passedQaAtOnce)} of {String(usage.cardsDone)}
          </div>
          <div className="mt-1.5 text-[11px] text-zinc-500">
            {String(usage.passedOnRetry)} on retry &middot;{' '}
            {String(usage.notPassed)} not passed
          </div>
        </div>

        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Cards sent back
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {String(usage.cardsSentBack)}
          </div>
        </div>
      </div>

      <div className="grid grid-cols-5 gap-3">
        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            Billed
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {formatUsd(usage.billedUsd)}
          </div>
        </div>

        <div className="rounded-xl border border-zinc-800/90 bg-[#121215] p-4">
          <div className="inline-block border-b border-dotted border-zinc-700 pb-0.5 text-[11px] text-zinc-400">
            API-equivalent
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight text-zinc-100">
            {formatUsd(usage.apiEquivalentUsd)}
          </div>
          <div className="mt-1.5 text-[11px] text-zinc-500">
            What the same tokens would cost on the API
          </div>
        </div>
      </div>

      {usage.incompleteAgentNames.length > 0 ? (
        <div
          data-testid="usage-incomplete-warning"
          className="space-y-1 pt-1 text-xs"
        >
          <p className="font-medium text-amber-400">
            This agent does not report all of its metrics. The totals shown may be incomplete.
          </p>
          <p className="text-zinc-400">
            {usage.incompleteAgentNames.join(', ')}
          </p>
        </div>
      ) : null}

      {/* Agents table */}
      <section className="space-y-2.5 pt-1">
        <h3 className="text-xs font-medium text-zinc-300">Agents</h3>
        <div className="overflow-x-auto rounded-xl border border-zinc-800/90 bg-[#121215]">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-zinc-800 text-[11px] text-zinc-400">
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
            <tbody className="divide-y divide-zinc-800/70 font-mono text-[11px] text-zinc-200">
              {usage.agents.length === 0 ? (
                <tr>
                  <td
                    colSpan={14}
                    className="px-4 py-6 text-center font-sans text-xs text-zinc-500"
                  >
                    No agent usage recorded in this session yet.
                  </td>
                </tr>
              ) : (
                usage.agents.map((row) => (
                  <tr
                    key={row.agentName}
                    className="transition-colors hover:bg-zinc-900/50"
                  >
                    <td className="px-3 py-2.5 font-sans">
                      <span className="font-medium text-zinc-100">
                        {row.agentName}
                      </span>
                      {row.incomplete ? (
                        <span className="ml-2 text-[10px] text-amber-400">
                          incomplete
                        </span>
                      ) : null}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-300">
                      {String(row.workCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-300">
                      {String(row.answersCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-200">
                      {formatTokensInteger(row.inputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-200">
                      {formatTokensInteger(row.outputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-300">
                      {formatTokensInteger(row.cachedTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right font-sans text-zinc-200">
                      {formatDurationCompact(row.durationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right font-sans text-zinc-300">
                      {formatDurationCompact(row.avgDurationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-200">
                      {String(row.turnsCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-200">
                      {String(row.validOutputPercent)}%
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-500">
                      {row.errorsCount > 0 ? String(row.errorsCount) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-500">
                      {row.limitHits > 0 ? String(row.limitHits) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-zinc-200">
                      {formatUsd(row.billedUsd)}
                    </td>
                    <td className="px-3 py-2.5 text-right text-zinc-200">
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
