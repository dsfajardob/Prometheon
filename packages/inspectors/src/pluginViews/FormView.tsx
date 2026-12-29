import { useEffect, useId, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { PLUGIN_FORM_MAX_LIST_ITEMS, PLUGIN_FORM_PATTERN_TIMEOUT_MS, pluginCharCount, pluginPatternFlags } from '@prometheon/contracts';
import type { PluginChoice, PluginChoiceRequest, PluginFormField, PluginViewData, Value } from '@prometheon/contracts';
import {
  Button, FieldDescription, FieldErrorText, FieldLabel, Input, Select, SelectItem, Textarea, ToggleGroup, ToggleGroupItem, cn, part, useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { CallButton, DiffLines, InlineSlot, lineDiff, usePluginViewActions } from './viewParts';
import type { PatternChecker, PatternResult } from './viewParts';

type FormData = Extract<PluginViewData, { kind: 'form' }>;
type Values = Readonly<Record<string, Value>>;
type Row = { readonly [key: string]: Value };

// ── The form's rules: pure, checked before anything is sent (docs/PLUGINS.md §8.3) ───────

const isRow = (v: Value | undefined): v is Row => typeof v === 'object' && v !== null && !Array.isArray(v);

function sameRecord(a: object, b: object): boolean {
  let aCount = 0;
  for (const key of Object.keys(a)) {
    const av: unknown = Reflect.get(a, key);
    if (av === undefined) continue;
    aCount += 1;
    if (!Object.hasOwn(b, key)) return false;
    if (!sameStructural(av, Reflect.get(b, key))) return false;
  }
  let bCount = 0;
  for (const key of Object.keys(b)) {
    if (Reflect.get(b, key) !== undefined) bCount += 1;
  }
  return aCount === bCount;
}

/** Deep structural equality matching JSON semantics without `JSON.stringify` allocations. */
function sameStructural(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== typeof b || a === null || b === null || typeof a !== 'object' || typeof b !== 'object') {
    return false;
  }
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!sameStructural(a[i], b[i])) return false;
    }
    return true;
  }
  if (Array.isArray(b)) return false;
  return sameRecord(a, b);
}

const sameJson = (a: Value | undefined, b: Value): boolean => sameStructural(a ?? null, b);

interface FormSeed {
  readonly fields: readonly PluginFormField[];
  readonly values: Values | null;
}

function sameFormSeed(a: FormSeed, b: FormSeed): boolean {
  return (
    (a.fields === b.fields || sameStructural(a.fields, b.fields)) &&
    (a.values === b.values || sameStructural(a.values, b.values))
  );
}
/**
 * A field's value by its key, own keys only: a field keyed `constructor` or `toString` starts
 * empty, not with `Object.prototype`'s function.
 */
const own = (values: Values, key: string): Value | undefined => (Object.hasOwn(values, key) ? values[key] : undefined);

/**
 * A field shows, and sends its value, only while the field it names holds one of the values
 * given and that field shows too. A loop of conditions shows none of its fields.
 */
export function pluginFieldVisible(field: PluginFormField, fields: readonly PluginFormField[], values: Values, seen: ReadonlySet<string> = new Set()): boolean {
  const when = field.visible_when;
  if (when == null) return true;
  if (seen.has(field.key) || !when.is_one_of.some((v) => sameJson(own(values, when.key), v))) return false;
  const controller = fields.find((f) => f.key === when.key);
  return controller === undefined || pluginFieldVisible(controller, fields, values, new Set([...seen, field.key]));
}

function emptyValue(field: PluginFormField): Value {
  const kind = field.field;
  switch (kind.type) {
    case 'text':
    case 'select': return '';
    case 'boolean': return false;
    case 'multi_select':
    case 'list': return [];
    case 'number':
    case 'agent':
    case 'definition_setting':
    case 'invocation': return null;
    default: return kind satisfies never;
  }
}

function startValue(field: PluginFormField, given: Value | undefined): Value {
  const start = given ?? field.default_value ?? null;
  if (field.field.type !== 'list') return start ?? emptyValue(field);
  const sub = field.field.fields;
  return (Array.isArray(start) ? start : []).slice(0, PLUGIN_FORM_MAX_LIST_ITEMS).map((row) => startRow(sub, isRow(row) ? row : {}));
}

// `Object.fromEntries` makes every key an own property, a `__proto__` key included.
function startRow(fields: readonly PluginFormField[], given: Values): Row {
  return Object.fromEntries(fields.map((f) => [f.key, startValue(f, own(given, f.key))]));
}

/** What a form holds when it opens: its `values`, else each field's default, else empty. */
export function pluginFormStart(view: FormData): Record<string, Value> {
  return startRow(view.fields, view.values ?? {});
}

/** One rule a value breaks: the host's words, or the plugin's `pattern_message`. */
export type FormProblem = { readonly key: MessageKey; readonly params?: MessageParams } | { readonly text: string };

/** A `pattern` still to check, off the screen's thread. */
export interface PatternTask {
  readonly path: string;
  readonly pattern: string;
  readonly flags: string;
  readonly value: string;
  readonly message: string | null;
}

/**
 * Every rule of the fields shown, but `pattern`, by field path (`key`, or `list[2].key` in a
 * list row); and the pattern checks still to run. A hidden field is neither checked nor sent.
 */
export function checkPluginForm(fields: readonly PluginFormField[], values: Values, prefix = ''): { readonly problems: Map<string, FormProblem>; readonly patterns: PatternTask[] } {
  const problems = new Map<string, FormProblem>();
  const patterns: PatternTask[] = [];
  const items = (path: string, n: number, min: number | null | undefined, max: number | null | undefined): void => {
    if (min != null && n < min) problems.set(path, { key: 'pluginView.form.minItems', params: { n: min } });
    else if (max != null && n > max) problems.set(path, { key: 'pluginView.form.maxItems', params: { n: max } });
  };
  for (const field of fields) {
    if (!pluginFieldVisible(field, fields, values)) continue;
    const path = `${prefix}${field.key}`;
    const v = own(values, field.key) ?? null;
    const kind = field.field;
    const empty = v === null || v === '' || (Array.isArray(v) && v.length === 0);
    if (empty && field.required) {
      problems.set(path, { key: 'pluginView.form.required' });
      continue;
    }
    if (empty && kind.type !== 'list' && kind.type !== 'multi_select') continue;
    switch (kind.type) {
      case 'text': {
        const length = typeof v === 'string' ? pluginCharCount(v) : -1;
        const flags = kind.pattern == null ? null : pluginPatternFlags(kind.pattern);
        if (typeof v !== 'string') problems.set(path, { key: 'pluginView.form.required' });
        else if (kind.min_length != null && length < kind.min_length) problems.set(path, { key: 'pluginView.form.minLength', params: { n: kind.min_length } });
        else if (kind.max_length != null && length > kind.max_length) problems.set(path, { key: 'pluginView.form.maxLength', params: { n: kind.max_length } });
        else if (kind.pattern != null && flags === null) problems.set(path, { key: 'pluginView.form.patternCut' });
        else if (kind.pattern != null && flags !== null) patterns.push({ path, pattern: kind.pattern, flags, value: v, message: kind.pattern_message ?? null });
        break;
      }
      case 'number':
        if (typeof v !== 'number' || !Number.isFinite(v)) problems.set(path, { key: 'pluginView.form.notNumber' });
        else if (kind.integer === true && !Number.isInteger(v)) problems.set(path, { key: 'pluginView.form.wholeNumber' });
        else if (kind.min != null && v < kind.min) problems.set(path, { key: 'pluginView.form.atLeast', params: { n: kind.min } });
        else if (kind.max != null && v > kind.max) problems.set(path, { key: 'pluginView.form.atMost', params: { n: kind.max } });
        break;
      case 'boolean':
        if (typeof v !== 'boolean') problems.set(path, { key: 'pluginView.form.chooseOne' });
        break;
      case 'select':
        if (!kind.options.some((o) => o.value === v)) problems.set(path, { key: 'pluginView.form.chooseOne' });
        break;
      case 'multi_select': {
        const picked = Array.isArray(v) ? v : [];
        if (picked.some((x) => !kind.options.some((o) => o.value === x))) problems.set(path, { key: 'pluginView.form.chooseOne' });
        else items(path, picked.length, kind.min_items, kind.max_items);
        break;
      }
      case 'agent':
      case 'invocation':
        if (typeof v !== 'string') problems.set(path, { key: 'pluginView.form.chooseOne' });
        break;
      case 'definition_setting':
        if (!isRow(v)) problems.set(path, { key: 'pluginView.form.chooseOne' });
        break;
      case 'list': {
        const rows = Array.isArray(v) ? v : [];
        items(path, rows.length, kind.min_items, Math.min(kind.max_items ?? PLUGIN_FORM_MAX_LIST_ITEMS, PLUGIN_FORM_MAX_LIST_ITEMS));
        rows.forEach((row, i) => {
          const inner = checkPluginForm(kind.fields, isRow(row) ? row : {}, `${path}[${String(i)}].`);
          for (const [at, problem] of inner.problems) problems.set(at, problem);
          patterns.push(...inner.patterns);
        });
        break;
      }
    }
  }
  return { problems, patterns };
}

/** The values a form sends: the fields shown only, and in each list row likewise. */
export function pluginFormValues(fields: readonly PluginFormField[], values: Values): Record<string, Value> {
  return Object.fromEntries(fields.flatMap((field): [string, Value][] => {
    if (!pluginFieldVisible(field, fields, values)) return [];
    const v = own(values, field.key) ?? null;
    const sub = field.field.type === 'list' ? field.field.fields : null;
    return [[field.key, sub !== null && Array.isArray(v) ? v.map((row) => pluginFormValues(sub, isRow(row) ? row : {})) : v]];
  }));
}

// ── The pattern checker: a worker, cut after 50 ms ───────────────────────────────────────

/** The part of a `Worker` the checker uses. */
export interface PatternWorker {
  postMessage(message: unknown): void;
  terminate(): void;
  addEventListener(type: 'message' | 'error', listener: (event: Event) => void): void;
  removeEventListener(type: 'message' | 'error', listener: (event: Event) => void): void;
}

/**
 * Checks patterns one at a time in a worker. A check that has not answered after `timeoutMs`
 * ends the worker (a backtracking pattern cannot be stopped any other way) and counts as cut;
 * the next check starts a new one. A worker that cannot start cuts every check.
 */
export function createPatternChecker(spawn: () => PatternWorker, timeoutMs: number = PLUGIN_FORM_PATTERN_TIMEOUT_MS): PatternChecker {
  let worker: PatternWorker | null = null;
  let queue: Promise<unknown> = Promise.resolve();
  let seq = 0;
  const one = (pattern: string, flags: string, value: string): Promise<PatternResult> => new Promise((resolve) => {
    let w: PatternWorker;
    try {
      w = worker ?? spawn();
    } catch {
      resolve('cut');
      return;
    }
    worker = w;
    seq += 1;
    const id = seq;
    const done = (result: PatternResult): void => {
      clearTimeout(timer);
      w.removeEventListener('message', onMessage);
      w.removeEventListener('error', cut);
      resolve(result);
    };
    function cut(): void {
      w.terminate();
      if (worker === w) worker = null;
      done('cut');
    }
    function onMessage(event: Event): void {
      const answer = 'data' in event ? event.data : null;
      if (typeof answer !== 'object' || answer === null || !('id' in answer) || answer.id !== id) return;
      const matched = 'matched' in answer ? answer.matched : null;
      done(matched === true ? 'match' : matched === false ? 'no_match' : 'cut');
    }
    const timer = setTimeout(cut, timeoutMs);
    w.addEventListener('message', onMessage);
    w.addEventListener('error', cut);
    w.postMessage({ id, pattern, flags, value });
  });
  return (pattern, flags, value) => {
    const next = queue.then(() => one(pattern, flags, value));
    queue = next;
    return next;
  };
}

let shared: PatternChecker | null = null;

/** The app's one pattern worker, started at the first check. */
export function defaultPatternChecker(): PatternChecker {
  shared ??= createPatternChecker(() => new Worker(new URL('./patternCheck.worker.ts', import.meta.url), { type: 'module' }));
  return shared;
}

// ── Drawing ───────────────────────────────────────────────────────────────────────────────

/** What a host picker offers; `null` while loading. */
function useChoices(kind: PluginChoiceRequest['kind'], option: boolean, agentId: string | null): readonly PluginChoice[] | null {
  const listChoices = usePluginViewActions()?.listChoices;
  const key = `${kind}|${String(option)}|${agentId ?? ''}`;
  const [read, setRead] = useState<{ readonly key: string; readonly choices: readonly PluginChoice[] } | null>(null);
  useEffect(() => {
    const request: PluginChoiceRequest = kind === 'agent' ? { kind, cliOnly: option } : kind === 'definition_setting' ? { kind, promptsOnly: option } : { kind, agentId };
    const at = `${kind}|${String(option)}|${agentId ?? ''}`;
    let live = true;
    (listChoices === undefined ? Promise.resolve([]) : listChoices(request)).then(
      (choices) => { if (live) setRead({ key: at, choices }); },
      () => { if (live) setRead({ key: at, choices: [] }); },
    );
    return (): void => { live = false; };
  }, [kind, option, agentId, listChoices]);
  return read?.key === key ? read.choices : null;
}

interface FieldProps {
  readonly field: PluginFormField;
  readonly path: string;
  readonly value: Value;
  readonly row: Values;
  readonly problems: ReadonlyMap<string, FormProblem>;
  readonly onChange: (key: string, value: Value) => void;
  readonly idPrefix: string;
  /** Shown and not editable, its own `read_only` or that of the list it is in; still sent. */
  readonly readOnly: boolean;
}

interface EncodedChoice {
  readonly key: string;
  readonly value: Value;
  readonly text: string;
}

function Picker(props: FieldProps & { readonly request: PluginChoiceRequest; readonly id: string; readonly invalid: boolean }): ReactElement {
  const { t } = useI18n();
  const { request } = props;
  const choices = useChoices(
    request.kind,
    request.kind === 'agent' ? request.cliOnly : request.kind === 'definition_setting' ? request.promptsOnly : false,
    request.kind === 'invocation' ? request.agentId : null,
  );
  const encoded = useMemo((): {
    readonly items: readonly EncodedChoice[];
    readonly byKey: ReadonlyMap<string, Value>;
  } => {
    if (choices === null || choices.length === 0) {
      return { items: [], byKey: new Map() };
    }
    const items: EncodedChoice[] = [];
    const byKey = new Map<string, Value>();
    for (const choice of choices) {
      const key = JSON.stringify(choice.value);
      items.push({
        key,
        value: choice.value,
        text: choice.detail != null ? `${choice.label} · ${choice.detail}` : choice.label,
      });
      if (!byKey.has(key)) {
        byKey.set(key, choice.value);
      }
    }
    return { items, byKey };
  }, [choices]);
  if (choices === null) return <p className="text-xs text-muted-foreground">{t('ui.common.loading')}</p>;
  if (encoded.items.length === 0) return <p className="text-xs text-muted-foreground" data-testid={`plugin-form-field-${props.path}`}>{t('pluginView.form.noChoices')}</p>;
  const chosen = encoded.items.find((item) => sameJson(props.value, item.value))?.key ?? '';
  return (
    <Select
      id={props.id} value={chosen} disabled={props.readOnly} ariaInvalid={props.invalid} testId={`plugin-form-field-${props.path}`} className="w-full"
      onValueChange={(next): void => {
        if (!props.readOnly) {
          props.onChange(props.field.key, encoded.byKey.get(next) ?? null);
        }
      }}
    >
      <SelectItem value="">{t('pluginView.form.choose')}</SelectItem>
      {encoded.items.map((item) => (
        <SelectItem key={item.key} value={item.key}>{item.text}</SelectItem>
      ))}
    </Select>
  );
}

function FieldControl(props: FieldProps): ReactElement {
  const { t } = useI18n();
  const { field, path, value, onChange } = props;
  const id = `${props.idPrefix}-${path}`;
  const problem = props.problems.get(path);
  const invalid = problem !== undefined;
  const { readOnly } = props;
  const testId = `plugin-form-field-${path}`;
  // A read-only field keeps its value whatever event reaches it.
  const set = (next: Value): void => { if (!readOnly) onChange(field.key, next); };
  // A number keeps the text being typed; what it sends is the number, or null when left empty.
  const [draft, setDraft] = useState<string | null>(null);
  const kind = field.field;
  let control: ReactElement;
  switch (kind.type) {
    case 'text': {
      const text = typeof value === 'string' ? value : '';
      const common = {
        id, value: text, readOnly, ariaInvalid: invalid, testId, placeholder: field.placeholder ?? undefined,
        className: cn(kind.mono === true && 'font-mono'),
      };
      control = kind.multiline === true
        ? <Textarea {...common} rows={Math.min(Math.max(kind.rows ?? 4, 1), 24)} onChange={(e): void => { set(e.currentTarget.value); }} />
        : <Input {...common} onChange={(e): void => { set(e.currentTarget.value); }} />;
      if (kind.compare_to != null) {
        const changed = lineDiff(kind.compare_to, text).filter((l) => l.kind !== 'context');
        control = (
          <div className="space-y-1">
            {control}
            <p className="text-xs text-muted-foreground">{t('pluginView.form.changes')}</p>
            {changed.length > 0 ? <DiffLines lines={changed} testId={`${testId}-changes`} /> : <p className="text-xs text-muted-foreground">{t('pluginView.unchanged')}</p>}
          </div>
        );
      }
      break;
    }
    case 'number':
      control = (
        <Input
          id={id} type="number" readOnly={readOnly} ariaInvalid={invalid} testId={testId} className="tabular-nums" placeholder={field.placeholder ?? undefined}
          min={kind.min ?? undefined} max={kind.max ?? undefined} step={kind.step ?? (kind.integer === true ? 1 : undefined)}
          value={draft ?? (typeof value === 'number' ? value : '')}
          onChange={(e): void => {
            const raw = e.currentTarget.value;
            setDraft(raw);
            const parsed = Number(raw);
            set(raw.trim() === '' ? null : Number.isFinite(parsed) ? parsed : raw);
          }}
          onBlur={(): void => { setDraft(null); }}
        />
      );
      break;
    case 'boolean':
      control = (
        <input
          {...part('switch', { state: { checked: value === true, disabled: readOnly } })}
          id={id} type="checkbox" role="switch" aria-checked={value === true} checked={value === true} disabled={readOnly} data-testid={testId}
          className="size-4 accent-primary" onChange={(e): void => { set(e.currentTarget.checked); }}
        />
      );
      break;
    case 'select':
      control = kind.segmented === true ? (
        <ToggleGroup value={typeof value === 'string' ? value : ''} ariaLabel={field.label} testId={testId} onValueChange={(next): void => { if (!readOnly) set(next); }}>
          {kind.options.map((o) => <ToggleGroupItem key={o.value} value={o.value} disabled={readOnly} title={o.description ?? undefined}>{o.label}</ToggleGroupItem>)}
        </ToggleGroup>
      ) : (
        <Select id={id} value={typeof value === 'string' ? value : ''} disabled={readOnly} ariaInvalid={invalid} testId={testId} className="w-full" onValueChange={set}>
          <SelectItem value="">{t('pluginView.form.choose')}</SelectItem>
          {kind.options.map((o) => <SelectItem key={o.value} value={o.value}>{o.label}</SelectItem>)}
        </Select>
      );
      break;
    case 'multi_select': {
      const picked = Array.isArray(value) ? value : [];
      control = (
        <div className="space-y-1" role="group" aria-labelledby={`${id}-label`} data-testid={testId}>
          {kind.options.map((o) => (
            <label key={o.value} className="flex items-start gap-2 text-xs text-foreground">
              <input
                {...part('checkbox', { state: { checked: picked.includes(o.value), disabled: readOnly } })}
                type="checkbox" checked={picked.includes(o.value)} disabled={readOnly} className="mt-0.5 size-4 accent-primary"
                onChange={(e): void => { set(e.currentTarget.checked ? [...picked, o.value] : picked.filter((x) => x !== o.value)); }}
              />
              <span>
                {o.label}
                {o.description != null ? <span className="block text-muted-foreground">{o.description}</span> : null}
              </span>
            </label>
          ))}
        </div>
      );
      break;
    }
    case 'agent':
      control = <Picker {...props} id={id} invalid={invalid} request={{ kind: 'agent', cliOnly: kind.cli_only === true }} />;
      break;
    case 'definition_setting':
      control = <Picker {...props} id={id} invalid={invalid} request={{ kind: 'definition_setting', promptsOnly: kind.prompts_only === true }} />;
      break;
    case 'invocation': {
      const agent = kind.agent_key == null ? null : own(props.row, kind.agent_key);
      control = <Picker {...props} id={id} invalid={invalid} request={{ kind: 'invocation', agentId: typeof agent === 'string' ? agent : null }} />;
      break;
    }
    case 'list':
      control = <ListControl {...props} />;
      break;
    default:
      control = kind satisfies never;
  }
  const words = problem === undefined ? null : 'text' in problem ? problem.text : t(problem.key, problem.params);
  return (
    <div className="space-y-1" data-testid={`plugin-form-row-${path}`}>
      {kind.type === 'list' ? null : (
        <span id={`${id}-label`}>
          <FieldLabel htmlFor={id} required={field.required === true}>{field.label}</FieldLabel>
        </span>
      )}
      {control}
      {field.help != null ? <FieldDescription>{field.help}</FieldDescription> : null}
      <FieldErrorText message={words} testId={`plugin-form-error-${path}`} />
    </div>
  );
}

function ListControl(props: FieldProps): ReactElement | null {
  const { t } = useI18n();
  const { field, path, value, onChange, readOnly } = props;
  if (field.field.type !== 'list') return null;
  const { fields, add_label: addLabel } = field.field;
  const max = Math.min(field.field.max_items ?? PLUGIN_FORM_MAX_LIST_ITEMS, PLUGIN_FORM_MAX_LIST_ITEMS);
  const rows = (Array.isArray(value) ? value : []).map((r) => (isRow(r) ? r : {}));
  const setRows = (next: readonly Row[]): void => { if (!readOnly) onChange(field.key, [...next]); };
  return (
    <fieldset className="space-y-2">
      <legend className="text-xs font-medium text-foreground">
        {field.label}
        {field.required === true ? <span aria-hidden="true" className="ml-1 text-destructive">*</span> : null}
      </legend>
      {rows.map((row, i) => (
        <div {...part('well')} key={i} className="space-y-2 rounded-md bg-muted/50 p-3" data-testid={`plugin-form-item-${path}-${String(i)}`}>
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs text-muted-foreground tabular-nums">{t('pluginView.form.row', { n: i + 1 })}</span>
            <Button variant="ghost" size="xs" disabled={readOnly} testId={`plugin-form-remove-${path}-${String(i)}`} onClick={(): void => { setRows(rows.filter((_, j) => j !== i)); }}>
              {t('pluginView.form.removeRow')}
            </Button>
          </div>
          <FieldList
            fields={fields} values={row} prefix={`${path}[${String(i)}].`} problems={props.problems} idPrefix={props.idPrefix} readOnly={readOnly}
            onChange={(key, next): void => { setRows(rows.map((r, j) => (j === i ? { ...r, [key]: next } : r))); }}
          />
        </div>
      ))}
      <Button
        variant="secondary" size="xs" disabled={readOnly || rows.length >= max} testId={`plugin-form-add-${path}`}
        onClick={(): void => { setRows([...rows, startRow(fields, {})]); }}
      >
        {addLabel ?? t('pluginView.form.addRow')}
      </Button>
    </fieldset>
  );
}

function FieldList(props: {
  readonly fields: readonly PluginFormField[];
  readonly values: Values;
  readonly prefix: string;
  readonly problems: ReadonlyMap<string, FormProblem>;
  readonly idPrefix: string;
  readonly onChange: (key: string, value: Value) => void;
  /** The list these fields are a row of is read-only. */
  readonly readOnly?: boolean | undefined;
}): ReactElement {
  return (
    <div className="space-y-3">
      {props.fields.filter((f) => pluginFieldVisible(f, props.fields, props.values)).map((f) => (
        <FieldControl
          key={f.key} field={f} path={`${props.prefix}${f.key}`} value={own(props.values, f.key) ?? null} row={props.values}
          problems={props.problems} idPrefix={props.idPrefix} onChange={props.onChange} readOnly={props.readOnly === true || f.read_only === true}
        />
      ))}
    </div>
  );
}

/**
 * A declared form: every field type, `visible_when`, list fields. Its values are checked before
 * they are sent, `pattern` in the worker, then laid over `submit.arguments` and sent to
 * `submit.action`. The plugin's tool checks them again: they are the plugin's data.
 */
export function FormView(props: { readonly data: FormData; readonly place: string }): ReactElement {
  const { data, place } = props;
  const ctx = usePluginViewActions();
  const { t } = useI18n();
  const idPrefix = useId();
  const seed = useMemo<FormSeed>(
    () => ({ fields: data.fields, values: data.values ?? null }),
    [data.fields, data.values],
  );
  const [state, setState] = useState(() => ({ seed, values: pluginFormStart(data) }));
  const [problems, setProblems] = useState<ReadonlyMap<string, FormProblem>>(() => new Map());
  const [checked, setChecked] = useState(false);
  const [checking, setChecking] = useState(false);
  // New data from the plugin (another form, or the same one with other values) starts the form again.
  if (state.seed !== seed) {
    if (sameFormSeed(state.seed, seed)) {
      setState((prev) => ({ ...prev, seed }));
    } else {
      setState({ seed, values: pluginFormStart(data) });
      setProblems(new Map());
      setChecked(false);
    }
  }
  const values = state.values;
  const change = (key: string, next: Value): void => {
    const updated = { ...values, [key]: next };
    setState({ seed, values: updated });
    // Once a send was tried, the rules that need no worker follow the typing.
    if (checked) setProblems(checkPluginForm(data.fields, updated).problems);
  };
  const submit = async (): Promise<void> => {
    if (ctx === null || checking) return;
    setChecked(true);
    setChecking(true);
    const { problems: found, patterns } = checkPluginForm(data.fields, values);
    const results = await Promise.all(patterns.map(async (task) => ({ task, result: await ctx.checkPattern(task.pattern, task.flags, task.value) })));
    for (const { task, result } of results) {
      if (result === 'cut') found.set(task.path, { key: 'pluginView.form.patternCut' });
      else if (result === 'no_match') found.set(task.path, task.message !== null ? { text: task.message } : { key: 'pluginView.form.pattern' });
    }
    setProblems(found);
    if (found.size === 0) {
      await ctx.run({ action: data.submit.action, label: data.submit.label ?? null, arguments: data.submit.arguments ?? null, confirm: data.submit.confirm ?? null }, place, pluginFormValues(data.fields, values));
    }
    setChecking(false);
  };
  return (
    <form
      className="space-y-4" data-testid="plugin-view-form" noValidate
      onSubmit={(e): void => { e.preventDefault(); void submit(); }}
    >
      {data.description != null ? <p className="text-sm text-muted-foreground">{data.description}</p> : null}
      <FieldList fields={data.fields} values={values} prefix="" problems={problems} idPrefix={idPrefix} onChange={change} />
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" variant="primary" size="sm" disabled={ctx === null || ctx.busy || checking} testId="plugin-form-submit">
          {checking ? t('pluginView.form.checking') : data.submit.label ?? t('pluginView.form.send')}
        </Button>
        {(data.secondary ?? []).map((call, i) => <CallButton key={i} call={call} place={place} variant="ghost" />)}
      </div>
      <InlineSlot places={[place]} />
    </form>
  );
}
