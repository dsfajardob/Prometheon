import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  BoardColumn, InvocationRecord, PromptSourceBreakdownResponse, Session, SessionStatus, SessionUsageReport, SubAgentShare, TimeFigures, UsageTotals,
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
  moneyShownParts,
  reportedTotal,
  useAgentRosterStore,
  useSessionStore,
} from '@prometheon/domain';
import { PromptSourcesSummary } from '@prometheon/inspectors';
import { Badge, Button, SectionHeading, StatTile, part, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import {
  formatDurationCompact,
  formatSessionStatusDotClass,
  formatTokensCompact,
  formatTokensInteger,
  formatUsd,
} from './sessionFormatters';
import { SessionInvocationContext } from './sessionInvocationContext';
import { SessionTimes, TimeMarkText, stepMark, timesToDraw, useTimesNow } from './UsageTimes';
import type { TimeMark } from './UsageTimes';
import { useRunningInvocations } from './LiveActivityLine';
import { useLiveClock } from './useLiveClock';
import { childSessionState, openTreeSession, rowsInside, useSessionTree } from './SessionTreeBreadcrumb';
import { resolveApiBaseUrl } from '../origin';
import { openDashboard } from '../dashboard/dashboardLinks';
import { moneyShownIn } from '../dashboard/consumptionWords';
import {
  UNKNOWN_FIGURE, columnsToDraw, countFigure, figureSignal, figuresToDraw, moneyFigure, ratioFigure,
} from '../figureSignal';
import type { Figure } from '../figureSignal';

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

/**
 * How often the report is read again while a run goes on, here or in a session inside: a run
 * held on a CLI limit, or one inside starting or ending, changes nothing this view sees.
 */
export const USAGE_LIVE_REREAD_MS = 15_000;

/** A session whose runs may go on: not paused, between rounds or ended. */
const WORK_GOES_ON: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Running', 'NeedsYou', 'BlockedNeedsYou', 'Pausing']);

/** `key`, changed at most once every `ms`: the latest change is taken when the wait is over. */
function useThrottledKey<K extends string | number>(key: K, ms: number): K {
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

/** A usage report and when it came, on this screen's clock: its live times count on from then. */
interface UsageRead {
  readonly report: SessionUsageReport;
  readonly readAtMs: number;
}

/**
 * The daemon's SQL usage report of the session, read again (at most every few seconds) as the
 * session changes or a run of it starts or ends: a start saves no session, and its time must
 * count from then.
 */
function useUsageReport(client: UsageApiClient | null, sessionId: string, changeKey: string): UsageRead | null {
  const refreshKey = useThrottledKey(changeKey, USAGE_REREAD_MS);
  const [read, setRead] = useState<(UsageRead & { readonly refreshKey: string }) | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.sessionUsage(sessionId).then((report) => { if (live) setRead({ refreshKey, report, readAtMs: Date.now() }); }, () => undefined);
    return (): void => { live = false; };
  }, [client, sessionId, refreshKey]);
  return read?.report.session_id === sessionId ? read : null;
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

const COLUMN_LABELS: Record<BoardColumn, MessageKey> = {
  Backlog: 'board.column.backlog', InProgress: 'board.column.inProgress', ToTest: 'board.column.toTest', HumanReview: 'usage.yourReview', Done: 'session.done', Blocked: 'board.column.blocked',
};

/** A totals tile before the rule decides whether it is drawn. */
interface UsageTile {
  readonly key: string;
  readonly label: string;
  readonly figure: Figure;
  readonly value: string;
  readonly hint?: string | undefined;
  readonly valueTestId?: string | undefined;
}

/** A table cell: what it says and its words. A cell nobody measured reads as a quiet dash, its word on hover. */
interface Cell {
  readonly figure: Figure;
  readonly text: string;
  /** A time that still grows: marked beside it. */
  readonly mark?: TimeMark | null | undefined;
}

/** A column of figures: drawn only when one of its cells says something (`columnsToDraw`). */
interface FigureColumn<R> {
  readonly key: string;
  readonly head: string;
  readonly muted?: boolean | undefined;
  readonly cell: (row: R) => Cell;
}

/** A column of names: always drawn, first. */
interface NameColumn<R> {
  readonly key: string;
  readonly head: string;
  readonly render: (row: R) => ReactNode;
}

const tokensCell = (value: number | null | undefined): Cell => ({ figure: countFigure(value), text: formatReported(value, formatTokensInteger) });
const countCell = (value: number): Cell => ({ figure: countFigure(value), text: String(value) });
const durationCell = (ms: number): Cell => ({ figure: countFigure(ms), text: formatDurationCompact(ms) });

/** A time as it stands now, marked while it grows. */
const liveTimeCell = (ms: number, mark: TimeMark | null): Cell => ({ figure: countFigure(ms), text: formatDurationCompact(ms), mark });

/** A row with no record yet: an agent or turn whose time goes on before its first run ends. */
const noRecords = (key: string): UsageTotals => ({
  key, invocations: 0, tokens: {}, input_not_reported: 0, output_not_reported: 0, cached_not_reported: 0,
  duration_ms: 0, checked_outputs: 0, valid_outputs: 0, limit_hits: 0,
});

/** `rows`, then a row for each of `keys` they have not. */
function withRowsFor(rows: readonly UsageTotals[], keys: readonly string[]): readonly UsageTotals[] {
  const have = new Set(rows.map((r) => r.key));
  const more = keys.filter((k) => !have.has(k)).map(noRecords);
  return more.length === 0 ? rows : [...rows, ...more];
}

/** The Agents and Turns tables' times, from the daemon's figures as they stand now. */
function tableTimes(times: TimeFigures | null): {
  readonly agentTime: ((row: UsageTotals) => Cell | undefined) | undefined;
  readonly stepTime: (row: UsageTotals) => Cell;
} {
  const agents = new Map((times?.agents ?? []).map((a) => [a.agent_id, a]));
  const steps = new Map((times?.steps ?? []).map((s) => [s.key, s]));
  return {
    agentTime: times === null ? undefined : (row) => {
      const agent = row.key == null ? undefined : agents.get(row.key);
      return agent === undefined ? undefined : liveTimeCell(agent.ms, agent.running > 0 ? 'running' : null);
    },
    stepTime: (row) => {
      const step = row.key == null ? undefined : steps.get(row.key);
      return step === undefined ? { figure: UNKNOWN_FIGURE, text: '' } : liveTimeCell(step.ms, stepMark(step.state));
    },
  };
}
const numCell = 'px-2.5 py-2 text-right';
const numHead = 'px-2.5 py-2.5 text-right font-medium';

function FigureTd(props: { readonly cell: Cell; readonly muted?: boolean | undefined }): ReactElement {
  const unknown = figureSignal(props.cell.figure) === 'unknown';
  return (
    <td className={`${numCell}${unknown || props.muted === true ? ' text-muted-foreground' : ''}`} title={unknown && props.cell.text.length > 0 ? props.cell.text : undefined}>
      {props.cell.mark == null ? null : <TimeMarkText mark={props.cell.mark} />}
      {unknown ? '—' : props.cell.text}
    </td>
  );
}

interface FigureTableProps<R> {
  readonly title: string;
  readonly testId: string;
  readonly rows: readonly R[];
  readonly rowKey: (row: R) => string;
  readonly names: readonly NameColumn<R>[];
  readonly columns: readonly FigureColumn<R>[];
}

/** A breakdown: its names, then only the columns that say something; the empty table is not drawn. */
function FigureTable<R>(props: FigureTableProps<R>): ReactElement | null {
  const { rows, names } = props;
  if (rows.length === 0) return null;
  const columns = columnsToDraw(props.columns, rows, (column, row) => column.cell(row).figure);
  return (
    <section className="space-y-1" data-testid={props.testId}>
      <SectionHeading title={props.title} count={rows.length} />
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-left text-xs">
          <thead>
            <tr className="text-2xs text-muted-foreground">
              {names.map((n) => <th key={n.key} className="px-3 py-2.5 font-medium">{n.head}</th>)}
              {columns.map((c) => <th key={c.key} className={numHead}>{c.head}</th>)}
            </tr>
          </thead>
          <tbody className="tabular-nums text-foreground">
            {rows.map((row) => (
              <tr key={props.rowKey(row)} className="border-t border-border transition-colors hover:bg-accent/50">
                {names.map((n) => <td key={n.key} className="px-3 py-2 font-medium">{n.render(row)}</td>)}
                {columns.map((c) => <FigureTd key={c.key} cell={c.cell(row)} muted={c.muted} />)}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

type Translate = (key: MessageKey, params?: MessageParams) => string;

/** The columns of an SQL breakdown: runs, tokens, time, checked outputs, limit hits and, for agents, money. */
function totalsColumns(t: Translate, locale: Locale, money: boolean, timeOf?: (r: UsageTotals) => Cell | undefined): readonly FigureColumn<UsageTotals>[] {
  const columns: FigureColumn<UsageTotals>[] = [
    { key: 'runs', head: t('settings.storage.counts.runs'), cell: (r) => countCell(r.invocations) },
    { key: 'input', head: t('inspector.kind.Input'), cell: (r) => tokensCell(r.tokens.input_tokens) },
    { key: 'output', head: t('inspector.output'), cell: (r) => tokensCell(r.tokens.output_tokens) },
    { key: 'cached', head: t('usage.col.cached'), muted: true, cell: (r) => tokensCell(r.tokens.cached_tokens) },
    { key: 'time', head: t('home.strip.time'), cell: (r) => timeOf?.(r) ?? durationCell(r.duration_ms) },
    {
      key: 'valid', head: t('usage.col.validOutputs'),
      cell: (r) => ({ figure: ratioFigure(r.valid_outputs, r.checked_outputs), text: r.checked_outputs === 0 ? '' : t('usage.of', { n: r.valid_outputs, total: r.checked_outputs }) }),
    },
    { key: 'limits', head: t('usage.col.limitHits'), muted: true, cell: (r) => countCell(r.limit_hits) },
  ];
  if (!money) return columns;
  // Each group's billed and API-equivalent money, as the daemon priced its records; never $0 for a run nobody priced.
  const moneyCell = (r: UsageTotals, which: 'billed' | 'apiEquivalent'): Cell => ({
    figure: moneyFigure(moneyShownParts(r).figures[which], r.invocations),
    text: moneyShownIn(r, locale)[which],
  });
  return [
    ...columns,
    { key: 'billed', head: t('usage.billed'), cell: (r) => moneyCell(r, 'billed') },
    { key: 'apiEquivalent', head: t('workspacePages.col.apiEq'), cell: (r) => moneyCell(r, 'apiEquivalent') },
  ];
}

interface TotalsTableProps {
  readonly title: string;
  readonly testId: string;
  readonly rows: readonly UsageTotals[];
  readonly label: (key: string | null | undefined) => string;
  /** Shows each group's billed and API-equivalent money, as the daemon priced its records. */
  readonly money?: boolean | undefined;
  /** A row's time as it stands now (ticking, marked while it grows) in place of its records' sum. */
  readonly timeOf?: ((row: UsageTotals) => Cell | undefined) | undefined;
  /** One more column after the others (a turn's time from its start to its end). */
  readonly more?: FigureColumn<UsageTotals> | undefined;
}

/** One SQL breakdown: a column nobody reported is left out; a valid-output share is never made up. */
function TotalsTable(props: TotalsTableProps): ReactElement | null {
  const { label } = props;
  const { locale, t } = useI18n();
  return (
    <FigureTable
      title={props.title} testId={props.testId} rows={props.rows} rowKey={(row) => row.key ?? ''}
      names={[{ key: 'name', head: t('agentForm.name'), render: (row) => label(row.key) }]}
      columns={props.more === undefined ? totalsColumns(t, locale, props.money === true, props.timeOf) : [...totalsColumns(t, locale, props.money === true, props.timeOf), props.more]}
    />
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
          <tr className="text-2xs text-muted-foreground">
            {props.headings.map((h, i) => <th key={h} className={i === 0 ? 'px-3 py-2.5 font-medium' : numHead}>{h}</th>)}
          </tr>
        </thead>
        <tbody className="tabular-nums text-foreground">
          {props.rows.map(([key, cells]) => (
            <tr key={key} className="border-t border-border">
              {cells.map((c, i) => <td key={`${key}-${String(i)}`} className={i === 0 ? 'px-3 py-2 font-medium' : numCell}>{c}</td>)}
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
  const { locale, t: tr } = useI18n();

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
  // A record is kept when a run ends: while one runs, an empty report is not "nothing ran".
  const running = session.turns.some((t) => t.status === 'Running' || t.agents.some((a) => a.status === 'Running'));
  // Read again as the session changes and as its runs start or end (a start saves no session);
  // while a run goes on, here or inside, every little while too: a hold on a CLI limit, or a run
  // inside starting or ending, is unseen here.
  const runningNow = useRunningInvocations(session.id);
  const workGoes = runningNow.length > 0 || inside.some((row) => WORK_GOES_ON.has(row.status));
  const beat = useLiveClock(workGoes);
  const changeKey = [
    String(session.updated_at_utc_ms),
    runningNow.map((r) => r.invocationId).sort().join(','),
    workGoes ? String(Math.floor(beat / USAGE_LIVE_REREAD_MS)) : '',
  ].join('|');
  const read = useUsageReport(usageClient, session.id, changeKey);
  const report = read?.report ?? null;
  // The times as they stand now, ticking on this screen's clock from the moment they came.
  const times = useTimesNow(report?.times, read?.readAtMs ?? 0);
  const promptClient = useMemo(
    () => props.promptPartsClient ?? (storeClient == null ? null : createPromptPartsClient(resolveApiBaseUrl())),
    [props.promptPartsClient, storeClient],
  );
  const promptSources = usePromptSources(promptClient, session.id, session.project_id, session.updated_at_utc_ms);
  // The sub-agents its runs started: the daemon's share once read, else the count the ends recorded.
  const subAgentCount = invocations.reduce((n, inv) => n + (inv.sub_agent_count ?? 0), 0);
  const insideHint = (inside.length === 0 ? '' : ` · ${tr('home.inside.count', { count: inside.length })}`)
    + subAgentHint(report?.sub_agents, subAgentCount, tr);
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
  const money = moneyShownIn(report?.totals, locale);
  const moneyParts = moneyShownParts(report?.totals).figures;
  const moneyCounted = report?.totals.invocations ?? 0;
  const incompleteNames = [...new Set([...usage.incompleteAgentNames, ...(report?.incomplete_agents ?? []).map(agentName)])];
  const inTokens = addInside(inputTokens, sum.input);
  const outTokens = addInside(outputTokens, sum.output);
  // "240 in · 90 out", with the cache only when a CLI reported it; no split at all when one side is unknown.
  const tokenSplit = inTokens === null || outTokens === null
    ? ''
    : cachedTokens === null
      ? tr('usage.tokensHintNoCache', { input: compact(inTokens), output: compact(outTokens) })
      : tr('usage.tokensHint', { input: compact(inTokens), output: compact(outTokens), cached: compact(cachedTokens) });
  const tokensHint = `${tokenSplit}${insideHint}`.replace(/^ · /u, '');
  // The session's figures in a fixed order: nothing measured is drawn, a zero only beside a figure that
  // says something. Once a run was recorded the session did something: its zeros are drawn, never "nothing ran".
  const ownCards = usage.cardsTotal > 0;
  const ran = invocations.length > 0 || (report?.totals.invocations ?? 0) > 0;
  const tiles = figuresToDraw<UsageTile>([
    {
      key: 'tokens', label: tr('workspacePages.col.tokens'), figure: countFigure(totalTokens), value: compact(totalTokens),
      hint: tokensHint.length > 0 ? tokensHint : undefined, valueTestId: 'usage-total-tokens',
    },
    {
      // A session with no cards of its own has no share of cards to tell, unless the sessions inside have some.
      key: 'cards', label: tr('home.cardsDone'),
      figure: ownCards ? ratioFigure(usage.cardsDone, usage.cardsTotal) : sum.cards > 0 ? countFigure(sum.cards) : UNKNOWN_FIGURE,
      value: tr('usage.of', { n: usage.cardsDone, total: usage.cardsTotal }),
      hint: inside.length > 0 ? tr('usage.moreInside', { n: sum.cards }) : undefined, valueTestId: 'usage-total-cards',
    },
    {
      key: 'passedAtOnce', label: tr('usage.passedAtOnce'), figure: ratioFigure(usage.passedQaAtOnce, usage.cardsDone),
      value: tr('usage.of', { n: usage.passedQaAtOnce, total: usage.cardsDone }),
      hint: tr('usage.retryHint', { retry: usage.passedOnRetry, failed: usage.notPassed }),
    },
    {
      key: 'sentBack', label: tr('usage.sentBack'), figure: ownCards ? countFigure(usage.cardsSentBack) : UNKNOWN_FIGURE, value: String(usage.cardsSentBack),
    },
    {
      key: 'billed', label: tr('usage.billed'), figure: moneyFigure(moneyParts.billed, moneyCounted), value: money.billed,
      hint: tr('usage.billedHint'), valueTestId: 'usage-billed',
    },
    {
      key: 'apiEquivalent', label: tr('usage.apiEquivalent'), figure: moneyFigure(moneyParts.apiEquivalent, moneyCounted), value: money.apiEquivalent,
      hint: tr('usage.apiEquivalentHint'), valueTestId: 'usage-api-equivalent',
    },
  ], ran);
  const moneyDrawn = tiles.some((tile) => tile.key === 'billed' || tile.key === 'apiEquivalent');
  // The times: the daemon's once read (ticking while the session runs), else the wall time the
  // session tells with the sessions inside it.
  const fallbackWallMs = usage.wallTimeMs + sum.ms;
  const timesDrawn = timesToDraw(times, fallbackWallMs);
  const { agentTime, stepTime } = tableTimes(times);
  const stepsHead = tr(times?.steps_round == null ? 'usage.time.startToEnd' : 'usage.time.startToEndRound');
  // With no figure to draw, the totals are one sentence, said once on the view.
  const quiet = tiles.length === 0 && !timesDrawn;
  const quietSentence = tr(running ? 'usage.agentsRunning' : 'usage.nothingRan');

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
        {quiet ? (
          <p data-testid="usage-totals-quiet" className="text-mid text-muted-foreground">{quietSentence}</p>
        ) : tiles.length === 0 ? null : (
          <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
            {tiles.map((tile) => (
              <StatTile key={tile.key} label={tile.label} value={tile.value} hint={tile.hint} valueTestId={tile.valueTestId} />
            ))}
          </div>
        )}
        {moneyDrawn && (money.pricedAsOf !== null || money.notes.length > 0) ? (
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

      <SessionTimes
        times={times} fallbackWallMs={fallbackWallMs}
        agentName={(agent) => agent.label ?? agentName(agent.agent_id)}
      />

      {inside.length > 0 ? (
        <section className="space-y-1" data-testid="usage-sessions-inside">
          <SectionHeading title={tr('usage.sessionsInside')} count={inside.length} />
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-2xs text-muted-foreground">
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
                      {...part('link')}
                      data-testid={`usage-session-inside-${row.session_id}`}
                      onClick={() => { openTreeSession(client, row.session_id, 'usage'); }}
                      className="cursor-pointer rounded-sm py-1 text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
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
                  {row.tokens_not_reported === true
                    ? <td className="px-2.5 py-1.5 text-right text-muted-foreground" title={NOT_REPORTED}>—</td>
                    : <td className="px-2.5 py-1.5 text-right">{formatTokensInteger(row.tokens.input_tokens + row.tokens.output_tokens)}</td>}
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
          {report.by_agent.length === 0 && !quiet && !ran ? (
            <p className="text-mid text-muted-foreground">{quietSentence}</p>
          ) : null}
          <TotalsTable
            title={tr('shell.page.agents')} testId="usage-by-agent" label={agentName} money timeOf={agentTime}
            rows={withRowsFor(report.by_agent, (times?.agents ?? []).map((a) => a.agent_id))}
          />
          {promptSources !== null ? <PromptSourcesSummary breakdown={promptSources} /> : null}
          <TotalsTable title={tr('usage.clis')} testId="usage-by-cli" rows={report.by_harness} label={harnessName} />
          <TotalsTable
            title={tr('workspacePages.col.turns')} testId="usage-by-turn" label={turnName}
            rows={withRowsFor(report.by_turn, (times?.steps ?? []).map((s) => s.key))}
            more={times === null || times.steps.length === 0 ? undefined : { key: 'startToEnd', head: stepsHead, cell: stepTime }}
          />
          <TotalsTable title={tr('usage.rounds')} testId="usage-by-round" rows={report.by_round} label={roundName} />
          <TotalsTable title={tr('usage.topCards')} testId="usage-top-cards" rows={report.top_cards} label={cardName} />
          <FigureTable
            title={tr('usage.consults')} testId="usage-consults" rows={report.consults}
            rowKey={(c) => `${c.asker_agent_id}-${c.target_agent_id}`}
            names={[
              { key: 'asker', head: tr('usage.col.askedBy'), render: (c) => agentName(c.asker_agent_id) },
              { key: 'target', head: tr('usage.col.asked'), render: (c) => agentName(c.target_agent_id) },
            ]}
            columns={[
              { key: 'times', head: tr('usage.col.times'), cell: (c) => countCell(c.consults) },
              { key: 'input', head: tr('inspector.kind.Input'), cell: (c) => tokensCell(c.tokens.input_tokens) },
              { key: 'output', head: tr('inspector.output'), cell: (c) => tokensCell(c.tokens.output_tokens) },
            ]}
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
      ) : usage.agents.length === 0 ? (
        quiet || ran ? null : <p className="text-mid text-muted-foreground">{tr('usage.nothingRan')}</p>
      ) : (
        <FigureTable
          title={tr('shell.page.agents')} testId="usage-agents-local" rows={usage.agents} rowKey={(row) => row.agentName}
          names={[{
            key: 'agent', head: tr('inspector.kind.Agent'),
            render: (row) => (
              <>
                <span className="text-foreground">{row.agentName}</span>
                {row.incomplete ? <span className="ml-2 text-2xs font-normal text-status-warning">{tr('usage.incompleteBadge')}</span> : null}
              </>
            ),
          }]}
          columns={[
            { key: 'work', head: tr('usage.col.work'), muted: true, cell: (row) => countCell(row.workCount) },
            { key: 'answers', head: tr('usage.col.answers'), muted: true, cell: (row) => countCell(row.answersCount) },
            { key: 'input', head: tr('inspector.kind.Input'), cell: (row) => tokensCell(row.inputTokens) },
            { key: 'output', head: tr('inspector.output'), cell: (row) => tokensCell(row.outputTokens) },
            { key: 'cached', head: tr('usage.col.cached'), muted: true, cell: (row) => tokensCell(row.cachedTokens) },
            { key: 'time', head: tr('home.strip.time'), cell: (row) => durationCell(row.durationMs) },
            { key: 'average', head: tr('usage.col.average'), muted: true, cell: (row) => durationCell(row.avgDurationMs) },
            { key: 'turns', head: tr('workspacePages.col.turns'), cell: (row) => countCell(row.turnsCount) },
            {
              // A share of checked outputs: 0% is news; no check at all is not measured.
              key: 'valid', head: tr('usage.col.validOutputs'),
              cell: (row) => (row.validOutputPercent === null ? { figure: UNKNOWN_FIGURE, text: '' } : { figure: ratioFigure(row.validOutputPercent, 100), text: `${String(row.validOutputPercent)}%` }),
            },
            { key: 'errors', head: tr('usage.col.errors'), muted: true, cell: (row) => countCell(row.errorsCount) },
            { key: 'limits', head: tr('usage.col.limitHits'), muted: true, cell: (row) => countCell(row.limitHits) },
            {
              key: 'apiEquivalent', head: tr('workspacePages.col.apiEq'),
              cell: (row) => (row.apiEquivalentUsd === null ? { figure: UNKNOWN_FIGURE, text: tr('workspacePages.noPrice') } : { figure: countFigure(row.apiEquivalentUsd), text: formatUsd(row.apiEquivalentUsd) }),
            },
          ]}
        />
      )}
    </div>
  );
}

export default UsageView;
