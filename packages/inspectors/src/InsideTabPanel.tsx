import { useEffect, useId, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  InsideChangedEvent, InvocationInsideResponse, InvocationSubAgentUsage, LiveWorkerState, ProcessCommandLineRequest, ProcessCommandLineResponse,
  ProcessKind, RunProcessRecord, SubAgentTokenAccounting, SubRunDetailResponse, SubRunLive, SubRunMode, SubRunRecord, SubRunState, SubRunTokens,
} from '@prometheon/contracts';
import { Badge, Button, Icon, Popover, PopoverContent, cn, formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

// The Inside tab of a run's inspector: the sub-agents the run started, the questions it asked and
// the processes it left behind. This package never reads the domain: the host passes the read, the
// live picture and the loaders in. A count that was not reported is said in words, never shown as 0.

/** A sub-agent as the host reads it; a word this screen does not know reads as `null`. */
export type InsideSubRun = Omit<SubRunRecord, 'state' | 'mode'> & { state: SubRunState | null; mode: SubRunMode | null };
/** A watched process as the host reads it; `kind` `null`: not known here. */
export type InsideProcess = Omit<RunProcessRecord, 'kind'> & { kind: ProcessKind | null };
export type InsideUsage = Omit<InvocationSubAgentUsage, 'accounting'> & { accounting: SubAgentTokenAccounting | null };
/** `GET /api/invocations/{id}/inside`, as the host reads it. */
export type InsideRead = Omit<InvocationInsideResponse, 'sub_runs' | 'usage' | 'processes'> & {
  sub_runs?: InsideSubRun[];
  usage?: InsideUsage | null;
  processes?: InsideProcess[];
};
export type InsideReadState =
  | { readonly status: 'loading' }
  | { readonly status: 'ready'; readonly inside: InsideRead }
  | { readonly status: 'failed'; readonly message: string };
/** `GET /api/sub-runs/{id}`, as the host reads it. */
export type InsideSubRunDetail = Omit<SubRunDetailResponse, 'sub_run'> & { sub_run: InsideSubRun };
export interface InsideTreeNode {
  readonly subRun: InsideSubRun;
  /** Its live picture while it is at work; `null` otherwise. */
  readonly live: SubRunLive | null;
  readonly children: readonly InsideTreeNode[];
  /** Sub-agents below it past the depth bound: counted, not nested. */
  readonly hiddenBelow: number;
}
/** One read of a running process's full command: kept in its popover's state only, dropped when it closes. */
export type InsideCommandRead =
  | { readonly status: 'shown'; readonly command: ProcessCommandLineResponse }
  | { readonly status: 'refused'; readonly sentence: string };

/** What the host gives the tab: the read and the live picture it keeps, and the loaders. */
export interface InsideTabSource {
  /** `undefined`: not watched yet. */
  readonly read: InsideReadState | undefined;
  readonly live: InsideChangedEvent | undefined;
  /** Starts the watch of a run's inside (read, then kept current); the returned function stops it. */
  readonly watch: (invocationId: string) => () => void;
  readonly loadSubRun: (subRunId: string) => Promise<InsideSubRunDetail>;
  /** The domain's tree of the flat list with the live picture laid over it, nested at most `maxDepth` levels. */
  readonly buildTree: (subRuns: readonly InsideSubRun[], working: readonly SubRunLive[], maxDepth: number) => readonly InsideTreeNode[];
  /** Asks the daemon, at that moment, for the command of one process of the run; never throws. */
  readonly readCommand: (invocationId: string, request: ProcessCommandLineRequest) => Promise<InsideCommandRead>;
}

/** When the run itself started and ended, in ms since the epoch. */
export interface InsideRunSpan { readonly startedAtMs: number; readonly endedAtMs: number }

export interface InsideTabPanelProps {
  readonly invocationId: string;
  readonly source: InsideTabSource;
  /** The run's agent, for "Started by"; `null`: not known yet. */
  readonly agentName: string | null;
  /** The run's own tokens; `null`: not reported, or not read yet. */
  readonly runTokens: number | null;
  /** The run still goes: how its processes end is not known yet. */
  readonly running: boolean;
  /** The run's own span, the axis of a sub-agent's timeline; `null`: not known (it still goes). */
  readonly runSpan?: InsideRunSpan | null | undefined;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
}

const STATE_TONE: Readonly<Record<SubRunState, string>> = {
  starting: 'bg-status-running animate-pulse', working: 'bg-status-running animate-pulse', done: 'bg-status-success', failed: 'bg-status-error',
  stopped_with_run: 'bg-status-idle', end_not_reported: 'bg-status-idle',
};
const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const stateWord = (state: SubRunState): string => tr(`insideRun.state.${state}`);
const modeWord = (mode: SubRunMode): string => tr(`insideRun.mode.${mode}`);
const kindWord = (kind: ProcessKind): string => tr(`insideRun.process.${kind}`);
const TREE_DEPTH = 3;
const INDENT: readonly string[] = ['pl-2', 'pl-6', 'pl-10', 'pl-14'];
const CLIP_CHARS = 600;
const CLIP_LINES = 12;
const ROW = 'flex w-full min-w-0 items-center gap-2 rounded-md py-1.5 pr-2 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';
const HOVER_OPEN_MS = 500;
const HOVER_CLOSE_MS = 150;
/** Lanes for the sub-agents a sub-agent started, in its timeline; the rest are counted. */
const TIMELINE_CHILDREN = 4;
/** A bar is never thinner than this, in percent of the axis. */
const MIN_BAR_PCT = 2;

const count = (n: number): string => formatNumber(n, getLocale());
const indent = (level: number): string => INDENT[Math.min(level, INDENT.length) - 1] ?? '';
const isActive = (state: SubRunState | null): boolean => state === 'starting' || state === 'working';
const titleOf = (r: InsideSubRun): string => r.name ?? r.kind ?? tr('insideRun.untitled');
const clock = (ms: number): string => new Intl.DateTimeFormat(getLocale(), { hour: '2-digit', minute: '2-digit', second: '2-digit' }).format(new Date(ms));
const present = (v: string | null): v is string => v !== null;

function duration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${String(s)} s` : `${String(Math.floor(s / 60))} min ${String(s % 60)} s`;
}

/** Mirror of `SubRunTokens::total`: input plus output where either was given, else the CLI's one figure. */
function tokensTotal(t: SubRunTokens | null | undefined): number | null {
  if (t == null) return null;
  const input = t.input_tokens ?? null, output = t.output_tokens ?? null;
  if (input === null) return output ?? t.total_tokens ?? null;
  return output === null ? input : input + output;
}

/** The sub-agents' tokens beside the run's own, and whether the CLI counted them in its total or the app added them. */
function subAgentTokens(usage: InsideUsage | null | undefined, runTokens: number | null): string {
  const sub = tokensTotal(usage?.tokens);
  if (usage == null || sub === null) return tr('insideTab.tokensNotReported');
  const partial = usage.reported < usage.sub_agents ? ` ${tr('insideTab.partReported', { reported: usage.reported, total: usage.sub_agents })}` : '';
  const figures = { sub: count(sub), run: count(runTokens ?? 0) };
  switch (usage.accounting) {
    case 'included_in_parent':
      return `${tr(runTokens === null ? 'insideTab.tokens.includedOnly' : 'insideTab.tokens.included', figures)}${partial}`;
    case 'added_separately':
      return `${tr(runTokens === null ? 'insideTab.tokens.addedOnly' : 'insideTab.tokens.added', figures)}${partial}`;
    case 'not_reported':
    case null:
      return tr('insideTab.tokensNotReported');
    default:
      return usage.accounting satisfies never;
  }
}

function doing(state: LiveWorkerState): string | null {
  switch (state.kind) {
    case 'thinking': return tr('insideRun.thinking');
    case 'tool_call': return tr('insideRun.calling', { tool: state.tool_name });
    case 'starting': case 'writing': case 'waiting_answer': case 'waiting_plan': case 'checking_output': case 'stuck': return null;
    default: return state satisfies never;
  }
}

/** Its stored state in words, or while it is at work the live picture laid over it. */
function stateWords(node: InsideTreeNode): string | null {
  const { subRun, live } = node;
  if (live === null) return subRun.state === null ? null : stateWord(subRun.state);
  if (live.state.kind === 'starting') return stateWord('starting');
  const now = doing(live.state);
  return now === null ? stateWord('working') : tr('insideTab.workingDoing', { doing: now });
}

/** A text of the run, cut to a few lines with "Show more"; shown as text, never as HTML. */
function BoundedText(props: { readonly label: string; readonly text: string; readonly testId: string }): ReactElement {
  const { label, text, testId } = props;
  const [full, setFull] = useState<boolean>(false);
  const head = text.split('\n', CLIP_LINES).join('\n').slice(0, CLIP_CHARS);
  const cut = head.length < text.length;
  return (
    <div className="min-w-0 space-y-0.5">
      <h5 className="font-medium text-muted-foreground">{label}</h5>
      <p data-testid={testId} className="whitespace-pre-wrap break-words text-foreground">{cut && !full ? `${head}…` : text}</p>
      {cut ? <Button variant="link" size="xs" className="px-0" onClick={(): void => { setFull(!full); }} testId={`${testId}-more`}>{tr(full ? 'insideTab.showLess' : 'insideTab.showMore')}</Button> : null}
    </div>
  );
}

type DetailState =
  | { readonly kind: 'idle' } | { readonly kind: 'loading' } | { readonly kind: 'failed' }
  | { readonly kind: 'ready'; readonly detail: InsideSubRunDetail };

function SubRunDetail(props: { readonly detail: InsideSubRunDetail; readonly testId: string }): ReactElement {
  const { detail, testId } = props;
  const prompt = detail.sub_run.prompt ?? '', result = detail.sub_run.result ?? '', transcript = detail.transcript ?? '';
  const calls = detail.tool_calls ?? [];
  if (prompt.length + result.length + transcript.length + calls.length === 0) return <p className="text-muted-foreground">{tr('insideTab.nothingMore')}</p>;
  return (
    <>
      {prompt.length > 0 ? <BoundedText label={tr('insideTab.prompt')} text={prompt} testId={`${testId}-prompt`} /> : null}
      {calls.length > 0 ? (
        <div className="space-y-0.5">
          <h5 className="font-medium text-muted-foreground">{tr('insideTab.toolCallsTitle')} <span className="tabular-nums">{count(calls.length)}</span></h5>
          <ol className="max-h-40 space-y-0.5 overflow-y-auto">
            {calls.map((call) => (
              <li key={call.seq} className="flex min-w-0 items-baseline gap-2">
                <span className="shrink-0 font-mono tabular-nums text-muted-foreground">{`#${String(call.seq)}`}</span>
                <span className={cn('shrink-0 font-mono', call.ok === false ? 'text-status-error' : 'text-foreground')}>{call.name}</span>
                {call.summary != null ? <span title={call.summary} className="min-w-0 truncate text-muted-foreground">{call.summary}</span> : null}
              </li>
            ))}
          </ol>
        </div>
      ) : null}
      {transcript.length > 0 ? <BoundedText label={tr('insideTab.whatItWrote')} text={transcript} testId={`${testId}-transcript`} /> : null}
      {result.length > 0 ? <BoundedText label={tr('insideTab.result')} text={result} testId={`${testId}-result`} /> : null}
    </>
  );
}

interface RowProps {
  readonly node: InsideTreeNode;
  readonly level: number;
  readonly subRuns: readonly InsideSubRun[];
  readonly agentName: string | null;
  readonly runSpan: InsideRunSpan | null;
  readonly loadSubRun: (subRunId: string) => Promise<InsideSubRunDetail>;
}

interface Lane { readonly id: string; readonly label: string; readonly from: number; readonly to: number | null; readonly tone: string }

/**
 * A small timeline: a lane for the main agent, one for this sub-agent and one for each it started,
 * on the run's span (else on what its sub-agents tell). One still at work runs to the axis' end.
 */
function SubRunTimeline(props: Omit<RowProps, 'node' | 'level' | 'loadSubRun'> & { readonly subRun: InsideSubRun; readonly testId: string }): ReactElement {
  const { subRun, subRuns, agentName, runSpan, testId } = props;
  const started = subRuns.filter((r) => r.parent_sub_run_id === subRun.id);
  const known = [subRun, ...subRuns].flatMap((r) => [r.started_at_utc_ms, r.ended_at_utc_ms ?? r.started_at_utc_ms]);
  const start = runSpan?.startedAtMs ?? Math.min(...known);
  const end = Math.max(runSpan?.endedAtMs ?? Math.max(...known), start + 1);
  const at = (ms: number): number => Math.min(100, Math.max(0, ((ms - start) / (end - start)) * 100));
  const lane = (r: InsideSubRun): Lane => ({
    id: r.id, label: titleOf(r), from: r.started_at_utc_ms, to: r.ended_at_utc_ms ?? null, tone: r.state === null ? 'bg-status-idle' : STATE_TONE[r.state],
  });
  const lanes: readonly Lane[] = [
    { id: 'main', label: agentName ?? tr('insideTab.mainAgent'), from: start, to: end, tone: 'bg-muted-foreground/40' }, lane(subRun), ...started.slice(0, TIMELINE_CHILDREN).map(lane),
  ];
  return (
    <div data-testid={`${testId}-timeline`} className="space-y-1">
      <h5 className="font-medium text-muted-foreground">{tr('session.view.timeline')}</h5>
      {lanes.map((l) => {
        const left = Math.min(at(l.from), 100 - MIN_BAR_PCT);
        const width = Math.max(MIN_BAR_PCT, at(l.to ?? end) - left);
        return (
          <div key={l.id} className="grid grid-cols-[6rem_1fr] items-center gap-2">
            <span title={l.label} className="truncate text-muted-foreground">{l.label}</span>
            <span className="relative h-1.5 rounded-full bg-border">
              <span
                data-testid={`${testId}-lane-${l.id}`} title={l.to === null ? tr('insideTab.stillWorking') : duration(l.to - l.from)}
                style={{ left: `${left.toFixed(1)}%`, width: `${width.toFixed(1)}%` }} className={cn('absolute inset-y-0 rounded-full', l.tone)}
              />
            </span>
          </div>
        );
      })}
      {started.length > TIMELINE_CHILDREN ? <p className="tabular-nums text-muted-foreground">{tr('insideTab.moreNotShown', { n: count(started.length - TIMELINE_CHILDREN) })}</p> : null}
    </div>
  );
}

/** One sub-agent: a button that opens its detail in place, read once on demand; then the ones it started. */
function SubRunRow(props: RowProps): ReactElement {
  const { node, level, subRuns, agentName, runSpan, loadSubRun } = props;
  const { subRun } = node;
  const detailId = useId();
  const [open, setOpen] = useState<boolean>(false);
  const [detail, setDetail] = useState<DetailState>({ kind: 'idle' });
  const load = (): void => {
    setDetail({ kind: 'loading' });
    loadSubRun(subRun.id).then((d) => { setDetail({ kind: 'ready', detail: d }); }, () => { setDetail({ kind: 'failed' }); });
  };
  const active = isActive(subRun.state);
  const ended = subRun.ended_at_utc_ms ?? null;
  const tokens = tokensTotal(subRun.tokens), calls = subRun.tool_calls ?? null;
  // A sub-agent's tokens come with its end: one still at work shows none rather than "not reported".
  const facts = [
    stateWords(node),
    ended === null ? null : duration(ended - subRun.started_at_utc_ms),
    calls === null ? null : tr(calls === 1 ? 'insideTab.toolCalls.one' : 'insideTab.toolCalls.other', { n: count(calls) }),
    active ? null : tokens === null ? tr('ui.agentCard.notReported') : tr(subRun.tokens_incomplete ? 'insideTab.tokensIncomplete' : 'insideTab.tokensN', { n: count(tokens) }),
  ].filter(present);
  // Its kind beside the name the CLI gave it (the title is the kind when it has no name).
  const kind = subRun.name != null && subRun.kind != null && subRun.kind !== subRun.name ? subRun.kind : null;
  const task = subRun.task ?? null;
  const parentId = subRun.parent_sub_run_id ?? null;
  const parent = parentId === null ? undefined : subRuns.find((r) => r.id === parentId);
  const startedBy = parentId === null ? tr('insideRun.startedBy', { name: agentName ?? tr('insideTab.runAgent') })
    : parent === undefined ? null : tr('insideRun.startedBy', { name: titleOf(parent) });
  const title = titleOf(subRun), testId = `inside-sub-run-${subRun.id}`;
  return (
    <li data-testid={testId} data-level={level} className="min-w-0">
      <button
        {...part('row')}
        type="button" aria-expanded={open} aria-controls={open ? detailId : undefined} data-testid={`${testId}-open`}
        onClick={(): void => { setOpen(!open); if (!open && detail.kind === 'idle') load(); }} className={cn(ROW, 'flex-wrap', indent(level))}
      >
        <span aria-hidden="true" className={cn('size-2 shrink-0 rounded-full', subRun.state === null ? 'bg-status-idle' : STATE_TONE[subRun.state])} />
        <span title={title} className="min-w-0 flex-1 truncate font-medium text-foreground">
          {title}{kind !== null ? <span data-testid={`${testId}-kind`} className="ml-1.5 font-normal text-muted-foreground">{kind}</span> : null}
        </span>
        <span data-testid={`${testId}-facts`} className="shrink-0 tabular-nums text-muted-foreground">{facts.join(' · ')}</span>
        {task !== null ? <span data-testid={`${testId}-task`} title={task} className="basis-full truncate pl-4 text-muted-foreground">{task}</span> : null}
      </button>
      {open ? (
        <div {...part('well')} id={detailId} data-testid={`${testId}-detail`} className={cn('my-1 min-w-0 space-y-2 rounded-md bg-muted/50 py-2 pr-2.5', indent(level + 1))}>
          <p className="text-muted-foreground">
            {[startedBy, subRun.mode === null ? null : modeWord(subRun.mode)].filter(present).join(' · ')}
            {subRun.model != null ? <span className="ml-2 font-mono">{subRun.model}</span> : null}
          </p>
          <p className="tabular-nums text-muted-foreground">{`${tr('insideTab.startedAt', { time: clock(subRun.started_at_utc_ms) })}${ended === null ? '' : ` · ${tr('insideTab.endedAt', { time: clock(ended) })}`}`}</p>
          <SubRunTimeline subRun={subRun} subRuns={subRuns} agentName={agentName} runSpan={runSpan} testId={testId} />
          {detail.kind === 'ready' ? <SubRunDetail detail={detail.detail} testId={testId} />
            : detail.kind === 'failed' ? (
              <div className="flex flex-wrap items-center gap-2">
                <p className="text-muted-foreground">{tr('insideTab.subFailed')}</p>
                <Button variant="secondary" size="xs" onClick={load} testId={`${testId}-retry`}>{tr('insideRun.tryAgain')}</Button>
              </div>
            ) : <p className="text-muted-foreground">{tr('insideTab.subReading')}</p>}
        </div>
      ) : null}
      {node.children.length > 0 ? (
        <ul className="space-y-0.5">
          {node.children.map((child) => <SubRunRow key={child.subRun.id} {...props} node={child} level={level + 1} />)}
        </ul>
      ) : null}
      {node.hiddenBelow > 0 ? <p data-testid={`${testId}-more`} className={cn('py-1 tabular-nums text-muted-foreground', indent(level + 1))}>{tr('insideTab.moreInside', { n: count(node.hiddenBelow) })}</p> : null}
    </li>
  );
}

/** How a process ended, in words; `ended_by: run` is a forecast made before the run's cleanup, said as one. */
function processEnd(p: InsideProcess): readonly [string, string] | null {
  if (!p.left_running) return [tr('insideTab.end.during'), tr('insideTab.end.duringHint')];
  if (p.ended_by === 'run') return [tr('insideTab.end.withRun'), tr('insideTab.end.withRunHint')];
  if (p.ended_by === 'orphan_cleanup') return [tr('insideTab.end.cleanup'), tr('insideTab.end.cleanupHint')];
  return null;
}

type CommandState = { readonly status: 'reading' } | { readonly status: 'ended' } | InsideCommandRead;

/** An argument as a shell would take it back: bare when it is plain, else single-quoted. */
const shellWord = (arg: string): string => (/^[\w@%+=:,./-]+$/.test(arg) ? arg : `'${arg.replaceAll("'", `'\\''`)}'`);

function CommandBody(props: { readonly state: CommandState; readonly testId: string }): ReactElement {
  const { state, testId } = props;
  const [copied, setCopied] = useState<boolean>(false);
  if (state.status !== 'shown') {
    const sentence = state.status === 'reading' ? tr('insideTab.command.reading') : state.status === 'ended' ? tr('insideTab.command.ended') : state.sentence;
    return <p data-testid={`${testId}-sentence`} className={state.status === 'reading' ? 'text-muted-foreground' : 'text-foreground'}>{sentence}</p>;
  }
  const { arguments: args, cut, more } = state.command;
  const facts = [cut ? tr('insideTab.command.cut') : null, more > 0 ? tr('insideTab.moreNotShown', { n: count(more) }) : null].filter(present);
  const copy = (): void => { navigator.clipboard?.writeText(args.map(shellWord).join(' ')).then(() => { setCopied(true); }, () => undefined); };
  return (
    <>
      <div className="flex min-w-0 items-start gap-1">
        {/* Each argument is its own token: an argument can hold spaces. */}
        <p data-testid={`${testId}-text`} className="max-h-40 min-w-0 flex-1 overflow-y-auto break-words font-mono leading-5 text-foreground">
          {args.map((arg, i) => <span {...part('code')} key={`${String(i)}-${arg}`} className="mr-1 inline-block max-w-full rounded-sm bg-muted px-1 [overflow-wrap:anywhere]">{arg}</span>)}
        </p>
        <Button variant="ghost" size="icon-sm" ariaLabel={copied ? tr('output.copied') : tr('insideTab.command.copy')} onClick={copy} testId={`${testId}-copy`}>
          {copied ? <Icon name="check" aria-hidden="true" className="size-3.5" /> : <Icon name="copy" aria-hidden="true" className="size-3.5" />}
        </Button>
      </div>
      {facts.length > 0 ? <p className="tabular-nums text-muted-foreground">{facts.join(' · ')}</p> : null}
      <p className="text-muted-foreground">{tr('insideTab.command.foot')}</p>
    </>
  );
}

/**
 * The program name as the trigger of one small popover with its full command, asked for at each
 * opening and held in this state only: closing drops it. Rest on it half a second, click it, or
 * Enter on it; an ended process asks nothing.
 */
function ProcessCommand(props: { readonly process: InsideProcess; readonly ended: boolean; readonly read: () => Promise<InsideCommandRead> }): ReactElement {
  const { process: p, ended, read } = props;
  const [opened, setOpened] = useState<'hover' | 'click' | null>(null);
  const [state, setState] = useState<CommandState>({ status: 'reading' });
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const opening = useRef<number>(0);
  useEffect(() => (): void => { clearTimeout(timer.current); opening.current += 1; }, []);
  const open = (how: 'hover' | 'click'): void => {
    clearTimeout(timer.current);
    const n = ++opening.current;
    setOpened(how);
    if (ended) { setState({ status: 'ended' }); return; }
    setState({ status: 'reading' });
    const settle = (next: CommandState): void => { if (opening.current === n) setState(next); };
    read().then(settle, () => { settle({ status: 'refused', sentence: tr('insideTab.command.unread') }); });
  };
  const close = (): void => { clearTimeout(timer.current); opening.current += 1; setOpened(null); setState({ status: 'reading' }); };
  // A click pins a popover the pointer opened; Enter does the same as a click, and nothing twice.
  const toggle = (): void => { if (opened === null) open('click'); else if (opened === 'hover') setOpened('click'); else close(); };
  const testId = `inside-process-${String(p.pid)}`;
  return (
    <span
      className="flex min-w-0"
      onPointerEnter={(): void => { clearTimeout(timer.current); if (opened === null) timer.current = setTimeout(() => { open('hover'); }, HOVER_OPEN_MS); }}
      onPointerLeave={(): void => { clearTimeout(timer.current); if (opened === 'hover') timer.current = setTimeout(close, HOVER_CLOSE_MS); }}
    >
      <Popover open={opened !== null} onOpenChange={(next): void => { if (!next) close(); }} className="min-w-0">
        <button
          {...part('button', { variant: 'ghost' })}
          type="button" aria-expanded={opened !== null} data-testid={`${testId}-program`}
          onClick={toggle} onKeyDown={(e): void => { if (e.key === 'Enter') { e.preventDefault(); toggle(); } }}
          className="block max-w-full truncate rounded-sm font-mono text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          {p.command.length > 0 ? p.command : tr('insideTab.unnamedProgram')}
        </button>
        <PopoverContent className="w-80 space-y-1.5" testId={`${testId}-command`}>
          <CommandBody state={state} testId={`${testId}-command`} />
        </PopoverContent>
      </Popover>
    </span>
  );
}

/**
 * The processes in the order of time, each child right under its parent: the latest row before it
 * with its parent's pid (a pid comes back later as another process), so a chain never loops.
 */
function nestProcesses(processes: readonly InsideProcess[]): ReadonlyArray<{ readonly process: InsideProcess; readonly level: number }> {
  const childrenOf = new Map<number, number[]>();
  processes.forEach((p, i) => {
    let parent = -1;
    for (let j = i - 1; j >= 0 && p.parent_pid != null; j -= 1) if (processes[j]?.pid === p.parent_pid) { parent = j; break; }
    childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), i]);
  });
  const out: Array<{ readonly process: InsideProcess; readonly level: number }> = [];
  const visit = (i: number, level: number): void => {
    const p = processes[i];
    if (p !== undefined) out.push({ process: p, level });
    for (const child of childrenOf.get(i) ?? []) visit(child, level + 1);
  };
  for (const top of childrenOf.get(-1) ?? []) visit(top, 1);
  return out;
}

interface ProcessListProps {
  readonly processes: readonly InsideProcess[];
  readonly more: number;
  readonly running: boolean;
  readonly readCommand: (request: ProcessCommandLineRequest) => Promise<InsideCommandRead>;
}

/** The processes worth keeping, folded: program name and kind only; a process's command only in its popover. */
function ProcessList(props: ProcessListProps): ReactElement {
  const { processes, more, running, readCommand } = props;
  const [open, setOpen] = useState<boolean>(false);
  // A process still going counts its time up to now: its stored last sighting moves only with the watch.
  const [now, setNow] = useState<number>(() => Date.now());
  useEffect(() => {
    if (!running || !open) return undefined;
    const timer = setInterval(() => { setNow(Date.now()); }, 1000);
    return (): void => { clearInterval(timer); };
  }, [running, open]);
  const left = running ? 0 : processes.filter((p) => processEnd(p) === null).length;
  return (
    <section data-testid="inside-processes" className="space-y-1 border-t border-border pt-3">
      <button {...part('row')} type="button" aria-expanded={open} onClick={(): void => { setOpen(!open); }} data-testid="inside-processes-toggle" className={cn(ROW, 'pl-1')}>
        <Icon name="chevron-right" aria-hidden="true" className={cn('size-3.5 shrink-0 text-muted-foreground transition-transform', open ? 'rotate-90' : '')} />
        <span className="font-medium text-foreground">{tr('insideTab.processes')}</span>
        <span className="tabular-nums text-muted-foreground">{count(processes.length + more)}</span>
        {left > 0 ? <span className="tabular-nums text-muted-foreground">{`· ${tr('insideTab.leftRunningCount', { n: count(left) })}`}</span> : null}
      </button>
      {open ? (
        <ul className="space-y-0.5">
          {nestProcesses(processes).map(({ process: p, level }) => {
            const end = running ? null : processEnd(p);
            return (
              <li key={`${String(p.pid)}-${String(p.first_seen_utc_ms)}`} data-testid={`inside-process-${String(p.pid)}`} data-level={level} className={cn('flex min-w-0 items-center gap-2 py-1', indent(level))}>
                <ProcessCommand
                  process={p} ended={p.ended_by != null || (!running && !p.left_running)}
                  read={(): Promise<InsideCommandRead> => readCommand({ pid: p.pid, first_seen_utc_ms: p.first_seen_utc_ms })}
                />
                {p.kind !== null ? <span className="shrink-0 text-muted-foreground">{kindWord(p.kind)}</span> : null}
                <span className="ml-auto shrink-0 tabular-nums text-muted-foreground">{duration((running && p.ended_by == null ? Math.max(now, p.last_seen_utc_ms) : p.last_seen_utc_ms) - p.first_seen_utc_ms)}</span>
                {running ? null : end === null
                  ? <Badge tone="warning" title={tr('insideTab.leftRunningHint')} testId={`inside-process-${String(p.pid)}-left`}>{tr('insideRun.leftRunning')}</Badge>
                  : <span title={end[1]} className="shrink-0 text-muted-foreground">{end[0]}</span>}
              </li>
            );
          })}
          {more > 0 ? <li data-testid="inside-processes-more" className="py-1 pl-2 tabular-nums text-muted-foreground">{tr('insideRun.moreProcesses', { n: count(more) })}</li> : null}
        </ul>
      ) : null}
    </section>
  );
}

function InsideContent(props: InsideTabPanelProps & { readonly inside: InsideRead }): ReactElement {
  const { invocationId, inside, source, agentName, runTokens, running, runSpan, onInspectInvocation } = props;
  const subRuns = inside.sub_runs ?? [], processes = inside.processes ?? [];
  const questions = inside.consult_invocation_ids ?? [];
  const total = Math.max(inside.usage?.sub_agents ?? 0, subRuns.length);
  const working = source.live?.active_subagents ?? subRuns.filter((r) => isActive(r.state)).length;
  const tree = inside.recorded ? source.buildTree(subRuns, source.live?.working ?? [], TREE_DEPTH) : [];
  const empty = !inside.recorded ? tr('insideRun.notRecorded')
    : total > 0 ? null : tr(inside.cli_reports_sub_agents ? 'insideTab.startedNone' : 'insideRun.cliSilent');
  return (
    <div data-testid="inside-tab-panel" className="min-w-0 space-y-3 text-xs">
      {empty !== null ? <p data-testid="inside-empty" className="text-muted-foreground">{empty}</p> : (
        <p data-testid="inside-summary" className="tabular-nums text-foreground">
          {[tr(total === 1 ? 'watch.subAgents.one' : 'watch.subAgents.other', { n: count(total) }), working > 0 ? tr('insideTab.stillWorkingCount', { n: count(working) }) : null, subAgentTokens(inside.usage, runTokens)].filter(present).join(' · ')}
        </p>
      )}
      {inside.recorded && inside.started_while_off ? <p data-testid="inside-turned-off" className="tabular-nums text-muted-foreground">{tr('insideRun.startedWhileOff', { n: count(total) })}</p> : null}
      {tree.length > 0 ? (
        <ul aria-label={tr('replay.subAgents')} className="space-y-0.5">
          {tree.map((node) => <SubRunRow key={node.subRun.id} node={node} level={1} subRuns={subRuns} agentName={agentName} runSpan={runSpan ?? null} loadSubRun={source.loadSubRun} />)}
        </ul>
      ) : null}
      {questions.length > 0 && onInspectInvocation !== undefined ? (
        <div data-testid="inside-questions" className="flex flex-wrap items-center gap-x-1">
          <span className="text-muted-foreground">{tr('insideTab.questionsAsked')}</span>
          {questions.map((id, i) => (
            <Button key={id} variant="link" size="xs" ariaLabel={tr('insideTab.openQuestion', { n: i + 1 })} onClick={(): void => { onInspectInvocation(id); }} testId={`inside-question-${id}`}>
              {tr('insideTab.question', { n: i + 1 })}
            </Button>
          ))}
        </div>
      ) : null}
      {inside.recorded && processes.length + inside.processes_more > 0 ? (
        <ProcessList processes={processes} more={inside.processes_more} running={running} readCommand={(request) => source.readCommand(invocationId, request)} />
      ) : null}
    </div>
  );
}

function WatchedInside(props: InsideTabPanelProps & { readonly onRetry: () => void }): ReactElement {
  const { invocationId, source, onRetry } = props;
  const { read, watch } = source;
  useEffect(() => watch(invocationId), [watch, invocationId]);
  if (read === undefined || read.status === 'loading') return <p data-testid="inside-loading" className="text-xs text-muted-foreground">{tr('insideTab.reading')}</p>;
  if (read.status === 'failed') {
    return (
      <div data-testid="inside-error" className="flex flex-wrap items-center gap-2 text-xs">
        <p className="text-muted-foreground">{tr('insideTab.failed')}</p>
        <Button variant="secondary" size="xs" onClick={onRetry} testId="inside-retry">{tr('insideRun.tryAgain')}</Button>
      </div>
    );
  }
  return <InsideContent {...props} inside={read.inside} />;
}

/** The Inside tab: watched while it is shown, its watch stopped when it is hidden or the drawer closes; "Try again" starts it anew. */
export function InsideTabPanel(props: InsideTabPanelProps): ReactElement {
  // The tab words itself through the language in force; reading it here redraws the tab when it changes.
  useI18n();
  const [attempt, setAttempt] = useState<number>(0);
  return <WatchedInside key={attempt} {...props} onRetry={(): void => { setAttempt((n) => n + 1); }} />;
}
