import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BoardColumn, InvocationRecord, PromptSourceBreakdownResponse, Session, SessionUsageReport, SubAgentShare, UsageTotals,
} from '@prometheon/contracts';
import {
  type PromptPartsClient,
  type UsageApiClient,
  buildRunPriceLookup,
  computeSessionUsage,
  createPromptPartsClient,
  createUsageApiClient,
  NOT_REPORTED,
  formatReported,
  moneyShown,
  reportedTotal,
  useAgentRosterStore,
  useSessionStore,
} from '@prometheon/domain';
import { PROMPT_COUNT_SCOPE, PromptSourceShares, estimatedRows } from '@prometheon/inspectors';
import { Badge, Button, SectionHeading, StatTile, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import {
  formatDurationCompact,
  formatSessionStatusDotClass,
  formatTokensCompact,
  formatTokensInteger,
  formatUsd,
} from './sessionFormatters';
import { SessionInvocationContext } from './SessionWorkspace';
import { childSessionState, openTreeSession, rowsInside, useSessionTree } from './SessionTreeBreadcrumb';
import { resolveApiBaseUrl } from '../origin';
import { openDashboard } from '../dashboard/dashboardLinks';

const NO_INVOCATIONS: readonly InvocationRecord[] = [];

export interface UsageViewProps {
  readonly session: Session;
  /** Reads the session's usage report; by default the daemon's, once a session client exists. */
  readonly usageClient?: UsageApiClient | undefined;
  /** Reads the tokens each prompt source put into the session's runs; by default the daemon's. */
  readonly promptPartsClient?: Pick<PromptPartsClient, 'summary'> | undefined;
}

/** How often at most the usage report is read again while the session changes. */
export const USAGE_REREAD_MS = 3000;

/** `key`, changed at most once every `ms`: the latest change is taken when the wait is over. */
function useThrottledKey(key: number, ms: number): number {
  const [shown, setShown] = useState(key);
  const lastRead = useRef(0);
  useEffect(() => {
    if (key === shown) return undefined;
    const wait = Math.max(0, lastRead.current + ms - Date.now());
    const timer = setTimeout(() => {
      lastRead.current = Date.now();
      setShown(key);
    }, wait);
    return (): void => { clearTimeout(timer); };
  }, [key, shown, ms]);
  return shown;
}

/** The daemon's SQL usage report of the session, read again as the session changes (at most every few seconds). */
function useUsageReport(client: UsageApiClient | null, sessionId: string, changedAt: number): SessionUsageReport | null {
  const refreshKey = useThrottledKey(changedAt, USAGE_REREAD_MS);
  const [read, setRead] = useState<{ readonly refreshKey: number; readonly report: SessionUsageReport } | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.sessionUsage(sessionId).then((report) => { if (live) setRead({ refreshKey, report }); }, () => undefined);
    return (): void => { live = false; };
  }, [client, sessionId, refreshKey]);
  return read?.report.session_id === sessionId ? read.report : null;
}

/** The session's prompt tokens by source, read again with the usage report; from its project's store when known. */
function usePromptSources(
  client: Pick<PromptPartsClient, 'summary'> | null, sessionId: string, projectId: string | null | undefined, changedAt: number,
): PromptSourceBreakdownResponse | null {
  const refreshKey = useThrottledKey(changedAt, USAGE_REREAD_MS);
  const [read, setRead] = useState<{ readonly refreshKey: number; readonly breakdown: PromptSourceBreakdownResponse } | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.summary({ session_id: sessionId, project_id: projectId ?? undefined })
      .then((breakdown) => { if (live) setRead({ refreshKey, breakdown }); }, () => undefined);
    return (): void => { live = false; };
  }, [client, sessionId, projectId, refreshKey]);
  return read?.breakdown.session_id === sessionId ? read.breakdown : null;
}

/** How the total line says the tokens were come by: estimated rows are marked only when some were counted. */
const ESTIMATED_NOTE: Readonly<Record<'all' | 'some' | 'none', string>> = { all: ' · estimated', some: ' · some estimated', none: '' };

/** A compact share of the prompt tokens by source; an honest line when none were recorded. */
function PromptSourcesSection(props: { readonly breakdown: PromptSourceBreakdownResponse }): ReactElement {
  const { breakdown } = props;
  return (
    <section className="space-y-1" data-testid="usage-prompt-sources">
      <SectionHeading title="Prompt sources" />
      {breakdown.invocations === 0 ? (
        <p className="text-xs text-muted-foreground" data-testid="usage-prompt-sources-empty">No prompt parts are recorded for this session yet.</p>
      ) : (
        <>
          <p className="text-xs tabular-nums text-muted-foreground" data-testid="usage-prompt-sources-total">
            {`${formatTokensInteger(breakdown.total_tokens)} prompt tokens over ${String(breakdown.invocations)} ${breakdown.invocations === 1 ? 'run' : 'runs'}${ESTIMATED_NOTE[estimatedRows(breakdown.shares)]}`}
          </p>
          <p className="text-xs text-muted-foreground" data-testid="usage-prompt-sources-scope">{PROMPT_COUNT_SCOPE}</p>
          <PromptSourceShares shares={breakdown.shares} testId="usage-prompt-sources-shares" />
        </>
      )}
    </section>
  );
}

const COLUMN_LABELS: Record<BoardColumn, MessageKey> = {
  Backlog: 'board.column.backlog', InProgress: 'board.column.inProgress', ToTest: 'board.column.toTest', HumanReview: 'usage.yourReview', Done: 'session.done', Blocked: 'board.column.blocked',
};

const tokensCell = (value: number | null | undefined): string => formatReported(value, formatTokensInteger);
const cell = 'px-2.5 py-2 text-right';
const head = 'px-2.5 py-2.5 text-right font-medium';

interface TotalsTableProps {
  readonly title: string;
  readonly testId: string;
  readonly rows: readonly UsageTotals[];
  readonly label: (key: string | null | undefined) => string;
  /** Shows each group's billed and API-equivalent money, as the daemon priced its records. */
  readonly money?: boolean | undefined;
}

/** One SQL breakdown: a count not reported reads so; a valid-output share is never made up. */
function TotalsTable(props: TotalsTableProps): ReactElement | null {
  const { rows, label, money } = props;
  const { t } = useI18n();
  if (rows.length === 0) return null;
  return (
    <section className="space-y-1" data-testid={props.testId}>
      <SectionHeading title={props.title} count={rows.length} />
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-left text-xs">
          <thead>
            <tr className="text-[11px] text-muted-foreground">
              <th className="px-3 py-2.5 font-medium">{t('agentForm.name')}</th>
              <th className={head}>{t('settings.storage.counts.runs')}</th>
              <th className={head}>{t('inspector.kind.Input')}</th>
              <th className={head}>{t('inspector.output')}</th>
              <th className={head}>{t('usage.col.cached')}</th>
              <th className={head}>{t('home.strip.time')}</th>
              <th className={head}>{t('usage.col.validOutputs')}</th>
              <th className={head}>{t('usage.col.limitHits')}</th>
              {money === true ? <><th className={head}>{t('usage.billed')}</th><th className={head}>{t('workspacePages.col.apiEq')}</th></> : null}
            </tr>
          </thead>
          <tbody className="tabular-nums text-foreground">
            {rows.map((row) => {
              const name = label(row.key);
              const shown = moneyShown(row);
              return (
                <tr key={row.key ?? ''} className="border-t border-border transition-colors hover:bg-accent/50">
                  <td className="px-3 py-2 font-medium">{name}</td>
                  <td className={cell}>{String(row.invocations)}</td>
                  <td className={cell}>{tokensCell(row.tokens.input_tokens)}</td>
                  <td className={cell}>{tokensCell(row.tokens.output_tokens)}</td>
                  <td className={`${cell} text-secondary-foreground`}>{tokensCell(row.tokens.cached_tokens)}</td>
                  <td className={cell}>{formatDurationCompact(row.duration_ms)}</td>
                  <td className={cell}>{row.checked_outputs === 0 ? '—' : t('usage.of', { n: row.valid_outputs, total: row.checked_outputs })}</td>
                  <td className={`${cell} text-muted-foreground`}>{row.limit_hits > 0 ? String(row.limit_hits) : '-'}</td>
                  {money === true ? (
                    <>
                      <td className={cell}>{shown.billed}</td>
                      <td className={cell}>{shown.apiEquivalent}</td>
                    </>
                  ) : null}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </section>
  );
}

interface SmallTableProps {
  readonly title: string;
  readonly testId: string;
  readonly headings: readonly string[];
  readonly rows: readonly (readonly [string, readonly string[]])[];
}

/** A plain table: a name, then figures. */
function SmallTable(props: SmallTableProps): ReactElement | null {
  if (props.rows.length === 0) return null;
  return (
    <section className="space-y-1" data-testid={props.testId}>
      <SectionHeading title={props.title} count={props.rows.length} />
      <table className="w-full border-collapse text-left text-xs">
        <thead>
          <tr className="text-[11px] text-muted-foreground">
            {props.headings.map((h, i) => <th key={h} className={i === 0 ? 'px-3 py-2.5 font-medium' : head}>{h}</th>)}
          </tr>
        </thead>
        <tbody className="tabular-nums text-foreground">
          {props.rows.map(([key, cells]) => (
            <tr key={key} className="border-t border-border">
              {cells.map((c, i) => <td key={`${key}-${String(i)}`} className={i === 0 ? 'px-3 py-2 font-medium' : cell}>{c}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

/** " · N sub-agents, X of these tokens, M runs not reported": a part of the figure, never added. */
function subAgentHint(share: SubAgentShare | null | undefined, counted: number, t: (key: MessageKey, params?: MessageParams) => string): string {
  const n = share?.sub_agents ?? counted;
  if (n === 0) return '';
  let hint = ` · ${t(n === 1 ? 'usage.subAgents.one' : 'usage.subAgents.other', { n })}`;
  if (share == null) return hint;
  if (share.included_tokens !== undefined || share.added_tokens !== undefined) {
    hint += `, ${t('usage.ofTheseTokens', { tokens: formatTokensCompact((share.included_tokens ?? 0) + (share.added_tokens ?? 0)) })}`;
  }
  const silent = share.not_reported_runs;
  return silent === 0 ? hint : `${hint}, ${t(silent === 1 ? 'usage.runsNotReported.one' : 'usage.runsNotReported.other', { n: silent })}`;
}

export function UsageView(props: UsageViewProps): ReactElement {
  const { session } = props;
  const { t: tr } = useI18n();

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
  const storeClient = client;
  const usageClient = useMemo(
    () => props.usageClient ?? (storeClient == null ? null : createUsageApiClient(resolveApiBaseUrl())),
    [props.usageClient, storeClient],
  );
  const report = useUsageReport(usageClient, session.id, session.updated_at_utc_ms);
  const promptClient = useMemo(
    () => props.promptPartsClient ?? (storeClient == null ? null : createPromptPartsClient(resolveApiBaseUrl())),
    [props.promptPartsClient, storeClient],
  );
  const promptSources = usePromptSources(promptClient, session.id, session.project_id, session.updated_at_utc_ms);
  // The sub-agents its runs started: the daemon's share once read, else the count the ends recorded.
  const subAgentCount = invocations.reduce((n, inv) => n + (inv.sub_agent_count ?? 0), 0);
  const insideHint = (inside.length === 0 ? '' : ` · ${tr('home.inside.count', { count: inside.length })}`)
    + subAgentHint(report?.sub_agents, subAgentCount, tr);
  // A record is kept when a run ends: while one runs, an empty report is not "nothing ran".
  const running = session.turns.some((t) => t.status === 'Running' || t.agents.some((a) => a.status === 'Running'));
  // The header: the daemon's SQL totals once read (a count not reported stays so), else the session's own.
  // A report of no runs holds no counts at all: nothing has run yet, which is not "not reported".
  const reported = report !== null && report.totals.invocations > 0 ? report.totals.tokens : undefined;
  const inputTokens = (reported === undefined ? usage.inputTokens : reported.input_tokens ?? null);
  const outputTokens = (reported === undefined ? usage.outputTokens : reported.output_tokens ?? null);
  const cachedTokens = reported === undefined ? usage.cachedTokens : reported.cached_tokens ?? null;
  const ownTotal = reported === undefined ? usage.inputTokens + usage.outputTokens : reportedTotal(reported);
  const addInside = (n: number | null, more: number): number | null => (n === null ? null : n + more);
  const totalTokens = addInside(ownTotal, sum.input + sum.output);
  const compact = (n: number | null): string => formatReported(n, formatTokensCompact);
  const agentName = (id: string | null | undefined): string =>
    id == null ? tr('ui.agentCard.none') : (session.turns.flatMap((t) => t.agents).find((a) => a.agent_id === id)?.agent_name ?? agents.find((a) => a.id === id)?.name ?? id);
  const harnessName = (id: string | null | undefined): string =>
    id == null ? tr('ui.agentCard.none') : (harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id);
  const turnName = (id: string | null | undefined): string =>
    id == null ? tr('usage.notInTurn') : (session.turns.find((t) => t.id === id)?.title ?? id);
  const roundName = (key: string | null | undefined): string => (key == null ? tr('usage.noRound') : tr('session.round', { round: key.slice(key.lastIndexOf(':') + 1) }));
  const cardName = (id: string | null | undefined): string => {
    const card = session.cards.find((c) => c.id === id);
    return card === undefined ? (id ?? tr('usage.noCard')) : `${card.code} ${card.title}`;
  };
  const money = moneyShown(report?.totals);
  const incompleteNames = [...new Set([...usage.incompleteAgentNames, ...(report?.incomplete_agents ?? []).map(agentName)])];

  return (
    <div
      data-testid="session-view-usage"
      className="mx-auto max-w-6xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      <section className="space-y-3">
        <SectionHeading
          title={tr('usage.totals')}
          actions={
            <Button
              variant="ghost"
              size="sm"
              testId="usage-open-dashboard"
              onClick={() => {
                openDashboard(session.project_id == null ? { level: 'all' } : { level: 'session', project_id: session.project_id, session_id: session.id });
              }}
            >
              {tr('usage.openDashboard')}
            </Button>
          }
        />
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
          <StatTile
            label={tr('workspacePages.col.tokens')}
            value={compact(totalTokens)}
            hint={`${tr('usage.tokensHint', { input: compact(addInside(inputTokens, sum.input)), output: compact(addInside(outputTokens, sum.output)), cached: compact(cachedTokens) })}${insideHint}`}
            valueTestId="usage-total-tokens"
          />
          <StatTile
            label={tr('usage.wallTime')}
            value={formatDurationCompact(usage.wallTimeMs + sum.ms)}
            {...(inside.length > 0 ? { hint: tr('home.inside.count', { count: formatDurationCompact(sum.ms) }) } : {})}
            valueTestId="usage-total-time"
          />
          <StatTile
            label={tr('home.cardsDone')}
            value={tr('usage.of', { n: usage.cardsDone, total: usage.cardsTotal })}
            {...(inside.length > 0 ? { hint: tr('usage.moreInside', { n: sum.cards }) } : {})}
            valueTestId="usage-total-cards"
          />
          <StatTile
            label={tr('usage.passedAtOnce')}
            value={tr('usage.of', { n: usage.passedQaAtOnce, total: usage.cardsDone })}
            hint={tr('usage.retryHint', { retry: usage.passedOnRetry, failed: usage.notPassed })}
          />
          <StatTile
            label={tr('usage.sentBack')}
            value={String(usage.cardsSentBack)}
          />
          <StatTile label={tr('usage.billed')} value={money.billed} hint={tr('usage.billedHint')} valueTestId="usage-billed" />
          <StatTile
            label={tr('usage.apiEquivalent')}
            value={money.apiEquivalent}
            hint={tr('usage.apiEquivalentHint')}
            valueTestId="usage-api-equivalent"
          />
        </div>
        {money.pricedAsOf !== null || money.notes.length > 0 ? (
          <div data-testid="usage-money-notes" className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            {money.pricedAsOf !== null ? <Badge tone="neutral"><span className="tabular-nums">{money.pricedAsOf}</span></Badge> : null}
            {money.notes.map((note) => <span key={note} className="tabular-nums">{note}</span>)}
          </div>
        ) : null}
      </section>

      {incompleteNames.length > 0 ? (
        <div
          data-testid="usage-incomplete-warning"
          className="space-y-1 pt-1 text-xs"
        >
          <p className="font-medium text-status-warning">
            {tr('usage.incomplete')}
          </p>
          <p className="text-muted-foreground">
            {incompleteNames.join(', ')}
          </p>
        </div>
      ) : null}

      {inside.length > 0 ? (
        <section className="space-y-1" data-testid="usage-sessions-inside">
          <SectionHeading title={tr('usage.sessionsInside')} count={inside.length} />
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-[11px] text-muted-foreground">
                <th className="px-3 py-2.5 font-medium">{tr('glossary.session.label')}</th>
                <th className="px-2.5 py-2.5 font-medium">{tr('workspacePages.col.status')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('workspacePages.col.tokens')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('home.strip.time')}</th>
                <th className="px-3 py-2.5 text-right font-medium">{tr('workspacePages.col.cards')}</th>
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
                  <td className="px-2.5 py-1.5 text-right">{row.tokens_not_reported === true ? NOT_REPORTED : formatTokensInteger(row.tokens.input_tokens + row.tokens.output_tokens)}</td>
                  <td className="px-2.5 py-1.5 text-right">{formatDurationCompact(row.active_ms)}</td>
                  <td className="px-3 py-1.5 text-right">{String(row.cards_count)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ) : null}

      {report !== null ? (
        <>
          {report.by_agent.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              {tr(running ? 'usage.agentsRunning' : 'usage.nothingRan')}
            </p>
          ) : null}
          <TotalsTable
            title={tr('shell.page.agents')} testId="usage-by-agent" rows={report.by_agent} label={agentName} money
          />
          {promptSources !== null ? <PromptSourcesSection breakdown={promptSources} /> : null}
          <TotalsTable title={tr('usage.clis')} testId="usage-by-cli" rows={report.by_harness} label={harnessName} />
          <TotalsTable title={tr('workspacePages.col.turns')} testId="usage-by-turn" rows={report.by_turn} label={turnName} />
          <TotalsTable title={tr('usage.rounds')} testId="usage-by-round" rows={report.by_round} label={roundName} />
          <TotalsTable title={tr('usage.topCards')} testId="usage-top-cards" rows={report.top_cards} label={cardName} />
          <SmallTable
            title={tr('usage.consults')} testId="usage-consults" headings={[tr('usage.col.askedBy'), tr('usage.col.asked'), tr('usage.col.times'), tr('inspector.kind.Input'), tr('inspector.output')]}
            rows={report.consults.map((c) => [`${c.asker_agent_id}-${c.target_agent_id}`, [
              agentName(c.asker_agent_id), agentName(c.target_agent_id), String(c.consults),
              tokensCell(c.tokens.input_tokens), tokensCell(c.tokens.output_tokens),
            ]] as const)}
          />
          <SmallTable
            title={tr('usage.columns')} testId="usage-columns" headings={[tr('usage.col.column'), tr('home.strip.time'), tr('workspacePages.col.cards')]}
            rows={report.column_durations.map((c) => [c.column, [tr(COLUMN_LABELS[c.column]), formatDurationCompact(c.duration_ms), String(c.cards)]] as const)}
          />
          <SmallTable
            title={tr('session.waitingForYou')} testId="usage-gate-waits" headings={[tr('usage.col.decision'), tr('usage.col.waited'), tr('workspacePages.col.status')]}
            rows={report.gate_waits.map((g) => [g.gate_id, [
              g.card_id == null ? turnName(g.turn_id) : cardName(g.card_id), formatDurationCompact(g.waited_ms), tr(g.open ? 'board.light.waiting' : 'usage.decided'),
            ]] as const)}
          />
        </>
      ) : (
      <section className="space-y-1">
        <SectionHeading title={tr('shell.page.agents')} count={usage.agents.length} />
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-[11px] text-muted-foreground">
                <th className="px-3 py-2.5 font-medium">{tr('inspector.kind.Agent')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('usage.col.work')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('usage.col.answers')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('inspector.kind.Input')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('inspector.output')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('usage.col.cached')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('home.strip.time')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('usage.col.average')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('workspacePages.col.turns')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">
                  {tr('usage.col.validOutputs')}
                </th>
                <th className="px-2.5 py-2.5 text-right font-medium">{tr('usage.col.errors')}</th>
                <th className="px-2.5 py-2.5 text-right font-medium">
                  {tr('usage.col.limitHits')}
                </th>
                <th className="px-3 py-2.5 text-right font-medium">{tr('workspacePages.col.apiEq')}</th>
              </tr>
            </thead>
            <tbody className="text-xs tabular-nums text-foreground">
              {usage.agents.length === 0 ? (
                <tr>
                  <td
                    colSpan={13}
                    className="border-t border-border px-3 py-4 text-[13px] text-muted-foreground"
                  >
                    {tr('usage.nothingRan')}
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
                          {tr('usage.incompleteBadge')}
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
                    <td className="px-3 py-2.5 text-right text-foreground">
                      {row.apiEquivalentUsd === null
                        ? tr('workspacePages.noPrice')
                        : formatUsd(row.apiEquivalentUsd)}
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </section>
      )}
    </div>
  );
}

export default UsageView;
