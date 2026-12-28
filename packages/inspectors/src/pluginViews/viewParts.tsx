import { createContext, useContext } from 'react';
import type { Context, ReactElement, ReactNode } from 'react';
import type {
  PluginActionCall, PluginBadge, PluginChoice, PluginChoiceRequest, PluginHostProposalsApi, PluginHostRunsApi, PluginKeyValue, PluginMetric, PluginTone,
  PluginValueFormat, PluginViewData, SpecDiffLineKind, Value,
} from '@prometheon/contracts';
import {
  ActionMenu, Badge, Button, DropdownMenuItem, cn, formatCurrency, formatDateTime, formatDurationShort, formatNumber, part, translate, useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { DIFF_LINE_CLASS } from '../outputs/UnifiedDiffViewer';

// The parts every declared view shares (D-094). Plugin text is always plain React text: never
// HTML, markdown, a URL or a colour. A tone picks one of the design system's status colours.

/** What one check of a text field's `pattern` found; a check that was cut counts as no match. */
export type PatternResult = 'match' | 'no_match' | 'cut';
/** Runs a pattern against a value off the screen's thread (`FormView`'s worker checker). */
export type PatternChecker = (pattern: string, flags: string, value: string) => Promise<PatternResult>;

/** A view an action answered with, drawn below the place that was clicked; `null` when it cannot be shown. */
export interface InlineAnswer {
  readonly place: string;
  readonly title: string;
  readonly view: PluginViewData | null;
}

/** What the views of one surface may do: given by `PluginViewRenderer`, absent where a view is only shown. */
export interface PluginViewActions {
  /**
   * Runs one call of the plugin's manifest on an explicit click, asking first when it carries a
   * `confirm` (or the plugin spends quota). `values` (a form's) are laid over its arguments.
   * Resolves `true` once the action ran and answered.
   */
  readonly run: (call: PluginActionCall, place: string, values?: Readonly<Record<string, Value>>) => Promise<boolean>;
  readonly busy: boolean;
  /** A call's words: its own label, else its action's, else the action id. */
  readonly labelOf: (call: PluginActionCall) => string;
  readonly inline: InlineAnswer | null;
  readonly hideInline: () => void;
  readonly renderView: (view: PluginViewData | null, place: string) => ReactNode;
  readonly checkPattern: PatternChecker;
  readonly listChoices?: ((request: PluginChoiceRequest) => Promise<readonly PluginChoice[]>) | undefined;
  readonly runs?: PluginHostRunsApi | undefined;
  readonly proposals?: PluginHostProposalsApi | undefined;
  readonly onDataChanged?: (() => void) | undefined;
}

export const PluginViewActionsContext: Context<PluginViewActions | null> = createContext<PluginViewActions | null>(null);

export function usePluginViewActions(): PluginViewActions | null {
  return useContext(PluginViewActionsContext);
}

/** A tone's ink. */
export const TONE_TEXT: Readonly<Record<PluginTone, string>> = {
  neutral: 'text-muted-foreground', info: 'text-status-running', success: 'text-status-success', warning: 'text-status-warning', danger: 'text-status-error',
};
const TONE_DOT: Readonly<Record<PluginTone, string>> = {
  neutral: 'bg-status-idle', info: 'bg-status-running', success: 'bg-status-success', warning: 'bg-status-warning', danger: 'bg-status-error',
};

export function ToneDot(props: { readonly tone: PluginTone | null | undefined }): ReactElement | null {
  return props.tone == null ? null : <span aria-hidden="true" className={cn('inline-block size-2 shrink-0 rounded-full', TONE_DOT[props.tone])} />;
}

export function Badges(props: { readonly badges: readonly PluginBadge[] | null | undefined }): ReactElement | null {
  const badges = props.badges ?? [];
  if (badges.length === 0) return null;
  return <span className="inline-flex flex-wrap gap-1">{badges.map((b, i) => <Badge key={i} tone={b.tone ?? 'neutral'}>{b.label}</Badge>)}</span>;
}

export function Entries(props: { readonly entries: readonly PluginKeyValue[] | null | undefined }): ReactElement | null {
  const entries = props.entries ?? [];
  if (entries.length === 0) return null;
  return (
    <dl className="grid grid-cols-[minmax(0,10rem)_1fr] gap-x-3 gap-y-0.5 text-xs">
      {entries.map((e, i) => [
        <dt key={`k${String(i)}`} className="text-muted-foreground">{e.label}</dt>,
        <dd key={`v${String(i)}`} className="min-w-0 break-words text-foreground tabular-nums">{e.value}</dd>,
      ])}
    </dl>
  );
}

/** A JSON value as plain text: strings as they are, everything else as JSON. */
export function cellText(value: Value | undefined): string {
  return value == null ? '' : typeof value === 'string' ? value : JSON.stringify(value);
}

/** A value in its format: the plugin keeps the number, the host adds units and the language's form. */
export function formatValue(value: Value | undefined, format: PluginValueFormat | null | undefined, locale: Locale): string {
  if (typeof value !== 'number') return cellText(value);
  const kind = format ?? 'text';
  switch (kind) {
    case 'number': return formatNumber(value, locale);
    case 'percent': return formatNumber(value, locale, { style: 'percent', maximumFractionDigits: 1 });
    case 'duration_ms': return formatDurationShort(value, locale);
    case 'tokens': return translate(locale, 'pluginView.tokens', { n: formatNumber(value, locale) });
    case 'usd': return translate(locale, 'pluginView.estimate', { amount: formatCurrency(value, locale) });
    case 'date_time': return formatDateTime(value, locale);
    case 'text':
    case 'mono': return String(value);
    default: return kind satisfies never;
  }
}

/** One figure: its value in its format, or a dash with the reason it is missing. */
export function Metric(props: { readonly metric: PluginMetric }): ReactElement {
  const { locale } = useI18n();
  const { label, value, format, missing_reason: reason } = props.metric;
  return (
    <span className="inline-flex items-baseline gap-1 text-xs">
      {label != null ? <span className="text-muted-foreground">{label}</span> : null}
      {value != null ? (
        <span className={cn('text-foreground tabular-nums', format === 'mono' && 'font-mono')}>{formatValue(value, format, locale)}</span>
      ) : (
        <>
          <span className="text-muted-foreground">—</span>
          {reason != null ? <span className="text-muted-foreground">{reason}</span> : null}
        </>
      )}
    </span>
  );
}

/** One call as a button: disabled (with its reason) while another runs or where nothing can run. */
export function CallButton(props: {
  readonly call: PluginActionCall;
  readonly place: string;
  readonly variant?: 'secondary' | 'ghost' | 'link' | undefined;
  readonly testId?: string | undefined;
}): ReactElement {
  const ctx = usePluginViewActions();
  const { call, place } = props;
  const reason = call.disabled_reason ?? null;
  return (
    <Button
      variant={call.tone === 'danger' ? 'danger' : props.variant ?? 'secondary'}
      size="xs"
      disabled={ctx === null || ctx.busy || reason !== null}
      title={reason ?? undefined}
      testId={props.testId ?? `plugin-call-${call.action}`}
      onClick={(): void => { if (ctx !== null) void ctx.run(call, place); }}
    >
      {ctx?.labelOf(call) ?? call.label ?? call.action}
    </Button>
  );
}

const isDestructiveCall = (call: PluginActionCall): boolean =>
  call.tone === 'danger' || call.confirm?.destructive === true;

/**
 * The calls of one row, card or cell: the first non-destructive call as a button, the rest
 * (and every destructive call, even when listed first) in a quiet menu (DESIGN §6).
 */
export function CallBar(props: { readonly calls: readonly PluginActionCall[] | null | undefined; readonly place: string; readonly title: string }): ReactElement | null {
  const ctx = usePluginViewActions();
  const { t } = useI18n();
  const calls = props.calls ?? [];
  if (calls.length === 0) return null;
  const primaryIndex = calls.findIndex((c) => !isDestructiveCall(c));
  const primary = primaryIndex >= 0 ? calls[primaryIndex] : undefined;
  const menu = primaryIndex >= 0 ? calls.filter((_, i) => i !== primaryIndex) : calls;
  return (
    <span className="inline-flex shrink-0 items-center gap-1">
      {primary !== undefined ? <CallButton call={primary} place={props.place} /> : null}
      {menu.length > 0 ? (
        <ActionMenu ariaLabel={t('pluginView.moreActions', { title: props.title })}>
          {menu.map((c, i) => (
            <DropdownMenuItem
              key={i}
              destructive={isDestructiveCall(c)}
              disabled={ctx === null || ctx.busy || c.disabled_reason != null}
              testId={`plugin-call-${c.action}`}
              onSelect={(): void => { if (ctx !== null) void ctx.run(c, props.place); }}
            >
              {ctx?.labelOf(c) ?? c.label ?? c.action}
            </DropdownMenuItem>
          ))}
        </ActionMenu>
      ) : null}
    </span>
  );
}

/** The view an action answered with, below the place that was clicked, until it is hidden again. */
export function InlineSlot(props: { readonly places: readonly string[]; readonly colSpan?: number | undefined }): ReactElement | null {
  const ctx = usePluginViewActions();
  const { t } = useI18n();
  const inline = ctx?.inline ?? null;
  if (ctx === null || inline === null || !props.places.includes(inline.place)) return null;
  const body = (
    <div {...part('well')} className="space-y-2 rounded-md bg-muted/50 p-3" data-testid="plugin-inline-answer">
      <div className="flex items-center justify-between gap-2">
        <p className="text-xs font-medium text-foreground">{inline.title}</p>
        <Button variant="ghost" size="xs" onClick={ctx.hideInline}>{t('pluginView.hide')}</Button>
      </div>
      {ctx.renderView(inline.view, `${inline.place}/answer`)}
    </div>
  );
  return props.colSpan === undefined ? body : <tr><td colSpan={props.colSpan} className="px-2 pb-2">{body}</td></tr>;
}

export interface DiffLine {
  readonly kind: SpecDiffLineKind;
  readonly text: string;
}

/** Above this many line pairs the diff keeps only the changed middle, unaligned. */
const MAX_DIFF_CELLS = 250_000;

/** `after` against `before`, line by line: kept, removed and added lines in order. */
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = before.split('\n');
  const b = after.split('\n');
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) { endA -= 1; endB -= 1; }
  const line = (kind: SpecDiffLineKind) => (text: string): DiffLine => ({ kind, text });
  const midA = a.slice(start, endA);
  const midB = b.slice(start, endB);
  const n = midA.length;
  const m = midB.length;
  const mid: DiffLine[] = [];
  if (n * m > MAX_DIFF_CELLS) {
    mid.push(...midA.map(line('removed')), ...midB.map(line('added')));
  } else {
    // Longest common subsequence, filled from the end.
    const w = m + 1;
    const lcs = new Uint32Array((n + 1) * w);
    const at = (i: number, j: number): number => lcs[i * w + j] ?? 0;
    for (let i = n - 1; i >= 0; i -= 1) {
      for (let j = m - 1; j >= 0; j -= 1) lcs[i * w + j] = midA[i] === midB[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
    }
    let i = 0;
    let j = 0;
    while (i < n || j < m) {
      if (i < n && j < m && midA[i] === midB[j]) { mid.push(line('context')(midA[i] ?? '')); i += 1; j += 1; }
      else if (j >= m || (i < n && at(i + 1, j) >= at(i, j + 1))) { mid.push(line('removed')(midA[i] ?? '')); i += 1; }
      else { mid.push(line('added')(midB[j] ?? '')); j += 1; }
    }
  }
  return [...a.slice(0, start).map(line('context')), ...mid, ...a.slice(endA).map(line('context'))];
}

const MARK: Readonly<Record<SpecDiffLineKind, string>> = { added: '+ ', removed: '- ', context: '  ' };

export function DiffLines(props: { readonly lines: readonly DiffLine[]; readonly testId?: string | undefined }): ReactElement {
  return (
    <pre {...part('code')} className="max-h-96 overflow-auto rounded-md bg-muted/50 p-2 font-mono text-xs" {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}>
      {props.lines.map((l, i) => <div key={i} className={cn('whitespace-pre-wrap', DIFF_LINE_CLASS[l.kind])}>{`${MARK[l.kind]}${l.text}`}</div>)}
    </pre>
  );
}
