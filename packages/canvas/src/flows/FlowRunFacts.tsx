import type { ReactElement } from 'react';
import type { AgentId, FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';
import { RelativeTime, formatNumber, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import { AgentAvatarStack } from '../home/RunningNowSection';

type Translate = (key: MessageKey, params?: MessageParams) => string;

function pluralize(t: Translate, locale: Locale, count: number, one: MessageKey, other: MessageKey): string {
  return t(count === 1 ? one : other, { count: formatNumber(count, locale) });
}

/** The agents a flow's graph names, each once, in node order; none without a graph. */
export function flowAgentIds(graph: FlowGraph | null): readonly AgentId[] {
  const ids: AgentId[] = [];
  for (const node of graph?.nodes ?? []) {
    const id = node.kind.Agent?.agent_id;
    if (id !== null && id !== undefined && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** Where Flows opens when another screen asks: the New flow or the Import JSON dialog. */
export type FlowsStartWith = 'new_flow' | 'import_json';

export interface FlowRunFactsProps {
  readonly flowId: FlowId;
  /** The daemon's listing of the flow: its run count and last run, when it reports them. */
  readonly summary: FlowSummary | undefined;
  readonly graph: FlowGraph | null;
}

/** A flow card's agents, run count and last run, each only when known: nothing is made up. */
export function FlowRunFacts(props: FlowRunFactsProps): ReactElement | null {
  const { flowId, summary, graph } = props;
  const { locale, t } = useI18n();
  const agentIds = flowAgentIds(graph);
  const runs = summary?.session_count ?? 0;
  const lastRun = summary?.last_run_at_utc_ms ?? null;
  if (agentIds.length === 0 && runs === 0 && lastRun === null) return null;
  return (
    <span data-testid={`flow-run-facts-${flowId}`} className="flex min-w-0 items-center gap-2 text-2xs tabular-nums text-muted-foreground">
      <AgentAvatarStack agentIds={agentIds} testId={`flow-agents-${flowId}`} />
      {runs > 0 ? <span data-testid={`flow-runs-${flowId}`}>{pluralize(t, locale, runs, 'flows.runs.one', 'flows.runs.other')}</span> : null}
      {lastRun !== null ? (
        <span className="inline-flex items-center gap-1">
          <span>{t('flows.lastRun')}</span>
          <RelativeTime utcMs={lastRun} testId={`flow-last-run-${flowId}`} />
        </span>
      ) : null}
    </span>
  );
}
