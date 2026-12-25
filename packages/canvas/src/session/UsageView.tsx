import { useContext, useMemo } from 'react';
import type { ReactElement } from 'react';
import type { InvocationRecord, Session } from '@prometheon/contracts';
import {
  buildRunPriceLookup,
  computeSessionUsage,
  useAgentRosterStore,
  useNavigationStore,
  useSessionStore,
} from '@prometheon/domain';
import { Button, SectionHeading, StatTile } from '@prometheon/ui';
import {
  formatDurationCompact,
  formatSessionStatusDotClass,
  formatTokensCompact,
  formatTokensInteger,
  formatUsd,
} from './sessionFormatters';
import { SessionInvocationContext } from './SessionWorkspace';
import { childSessionState, openTreeSession, rowsInside, useSessionTree } from './SessionTreeBreadcrumb';

const NO_INVOCATIONS: readonly InvocationRecord[] = [];

export interface UsageViewProps {
  readonly session: Session;
}

export function UsageView(props: UsageViewProps): ReactElement {
  const { session } = props;

  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const agents = useAgentRosterStore((state) => state.agents);
  const priceOf = useMemo(
    () => buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents),
    [harnesses, agents],
  );
  // The session's runs, read by the workspace; the chat's replies are among them.
  const invocations = useContext(SessionInvocationContext)?.invocations ?? NO_INVOCATIONS;
  const usage = useMemo(
    () => computeSessionUsage(session, priceOf, invocations, agents),
    [session, priceOf, invocations, agents],
  );
  // The sessions flow steps started below this one, each counted once, on top of its own numbers.
  const client = useSessionStore((state) => state.client);
  const runsFlows = (session.launch_snapshot?.flow.subflow_nodes?.length ?? 0) > 0;
  const tree = useSessionTree(client, session.id, runsFlows, session.updated_at_utc_ms);
  const inside = useMemo(() => (tree === null ? [] : rowsInside(tree.rows, session.id)), [tree, session.id]);
  const sum = inside.reduce(
    (acc, row) => ({ input: acc.input + row.tokens.input_tokens, output: acc.output + row.tokens.output_tokens, ms: acc.ms + row.active_ms, cards: acc.cards + row.cards_count }),
    { input: 0, output: 0, ms: 0, cards: 0 },
  );
  const insideHint = inside.length === 0 ? '' : ` · ${String(inside.length)} inside`;
  const inputTokens = usage.inputTokens + sum.input;
  const outputTokens = usage.outputTokens + sum.output;
  const totalTokens = inputTokens + outputTokens;

  return (
    <div
      data-testid="session-view-usage"
      className="mx-auto max-w-6xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      <section className="space-y-3">
        <SectionHeading
          title="Totals"
          actions={
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                const nav = useNavigationStore.getState();
                nav.closeSession();
                nav.setActivePage('dashboard');
              }}
            >
              Open in the dashboard
            </Button>
          }
        />
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
          <StatTile
            label="Tokens"
            value={formatTokensCompact(totalTokens)}
            hint={`${formatTokensCompact(inputTokens)} in · ${formatTokensCompact(outputTokens)} out · ${formatTokensCompact(usage.cachedTokens)} from cache${insideHint}`}
            valueTestId="usage-total-tokens"
          />
          <StatTile
            label="Wall time"
            value={formatDurationCompact(usage.wallTimeMs + sum.ms)}
            {...(inside.length > 0 ? { hint: `${formatDurationCompact(sum.ms)} inside` } : {})}
            valueTestId="usage-total-time"
          />
          <StatTile
            label="Cards done"
            value={`${String(usage.cardsDone)} of ${String(usage.cardsTotal)}`}
            {...(inside.length > 0 ? { hint: `${String(sum.cards)} more inside` } : {})}
            valueTestId="usage-total-cards"
          />
          <StatTile
            label="Passed QA at once"
            value={`${String(usage.passedQaAtOnce)} of ${String(usage.cardsDone)}`}
            hint={`${String(usage.passedOnRetry)} on retry · ${String(usage.notPassed)} not passed`}
          />
          <StatTile
            label="Cards sent back"
            value={String(usage.cardsSentBack)}
          />
          <StatTile label="Billed" value={formatUsd(usage.billedUsd)} />
          <StatTile
            label="API-equivalent"
            value={
              usage.apiEquivalentUsd === null
                ? 'No price'
                : formatUsd(usage.apiEquivalentUsd)
            }
            hint="What the same tokens would cost on the API"
          />
        </div>
      </section>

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

      {inside.length > 0 ? (
        <section className="space-y-1" data-testid="usage-sessions-inside">
          <SectionHeading title="Sessions inside" count={inside.length} />
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-[11px] text-muted-foreground">
                <th className="px-3 py-2.5 font-medium">Session</th>
                <th className="px-2.5 py-2.5 font-medium">State</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Tokens</th>
                <th className="px-2.5 py-2.5 text-right font-medium">Time</th>
                <th className="px-3 py-2.5 text-right font-medium">Cards</th>
              </tr>
            </thead>
            <tbody className="tabular-nums text-foreground">
              {inside.map((row) => (
                <tr key={row.session_id} className="border-t border-border transition-colors hover:bg-accent/50">
                  <td className="px-3 py-1.5">
                    <button
                      type="button"
                      data-testid={`usage-session-inside-${row.session_id}`}
                      onClick={() => { openTreeSession(client, row.session_id, 'usage'); }}
                      className="cursor-pointer rounded-sm py-1 text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                    >
                      {row.title}
                    </button>
                  </td>
                  <td className="px-2.5 py-1.5 text-secondary-foreground">
                    <span className="inline-flex items-center gap-1.5">
                      <span className={`size-2 shrink-0 rounded-full ${formatSessionStatusDotClass(row.status)}${row.status === 'Running' ? ' animate-pulse' : ''}`} aria-hidden="true" />
                      {childSessionState(row, undefined).text}
                    </span>
                  </td>
                  <td className="px-2.5 py-1.5 text-right">{formatTokensInteger(row.tokens.input_tokens + row.tokens.output_tokens)}</td>
                  <td className="px-2.5 py-1.5 text-right">{formatDurationCompact(row.active_ms)}</td>
                  <td className="px-3 py-1.5 text-right">{String(row.cards_count)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ) : null}

      {/* Agents table */}
      <section className="space-y-1">
        <SectionHeading title="Agents" count={usage.agents.length} />
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-[11px] text-muted-foreground">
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
            <tbody className="text-xs tabular-nums text-foreground">
              {usage.agents.length === 0 ? (
                <tr>
                  <td
                    colSpan={14}
                    className="border-t border-border px-3 py-4 text-[13px] text-muted-foreground"
                  >
                    No agent usage recorded in this session yet.
                  </td>
                </tr>
              ) : (
                usage.agents.map((row) => (
                  <tr
                    key={row.agentName}
                    className="border-t border-border transition-colors hover:bg-accent/50"
                  >
                    <td className="px-3 py-2.5">
                      <span className="font-medium text-foreground">
                        {row.agentName}
                      </span>
                      {row.incomplete ? (
                        <span className="ml-2 text-[11px] text-status-warning">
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
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {formatTokensInteger(row.inputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {formatTokensInteger(row.outputTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-secondary-foreground">
                      {formatTokensInteger(row.cachedTokens)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {formatDurationCompact(row.durationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-secondary-foreground">
                      {formatDurationCompact(row.avgDurationMs)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {String(row.turnsCount)}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {row.validOutputPercent !== null
                        ? `${String(row.validOutputPercent)}%`
                        : '—'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-muted-foreground">
                      {row.errorsCount > 0 ? String(row.errorsCount) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-muted-foreground">
                      {row.limitHits > 0 ? String(row.limitHits) : '-'}
                    </td>
                    <td className="px-2.5 py-2.5 text-right text-foreground">
                      {formatUsd(row.billedUsd)}
                    </td>
                    <td className="px-3 py-2.5 text-right text-foreground">
                      {row.apiEquivalentUsd === null
                        ? 'No price'
                        : formatUsd(row.apiEquivalentUsd)}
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

export default UsageView;
