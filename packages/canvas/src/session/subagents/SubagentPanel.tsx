import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { SessionId, SubRunId, SubRunLive } from '@prometheon/contracts';
import { buildSubRunTree, insideNotices, isActiveSubRunState, subRunStatus, subRunTokensTotal, useSessionStore } from '@prometheon/domain';
import type { SubRunDetailRead, SubRunRead, SubRunTreeNode } from '@prometheon/domain';
import { Button, Icon, cn, isMessageKey, part, useI18n } from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';
import {
  formatDurationCompact, formatInsideNotice, formatLastAction, formatSubRunDoing, formatSubRunMode, formatSubRunState, formatSubRunTitle,
  formatTokensCompact,
} from '../sessionFormatters';
import {
  COUNT_PART_TEXT, SUBAGENT_BAR, SUBAGENT_DOT, subagentCountParts, subagentTone, useInsideRead, useLiveInside, useNow, useSubagentWatch,
} from './useSubagents';
import type { SubagentTone } from './useSubagents';

// The sub-agents of one run (UIFIX-SUBAGENTS), as lanes: one row each, nested under the one that
// started it, with what it does now, how many tools it called and how long it ran, and a thin bar
// of when it ran beside the others. A row opens to its tool calls, what it was asked and its answer.
// It reads the run's inside while on screen and follows its live frames while one is at work.

/** Levels nested; deeper ones are counted on the last level. */
const PANEL_LEVELS = 3;

export interface SubagentPanelProps {
  readonly sessionId: SessionId;
  /** The run whose sub-agents are shown (a graph node's or a Turn view row's latest invocation). */
  readonly invocationId: string;
  /** Who started them ("Coder"), in the heading and the rows' names for screen readers. */
  readonly agentName: string;
  /**
   * Reads one sub-agent in full (`GET /api/sub-runs/{id}`). Defaults to the session client's;
   * without either, rows show no tool calls.
   */
  readonly loadSubRun?: ((subRunId: SubRunId) => Promise<SubRunDetailRead>) | undefined;
  /** Follow the run's live frames even before a sub-agent is seen at work (the run itself runs). */
  readonly running?: boolean | undefined;
  /** `false`: no heading line (the host already names them, as a badge on the row above). */
  readonly heading?: boolean | undefined;
  /**
   * The run was asked to use several agents (its prompt carried its CLI's Multi-agent line; see
   * `useAskedForSeveral`): with none seen, the panel says so instead of "It started no sub-agents".
   */
  readonly askedForSeveral?: boolean | undefined;
  /** The run's CLI: a CLI whose sub-agents can be read only in part says so once, under the lanes. */
  readonly harnessId?: string | null | undefined;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

/** The sub-agents of one run, read and kept current while on screen. */
export function SubagentPanel(props: SubagentPanelProps): ReactElement {
  const { sessionId, invocationId, agentName, running = false, heading = true, askedForSeveral = false, harnessId = null, testId = 'subagents', className } = props;
  const { locale, t } = useI18n();
  const clientLoad = useSessionStore((s) => s.client?.getSubRun);
  const loadSubRun = props.loadSubRun ?? clientLoad;
  const read = useInsideRead(invocationId);
  const live = useLiveInside(invocationId);
  const runs = read?.status === 'ready' ? read.inside.sub_runs ?? [] : [];
  const anyAtWork = runs.some((r) => r.state !== null && isActiveSubRunState(r.state));
  const retry = useSubagentWatch(sessionId, invocationId, running || anyAtWork);
  const now = useNow(anyAtWork);

  let body: ReactElement;
  if (read === undefined || read.status === 'loading') {
    body = <p className="text-xs text-muted-foreground">{t('timeline.subReading')}</p>;
  } else if (read.status === 'failed') {
    body = (
      <div className="flex items-center justify-between gap-2">
        <p data-testid={`${testId}-failed`} className="text-xs text-muted-foreground">{t('timeline.subFailed')}</p>
        <Button variant="secondary" size="xs" testId={`${testId}-retry`} onClick={retry}>{t('insideRun.tryAgain')}</Button>
      </div>
    );
  } else {
    const tree = buildSubRunTree(runs, live?.working ?? [], PANEL_LEVELS);
    const notices = insideNotices(read.inside).map(formatInsideNotice);
    const none = askedForSeveral ? t(running || anyAtWork ? 'subagents.askedNone.running' : 'subagents.askedNone.ended') : t('timeline.subNone');
    const sentences = notices.length === 0 && tree.length === 0 ? [none] : notices;
    const span = timeSpan(runs, now);
    // Each CLI's limit, once and quietly, where sub-agents are in play (`subagents.limit.<harness id>`).
    const limitKey = harnessId === null ? '' : `subagents.limit.${harnessId}`;
    const limit = read.inside.cli_reports_sub_agents && (tree.length > 0 || askedForSeveral) && isMessageKey(limitKey) ? t(limitKey) : null;
    body = (
      <div className="space-y-1">
        {sentences.map((sentence) => <p key={sentence} data-testid={`${testId}-notice`} className="text-xs text-muted-foreground">{sentence}</p>)}
        {tree.length > 0 ? (
          <ul className="space-y-0.5">
            {tree.map((node) => <SubagentLane key={node.subRun.id} node={node} span={span} now={now} loadSubRun={loadSubRun} testId={testId} />)}
          </ul>
        ) : null}
        {limit !== null ? <p data-testid={`${testId}-limit`} className="text-2xs text-muted-foreground">{limit}</p> : null}
      </div>
    );
  }
  const counts = runs.length > 0 ? {
    total: Math.max(runs.length, live?.total_subagents ?? 0),
    running: runs.filter((r) => r.state !== null && isActiveSubRunState(r.state)).length,
    failed: runs.filter((r) => r.state === 'failed').length,
  } : null;
  return (
    <section data-testid={testId} aria-label={t('subagents.of', { name: agentName })} className={cn('min-w-0 space-y-2', className)}>
      {heading ? (
        <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
          <h3 className="max-w-full truncate text-xs font-medium text-foreground">{t('subagents.of', { name: agentName })}</h3>
          {counts !== null ? (
            <span data-testid={`${testId}-counts`} className="shrink-0 text-2xs tabular-nums text-muted-foreground">
              {subagentCountParts(locale, counts).map((piece, i) => (
                <span key={piece.tone} className={COUNT_PART_TEXT[piece.tone]}>{i > 0 ? <span aria-hidden="true" className="text-muted-foreground">{' · '}</span> : null}{piece.text}</span>
              ))}
            </span>
          ) : null}
        </div>
      ) : null}
      {body}
    </section>
  );
}

interface TimeSpan { readonly start: number; readonly end: number }

/** From the first start to the last end (now, while one is at work): the room the bars share. */
function timeSpan(runs: readonly SubRunRead[], now: number): TimeSpan | null {
  if (runs.length === 0) return null;
  const start = Math.min(...runs.map((r) => r.started_at_utc_ms));
  const end = Math.max(...runs.map((r) => r.ended_at_utc_ms ?? (r.state !== null && isActiveSubRunState(r.state) ? now : r.started_at_utc_ms)));
  return end > start ? { start, end } : null;
}

const percent = (value: number): string => `${String(Math.round(value * 1_000) / 10)}%`;

type Translate = UseI18nResult['t'];

/** A tool call's input in a few words: a JSON input reads as the action line does (`src/level.rs`). */
function callSummary(name: string, summary: string): string {
  if (!summary.startsWith('{') && !summary.startsWith('[')) return summary;
  const said = formatLastAction(`${name} ${summary}`);
  return said.startsWith(`${name} `) ? said.slice(name.length + 1) : said;
}

/** What a row says under its name: what it does now, else how it ended. */
function laneLine(subRun: SubRunRead, live: SubRunLive | null, atWork: boolean, t: Translate): string | null {
  if (atWork) {
    if (live?.last_action != null) return formatLastAction(live.last_action);
    const status = subRunStatus(subRun, live);
    return formatSubRunDoing(status.doing) ?? formatSubRunState(status.state);
  }
  const words = [formatSubRunState(subRun.state), subRun.mode === 'background' ? formatSubRunMode(subRun.mode) : null];
  const tokens = subRunTokensTotal(subRun.tokens);
  if (tokens !== null) words.push(t('ui.tokens.total', { count: formatTokensCompact(tokens) }));
  return words.filter((w): w is string => w !== null).join(' · ') || null;
}

function SubagentLane(props: {
  readonly node: SubRunTreeNode;
  readonly span: TimeSpan | null;
  readonly now: number;
  readonly loadSubRun: ((subRunId: SubRunId) => Promise<SubRunDetailRead>) | undefined;
  readonly testId: string;
}): ReactElement {
  const { node, span, now, loadSubRun, testId } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const subRun = node.subRun;
  const atWork = node.live !== null || (subRun.state !== null && isActiveSubRunState(subRun.state));
  const tone: SubagentTone = atWork ? 'running' : subagentTone(subRun.state);
  const title = formatSubRunTitle(subRun);
  const end = subRun.ended_at_utc_ms ?? (atWork ? now : null);
  const toolCalls = node.live?.tool_calls ?? subRun.tool_calls ?? null;
  const meta = [
    toolCalls !== null && toolCalls > 0 ? t(toolCalls === 1 ? 'subagents.toolCalls.one' : 'subagents.toolCalls.other', { n: toolCalls }) : null,
    end !== null ? formatDurationCompact(Math.max(0, end - subRun.started_at_utc_ms)) : null,
  ].filter((piece): piece is string => piece !== null);
  const line = laneLine(subRun, node.live, atWork, t);
  const metaText = meta.length > 0 ? <span data-testid={`${testId}-meta-${subRun.id}`} className="ml-auto shrink-0 pl-2 text-2xs tabular-nums text-muted-foreground">{meta.join(' · ')}</span> : null;
  const canOpen = loadSubRun !== undefined;
  const bar = span === null || end === null ? null : {
    left: (subRun.started_at_utc_ms - span.start) / (span.end - span.start),
    width: Math.max(0.02, (end - subRun.started_at_utc_ms) / (span.end - span.start)),
  };
  const row = (
    <>
      <span aria-hidden="true" data-testid={`${testId}-dot-${subRun.id}`} data-tone={tone} className={`mt-1 size-2 shrink-0 rounded-full ${SUBAGENT_DOT[tone]}`} />
      <span className="min-w-0 flex-1">
        <span className="flex min-w-0 items-baseline gap-2">
          <span className="shrink-0 truncate text-xs font-medium text-foreground">{title}</span>
          {/* Its task may take two lines (a mono theme's wider letters cut it at one), then it is clamped; whole in its title. */}
          {subRun.task != null ? <span data-testid={`${testId}-task-${subRun.id}`} title={subRun.task} className="line-clamp-2 min-w-0 flex-1 break-words text-xs text-muted-foreground">{subRun.task}</span> : null}
          {line === null ? metaText : null}
        </span>
        {/* Its tools and time sit beside what it does now, so the task above keeps the lane's width. */}
        {line !== null ? (
          <span className="flex min-w-0 items-baseline gap-2">
            <span data-testid={`${testId}-line-${subRun.id}`} title={line} className={`min-w-0 flex-1 truncate text-2xs ${tone === 'failed' ? 'text-status-error' : 'text-muted-foreground'}`}>{line}</span>
            {metaText}
          </span>
        ) : null}
        {/* No track: a theme's meter track would draw a rule under every lane; only the segment shows. */}
        {bar !== null ? (
          <span aria-hidden="true" title={t('subagents.timeBar')} className="relative mt-1 block h-0.5">
            <span {...part('meter-fill', { variant: 'bar', state: { critical: tone === 'failed' } })} data-testid={`${testId}-bar-${subRun.id}`} className={`absolute inset-y-0 rounded-full ${SUBAGENT_BAR[tone]}`} style={{ left: percent(Math.min(bar.left, 0.98)), width: percent(Math.min(bar.width, 1 - Math.min(bar.left, 0.98))) }} />
          </span>
        ) : null}
      </span>
      {canOpen ? <Icon name="chevron-right" aria-hidden="true" className={`mt-0.5 size-3 shrink-0 text-muted-foreground transition-transform ${open ? 'rotate-90' : ''}`} /> : null}
    </>
  );
  const rowClass = 'flex w-full min-w-0 items-start gap-2 rounded-md px-1.5 py-1.5 text-left';
  return (
    <li data-testid={`${testId}-row-${subRun.id}`} className="min-w-0">
      {canOpen ? (
        <button
          {...part('row')}
          type="button"
          data-testid={`${testId}-toggle-${subRun.id}`}
          aria-expanded={open}
          aria-label={t(open ? 'subagents.collapse' : 'subagents.expand', { name: title })}
          onClick={(): void => { setOpen((was) => !was); }}
          className={`${rowClass} cursor-pointer transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45`}
        >
          {row}
        </button>
      ) : <div className={rowClass}>{row}</div>}
      {open && loadSubRun !== undefined ? (
        <SubagentDetail subRun={subRun} toolCalls={toolCalls} loadSubRun={loadSubRun} testId={testId} />
      ) : null}
      {node.children.length > 0 ? (
        <ul className="ml-3 space-y-0.5 pl-1.5">
          {node.children.map((child) => <SubagentLane key={child.subRun.id} node={child} span={span} now={now} loadSubRun={loadSubRun} testId={testId} />)}
        </ul>
      ) : null}
      {node.hiddenBelow > 0 ? (
        <p data-testid={`${testId}-more-${subRun.id}`} className="ml-7 text-2xs tabular-nums text-muted-foreground">{t('insideRun.andMore', { n: node.hiddenBelow })}</p>
      ) : null}
    </li>
  );
}

type DetailState =
  | { readonly status: 'loading' }
  | { readonly status: 'ready'; readonly detail: SubRunDetailRead; readonly asOf: string }
  | { readonly status: 'failed' };

/** What one sub-agent did: read when opened, and again when it called another tool or ended. */
function SubagentDetail(props: {
  readonly subRun: SubRunRead;
  readonly toolCalls: number | null;
  readonly loadSubRun: (subRunId: SubRunId) => Promise<SubRunDetailRead>;
  readonly testId: string;
}): ReactElement {
  const { subRun, toolCalls, loadSubRun, testId } = props;
  const { t } = useI18n();
  const [state, setState] = useState<DetailState>({ status: 'loading' });
  const id = subRun.id;
  // Read again when it called another tool or ended; what was read stays shown meanwhile.
  const asOf = `${String(toolCalls ?? 0)}:${String(subRun.ended_at_utc_ms ?? '')}`;
  useEffect(() => {
    let live = true;
    loadSubRun(id).then(
      (detail) => { if (live) setState({ status: 'ready', detail, asOf }); },
      () => { if (live) setState((was) => (was.status === 'ready' ? was : { status: 'failed' })); },
    );
    return (): void => { live = false; };
  }, [id, asOf, loadSubRun]);
  const box = 'mb-1 ml-5 space-y-2 rounded-md bg-muted/50 p-2';
  if (state.status === 'loading') return <p data-testid={`${testId}-detail-${id}`} className={`${box} text-2xs text-muted-foreground`}>{t('subagents.detailReading')}</p>;
  if (state.status === 'failed') return <p data-testid={`${testId}-detail-${id}`} className={`${box} text-2xs text-muted-foreground`}>{t('subagents.detailFailed')}</p>;
  const { detail } = state;
  const calls = detail.tool_calls ?? [];
  const prompt = detail.sub_run.prompt ?? null, answer = detail.sub_run.result ?? null;
  const tokens = subRunTokensTotal(detail.sub_run.tokens);
  const model = detail.sub_run.model ?? null;
  return (
    <div data-testid={`${testId}-detail-${id}`} className={box}>
      {prompt !== null ? (
        <div className="space-y-0.5">
          <p className="text-2xs font-medium text-muted-foreground">{t('subagents.asked')}</p>
          <p className="max-h-20 overflow-y-auto whitespace-pre-wrap break-words text-xs text-foreground">{prompt}</p>
        </div>
      ) : null}
      <div className="space-y-0.5">
        <p className="text-2xs font-medium text-muted-foreground">
          {t('subagents.calls')}
          {calls.length > 0 ? <span className="tabular-nums">{` · ${String(calls.length)}`}</span> : null}
        </p>
        {calls.length === 0 ? <p className="text-2xs text-muted-foreground">{t('subagents.noCalls')}</p> : (
          <ol data-testid={`${testId}-calls-${id}`} className="max-h-40 space-y-0.5 overflow-y-auto">
            {calls.map((call) => (
              <li key={call.seq} data-ok={call.ok === false ? 'false' : 'true'} className="flex min-w-0 items-baseline gap-2 text-2xs">
                <span aria-hidden="true" className={`size-1.5 shrink-0 translate-y-[-1px] rounded-full ${call.ok === false ? 'bg-status-error' : 'bg-status-idle'}`} />
                <span className={`shrink-0 font-mono ${call.ok === false ? 'text-status-error' : 'text-foreground'}`}>{call.name}</span>
                {call.summary != null ? <span className="min-w-0 truncate text-muted-foreground">{callSummary(call.name, call.summary)}</span> : null}
                {call.ok === false ? <span className="ml-auto shrink-0 text-status-error">{t('subagents.callFailed')}</span> : null}
              </li>
            ))}
          </ol>
        )}
      </div>
      {answer !== null ? (
        <div className="space-y-0.5">
          <p className="text-2xs font-medium text-muted-foreground">{t('subagents.answer')}</p>
          <p data-testid={`${testId}-answer-${id}`} className={`max-h-40 overflow-y-auto whitespace-pre-wrap break-words text-xs ${subRun.state === 'failed' ? 'text-status-error' : 'text-foreground'}`}>{answer}</p>
        </div>
      ) : null}
      <p data-testid={`${testId}-facts-${id}`} className="text-2xs tabular-nums text-muted-foreground">
        {model !== null ? <><span className="font-mono">{model}</span><span aria-hidden="true">{' · '}</span></> : null}
        {tokens === null ? t('insideRun.tokensNotReported') : t('ui.tokens.total', { count: formatTokensCompact(tokens) })}
      </p>
    </div>
  );
}
