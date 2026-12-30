import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { Button, Icon, StatusIndicator, cn, formatNumber, getLocale, part, useI18n } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { MarkdownDocumentViewer } from './outputs/MarkdownDocumentViewer';

/** A titled part of the inspector: a quiet heading and its content, separated from the next by space. */
export function InspectorSection(props: {
  readonly title: string;
  readonly count?: number | null | undefined;
  readonly countTestId?: string | undefined;
  readonly testId?: string | undefined;
  readonly actions?: ReactNode | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}): ReactElement {
  const { title, count, countTestId, testId, actions, className, children } = props;
  return (
    <section {...(testId !== undefined ? { 'data-testid': testId } : {})} aria-label={title} className={cn('min-w-0 space-y-2', className)}>
      <div className="flex min-w-0 items-center justify-between gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">
          {title}
          {count != null ? <span {...(countTestId !== undefined ? { 'data-testid': countTestId } : {})} className="ml-1.5 tabular-nums">{formatNumber(count, getLocale())}</span> : null}
        </h3>
        {actions !== undefined ? <div className="flex shrink-0 items-center gap-1">{actions}</div> : null}
      </div>
      {children}
    </section>
  );
}

/**
 * A part of the inspector that opens on demand: a button row with a chevron, `aria-expanded`.
 * Its content stays in the page while closed (hidden), unless `lazy`: then it is drawn only open
 * (a watch or a heavy viewer starts only when the reader asks for it).
 */
export function InspectorDisclosure(props: {
  readonly title: string;
  readonly hint?: ReactNode | undefined;
  readonly testId: string;
  readonly defaultOpen?: boolean | undefined;
  readonly lazy?: boolean | undefined;
  /** Drawn beside the toggle, always visible (a download link). */
  readonly actions?: ReactNode | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly children: ReactNode | (() => ReactNode);
}): ReactElement {
  const { title, hint, testId, defaultOpen = false, lazy = false, actions, onOpenChange, children } = props;
  const [open, setOpen] = useState<boolean>(defaultOpen);
  const contentId = useId();
  const sectionRef = useRef<HTMLElement>(null);
  // Opened from a link (`?tab=inside`), the section is brought into view once.
  useLayoutEffect(() => {
    if (defaultOpen) sectionRef.current?.scrollIntoView?.({ block: 'nearest' });
    // Only on mount.
  }, [defaultOpen]);
  return (
    <section ref={sectionRef} data-testid={testId} data-open={open ? 'true' : 'false'} className="min-w-0">
      <div className="flex min-w-0 items-center gap-2">
        <button
          type="button"
          {...part('row')}
          aria-expanded={open}
          aria-controls={contentId}
          data-testid={`${testId}-toggle`}
          onClick={(): void => { setOpen(!open); onOpenChange?.(!open); }}
          className="-mx-1.5 flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1.5 text-left text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
        >
          <Icon name="chevron-right" aria-hidden="true" className={cn('size-3.5 shrink-0 transition-transform motion-reduce:transition-none', open && 'rotate-90')} />
          <span className="shrink-0 text-foreground">{title}</span>
          {hint !== undefined ? <span className="min-w-0 truncate font-normal tabular-nums">{hint}</span> : null}
        </button>
        {actions !== undefined ? <div className="flex shrink-0 items-center gap-1">{actions}</div> : null}
      </div>
      <div id={contentId} hidden={!open} className="pt-1.5 pb-2 pl-5">
        {lazy && !open ? null : typeof children === 'function' ? children() : children}
      </div>
    </section>
  );
}

/** A small Copy button that says "Copied" for a moment. */
export function CopyButton(props: { readonly text: string; readonly label?: string | undefined; readonly testId?: string | undefined }): ReactElement {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return undefined;
    const timer = window.setTimeout(() => { setCopied(false); }, 1500);
    return (): void => { window.clearTimeout(timer); };
  }, [copied]);
  return (
    <Button
      variant="ghost" size="xs" testId={props.testId}
      onClick={(): void => { void navigator.clipboard?.writeText(props.text).then(() => { setCopied(true); }, () => undefined); }}
    >
      <Icon name={copied ? 'check' : 'copy'} aria-hidden="true" />
      {copied ? t('inspect.copied') : (props.label ?? t('inspect.copy'))}
    </Button>
  );
}

/** The agent's answer as readable text (markdown), never a monospace box. */
export function AnswerText(props: { readonly text: string; readonly apiBaseUrl: string; readonly testId: string }): ReactElement {
  return <MarkdownDocumentViewer markdown={props.text} apiBaseUrl={props.apiBaseUrl} compact testId={props.testId} />;
}

/** How a tool call ended, as the list shows it. */
export type ToolCallState = 'running' | 'ok' | 'error' | 'unknown';

const STATE_SHAPE: Readonly<Record<ToolCallState, StatusShape>> = { running: 'running', ok: 'done', error: 'failed', unknown: 'idle' };

/** One row of the tool call list: what was called, on what, how it ended and how long it took. */
export interface ToolCallRowView {
  readonly key: string;
  readonly testId: string;
  readonly seq: number;
  readonly name: string;
  /** The one argument that says what it worked on; `null`: none. */
  readonly arg: string | null;
  readonly state: ToolCallState;
  readonly durationMs: number | null;
  /** The raw input and output, shown when the row opens, each with Copy. */
  readonly input?: string | null | undefined;
  readonly output?: string | null | undefined;
  /** More under the raw text (a full-size notice, a link to the answer it got). */
  readonly extra?: ReactNode | undefined;
}

const formatDuration = (ms: number): string =>
  ms < 1000 ? `${String(Math.max(0, Math.round(ms)))} ms` : `${formatNumber(ms / 1000, getLocale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })} s`;

const prettyJson = (raw: string): string => { try { return JSON.stringify(JSON.parse(raw), null, 2); } catch { return raw; } };

const RAW_WELL = 'max-h-48 overflow-auto whitespace-pre-wrap break-all rounded-md bg-muted/60 px-2.5 py-2 font-mono text-2xs leading-5 text-foreground';

function ToolCallRow(props: { readonly row: ToolCallRowView }): ReactElement {
  const { row } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const rawId = useId();
  const input = row.input != null && row.input.trim().length > 0 ? prettyJson(row.input) : null;
  const output = row.output != null && row.output.trim().length > 0 ? row.output : null;
  const opens = input !== null || output !== null || row.extra !== undefined;
  const stateWord = t(`inspect.toolStatus.${row.state}`);
  const summary = (
    <>
      <span title={stateWord} className="flex size-4 shrink-0 items-center justify-center">
        <StatusIndicator shape={STATE_SHAPE[row.state]} />
        <span className="sr-only">{stateWord}</span>
      </span>
      <span className={cn('shrink-0 font-mono text-xs font-medium', row.state === 'error' ? 'text-status-error' : 'text-foreground')}>{row.name}</span>
      {row.arg !== null ? <span title={row.arg} className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{row.arg}</span> : <span className="flex-1" />}
      {row.durationMs !== null ? <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">{formatDuration(row.durationMs)}</span> : null}
    </>
  );
  return (
    <li data-testid={row.testId} data-state={row.state} className="min-w-0">
      {opens ? (
        <button
          type="button"
          {...part('row', { state: { selected: open } })}
          aria-expanded={open}
          aria-controls={rawId}
          onClick={(): void => { setOpen(!open); }}
          className="-mx-1.5 flex w-[calc(100%+0.75rem)] min-w-0 cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
        >
          {summary}
          <Icon name="chevron-down" aria-hidden="true" className={cn('size-3 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none', open && 'rotate-180')} />
        </button>
      ) : (
        <div className="flex min-w-0 items-center gap-2 py-1">{summary}</div>
      )}
      {opens ? (
        <div id={rawId} hidden={!open} className="space-y-2 pt-1 pb-2 pl-6">
          {input !== null ? (
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <span className="text-2xs font-medium text-muted-foreground">{t('inspect.input')}</span>
                <CopyButton text={input} label={t('inspect.copyInput')} />
              </div>
              <pre className={RAW_WELL}>{input}</pre>
            </div>
          ) : null}
          {output !== null ? (
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <span className="text-2xs font-medium text-muted-foreground">{t('inspect.output')}</span>
                <CopyButton text={output} label={t('inspect.copyOutput')} />
              </div>
              <pre className={cn(RAW_WELL, row.state === 'error' && 'text-status-error')}>{output}</pre>
            </div>
          ) : null}
          {row.extra}
        </div>
      ) : null}
    </li>
  );
}

const SHOWN_CALLS = 10;

/**
 * The tool calls of a run as a readable list. Long lists show the newest few (`tail`, a live run)
 * or the first few, with one control to show them all.
 */
export function ToolCallList(props: { readonly rows: readonly ToolCallRowView[]; readonly tail?: boolean | undefined; readonly testId: string }): ReactElement {
  const { rows, tail = false, testId } = props;
  const { t } = useI18n();
  const [all, setAll] = useState(false);
  const cut = !all && rows.length > SHOWN_CALLS;
  const shown = cut ? (tail ? rows.slice(-SHOWN_CALLS) : rows.slice(0, SHOWN_CALLS)) : rows;
  const toggle = rows.length > SHOWN_CALLS ? (
    <Button variant="ghost" size="xs" testId={`${testId}-all`} onClick={(): void => { setAll(!all); }}>
      {all ? t('inspect.showFewerCalls') : t('inspect.showAllCalls', { n: formatNumber(rows.length, getLocale()) })}
    </Button>
  ) : null;
  return (
    <div className="min-w-0">
      {tail && cut ? toggle : null}
      <ol data-testid={testId} className="min-w-0">
        {shown.map((row) => <ToolCallRow key={row.key} row={row} />)}
      </ol>
      {!tail || !cut ? toggle : null}
    </div>
  );
}

/** What went wrong, in three parts: what happened, why (the raw cause), what to do. */
export interface ProblemView {
  readonly summary: string;
  readonly why?: string | null | undefined;
  readonly whatToDo?: string | null | undefined;
}

/** The failure of a run, said first and plainly, in a quiet error-tinted recess. */
export function ProblemBlock(props: { readonly problem: ProblemView; readonly testId?: string | undefined; readonly whyTestId?: string | undefined }): ReactElement {
  const { problem, testId, whyTestId } = props;
  const { t } = useI18n();
  const why = problem.why?.trim() ?? '';
  const whatToDo = problem.whatToDo?.trim() ?? '';
  return (
    <section {...part('alert', { tone: 'danger' })} role="alert" aria-label={t('inspect.problem')} data-testid={testId} className="space-y-2 rounded-md bg-status-error/8 px-3 py-2.5 text-xs">
      <p className="flex items-start gap-2 text-sm font-medium leading-6 text-foreground">
        <StatusIndicator shape="failed" className="mt-1.5" />
        <span>{problem.summary}</span>
      </p>
      {why.length > 0 ? (
        <div className="space-y-0.5 pl-4">
          <div className="text-2xs font-medium text-muted-foreground">{t('inspect.problem.why')}</div>
          <p data-testid={whyTestId} className="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-2xs leading-5 text-status-error">{why}</p>
        </div>
      ) : null}
      {whatToDo.length > 0 ? (
        <div className="space-y-0.5 pl-4">
          <div className="text-2xs font-medium text-muted-foreground">{t('inspect.problem.whatToDo')}</div>
          <p className="leading-5 text-foreground">{whatToDo}</p>
        </div>
      ) : null}
    </section>
  );
}
