import type { ReactElement } from 'react';
import type { SessionCard, SessionId } from '@prometheon/contracts';
import { useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { LiveNodeBadge } from '../LiveNodeBadge';
import { formatDurationCompact, formatTokensCompact } from '../sessionFormatters';
import type { AgentRowFactsData } from './agentSnapshot';

export type { AgentRowFactsData } from './agentSnapshot';

/**
 * The row's technical ids, in mono: `Claude Code · opus · high`. An agent on a CLI that runs the
 * CLI's own default model says so with `defaultModel` ("default model") in the model's place.
 */
export function formatAgentRowIds(facts: AgentRowFactsData, defaultModel?: string): string {
  const model = facts.model !== null && facts.model.trim().length > 0 ? facts.model : facts.cli !== null ? (defaultModel ?? null) : null;
  return [facts.cli, model, facts.effort].filter((part): part is string => part !== null && part.trim().length > 0).join(' · ');
}

/** The row's figures, right-aligned: `3 min 12 s · 48k tok · Try 2`; each only when there is one. */
export function formatAgentRowFigures(facts: AgentRowFactsData, t: (key: MessageKey, params?: MessageParams) => string): string {
  return [
    facts.durationMs > 0 ? formatDurationCompact(facts.durationMs) : null,
    facts.tokens > 0 ? t('ui.tokens.total', { count: formatTokensCompact(facts.tokens) }) : null,
    facts.tries > 1 ? t('graph.try', { n: facts.tries }) : null,
  ].filter((part): part is string => part !== null).join(' · ');
}

/** The run of an agent that runs now, for the row's live line. */
export interface AgentRowLive {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  readonly cards: readonly SessionCard[];
  readonly shownCardIds?: readonly string[] | undefined;
}

export interface AgentRowFactsProps {
  readonly facts: AgentRowFactsData;
  /** A narrow row (inside a loop) writes its ids only; the figures go in the title. */
  readonly compact?: boolean | undefined;
  /** Set while the agent runs: a third line says what it does now. */
  readonly live?: AgentRowLive | undefined;
  readonly testId: string;
}

/**
 * The lines of a Graph agent row under its name: the CLI, model and effort in mono with the time,
 * tokens and tries on the right (the model stays while it runs), and only while it runs a third
 * line with its state, elapsed time and last action. Plain text, no box: the row's own ink at 70%,
 * so a theme that fills a selected row with its accent and accent ink keeps it readable.
 */
export function AgentRowFacts(props: AgentRowFactsProps): ReactElement {
  const { facts, compact = false, live, testId } = props;
  const { t } = useI18n();
  const ids = formatAgentRowIds(facts, t('summary.defaultModel'));
  const figures = formatAgentRowFigures(facts, t);
  return (
    <>
      <div data-testid={testId} className="mt-0.5 flex min-w-0 items-center justify-between gap-2 text-4xs text-current/70">
        <span data-testid={`${testId}-ids`} title={compact && figures.length > 0 ? `${ids} · ${figures}` : ids} className="min-w-0 truncate font-mono">{ids}</span>
        {!compact && figures.length > 0 ? <span data-testid={`${testId}-figures`} className="shrink-0 tabular-nums">{figures}</span> : null}
      </div>
      {live !== undefined ? (
        <LiveNodeBadge key={live.invocationId} sessionId={live.sessionId} invocationId={live.invocationId} cards={live.cards} shownCardIds={live.shownCardIds} />
      ) : null}
    </>
  );
}
