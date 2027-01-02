import { useState } from 'react';
import type { ComponentType, ReactElement, ReactNode } from 'react';
import type { FlowValue, OutputRendererProps, Value } from '@prometheon/contracts';
import { Badge, Button, ScrollArea, formatCurrency, formatNumber as formatLocaleNumber, part, translate, useI18n } from '@prometheon/ui';
import type { Locale, UseI18nResult } from '@prometheon/ui';
import { formatBytes } from '../AssetAndDiffPanel';
import { JsonBlock, OutputFrame } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

function isJsonObject(value: Value): value is { [key in string]: Value } {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** What a value is, as `output.type.<word>`. */
function inferType(value: Value): 'null' | 'boolean' | 'number' | 'text' | 'list' | 'object' {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return 'boolean';
  if (typeof value === 'number') return 'number';
  if (typeof value === 'string') return 'text';
  return Array.isArray(value) ? 'list' : 'object';
}

/** The language the values are written in, and its words. */
type Words = Pick<UseI18nResult, 'locale' | 't'>;

const DATE_KEY = /(_at|_utc_ms|_unix_ms|_date|^date|^timestamp)$/i;
const ISO_DATE = /^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?$/;
const SAFE_URL = /^(https?:\/\/|mailto:)\S+$/i;
const FOLD_AT = 240;
const MAX_DEPTH = 3;

function formatDuration(ms: number, locale: Locale): string {
  if (Math.abs(ms) < 1000) return translate(locale, 'dataOutput.ms', { n: formatLocaleNumber(Math.round(ms), locale) });
  if (Math.abs(ms) < 60_000) {
    return translate(locale, 'dataOutput.s', { n: formatLocaleNumber(ms / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) });
  }
  const minutes = Math.floor(ms / 60_000);
  return translate(locale, 'dataOutput.minS', { min: formatLocaleNumber(minutes, locale), s: Math.round((ms % 60_000) / 1000) });
}

/** Below this a date number is in seconds (what `date +%s` gives), from it on in milliseconds. */
const MILLISECONDS_FROM = 1e11;

/** A number read with the unit its key's suffix states (`_ms`, `_bytes`, `_usd`, ...); a plain number otherwise. */
export function formatNumber(key: string, value: number, words: Words): string {
  const { locale, t } = words;
  if (DATE_KEY.test(key)) return formatDate(Math.abs(value) >= MILLISECONDS_FROM ? value : value * 1000, locale);
  if (/_ms$/i.test(key)) return formatDuration(value, locale);
  if (/_bytes$/i.test(key)) return formatBytes(value);
  if (/_usd$/i.test(key)) return formatCurrency(value, locale);
  if (/_(pct|percent)$/i.test(key)) return `${formatLocaleNumber(value, locale)}%`;
  if (/_tokens$/i.test(key)) return t('output.tokens', { n: formatLocaleNumber(value, locale) });
  if (/_(s|secs|seconds)$/i.test(key)) return `${formatLocaleNumber(value, locale)} s`;
  return formatLocaleNumber(value, locale);
}

/** A date in words in `locale`, e.g. "December 26, 2026 at 3:04 PM". */
export function formatDate(value: number | string, locale: Locale): string {
  const dateOnly = typeof value === 'string' && value.length === 10;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return String(value);
  return new Intl.DateTimeFormat(locale, dateOnly
    ? { dateStyle: 'long', timeZone: 'UTC' }
    : { dateStyle: 'long', timeStyle: 'short' }).format(date);
}

function formatText(key: string, text: string, words: Words): ReactNode {
  if (SAFE_URL.test(text)) {
    return (
      <a {...part('link')} href={text} target="_blank" rel="noreferrer noopener" className="break-all text-primary underline decoration-primary/40 underline-offset-2">
        {text}
      </a>
    );
  }
  if (ISO_DATE.test(text) || (DATE_KEY.test(key) && !Number.isNaN(Date.parse(text)))) {
    return <time dateTime={text} className="tabular-nums">{formatDate(text, words.locale)}</time>;
  }
  if (text.length > FOLD_AT || text.split('\n').length > 4) {
    return (
      <details data-testid="data-output-folded">
        <summary {...part('row')} className="cursor-pointer text-muted-foreground">{words.t('output.folded', { start: text.slice(0, 80).split('\n')[0] ?? '', n: formatLocaleNumber(text.length, words.locale) })}</summary>
        <p className="mt-1 whitespace-pre-wrap break-words">{text}</p>
      </details>
    );
  }
  return <span className="break-words">{text}</span>;
}

function formatList(key: string, items: readonly Value[], depth: number, words: Words): ReactNode {
  if (items.length === 0) return <span className="text-muted-foreground">{words.t('output.emptyList')}</span>;
  const rows = items.filter(isJsonObject);
  if (rows.length === items.length) {
    const columns = [...new Set(rows.flatMap((row) => Object.keys(row)))];
    return (
      <table data-testid="data-output-list-table" className="w-full border-collapse text-left">
        <thead className="text-muted-foreground">
          <tr>{columns.map((column) => <th key={column} scope="col" className="px-1.5 py-1 font-medium">{column}</th>)}</tr>
        </thead>
        <tbody className="divide-y divide-border">
          {rows.map((row, index) => (
            <tr key={String(index)}>
              {columns.map((column) => <td key={column} className="px-1.5 py-1 align-top">{formatValue(column, row[column] ?? null, depth + 1, words)}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
    );
  }
  return (
    <ul className="list-disc space-y-0.5 pl-4">
      {items.map((item, index) => <li key={String(index)}>{formatValue(key, item, depth + 1, words)}</li>)}
    </ul>
  );
}

/** One value laid out by its type: units, dates in words, lists, tables, folded text, safe links. */
function formatValue(key: string, value: Value, depth: number, words: Words): ReactNode {
  if (value === null) return <span className="text-muted-foreground">{words.t('output.none')}</span>;
  if (typeof value === 'boolean') return words.t(value ? 'output.yes' : 'output.no');
  if (typeof value === 'number') return <span className="tabular-nums">{formatNumber(key, value, words)}</span>;
  if (typeof value === 'string') return formatText(key, value, words);
  if (depth >= MAX_DEPTH) return <code className="break-all">{JSON.stringify(value)}</code>;
  if (Array.isArray(value)) return formatList(key, value, depth, words);
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
      {Object.entries(value).map(([entryKey, entry]) => (
        <div key={entryKey} className="contents">
          <dt className="font-mono text-muted-foreground">{entryKey}</dt>
          <dd>{formatValue(entryKey, entry, depth + 1, words)}</dd>
        </div>
      ))}
    </dl>
  );
}

function renderJsonView(json: Value, words: Words): ReactElement {
  const { t } = words;
  if (!isJsonObject(json)) return <div className="text-xs text-foreground">{formatValue('', json, 0, words)}</div>;
  const entries = Object.entries(json);
  if (entries.length === 0) return <p className="text-xs text-muted-foreground">{t('output.emptyObject')}</p>;
  return (
    <ScrollArea className="max-h-96 rounded-md border border-border">
      <table data-testid="data-output-table" className="w-full border-collapse text-left text-xs">
        <thead>
          <tr {...part('table-row')} className="border-b border-border bg-muted/40 text-muted-foreground">
            <th scope="col" className="px-2.5 py-1.5 font-medium">{t('output.col.key')}</th>
            <th scope="col" className="px-2.5 py-1.5 font-medium">{t('output.col.type')}</th>
            <th scope="col" className="px-2.5 py-1.5 font-medium">{t('output.col.value')}</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-border">
          {entries.map(([key, entryValue]) => (
            <tr key={key} data-testid={`data-output-row-${key}`}>
              <td className="px-2.5 py-1.5 align-top font-mono font-medium text-foreground">{key}</td>
              <td className="px-2.5 py-1.5 align-top"><Badge variant="outline">{t(`output.type.${inferType(entryValue)}`)}</Badge></td>
              <td className="px-2.5 py-1.5 align-top text-foreground">{formatValue(key, entryValue, 1, words)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </ScrollArea>
  );
}

function JsonDataBody({ json }: { readonly json: Value }): ReactElement {
  const [asJson, setAsJson] = useState(false);
  const [copied, setCopied] = useState(false);
  const words = useI18n();
  const { t } = words;
  const copy = (): void => {
    void navigator.clipboard.writeText(JSON.stringify(json, null, 2)).then(() => { setCopied(true); }, () => { setCopied(false); });
  };
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex justify-end gap-1">
        <Button variant="ghost" size="xs" ariaPressed={asJson} testId="data-output-as-json" onClick={(): void => { setAsJson(!asJson); }}>{t('output.asJson')}</Button>
        <Button variant="ghost" size="xs" testId="data-output-copy" onClick={copy}>{t(copied ? 'output.copied' : 'output.copy')}</Button>
      </div>
      {asJson ? <JsonBlock value={json} /> : renderJsonView(json, words)}
    </div>
  );
}

function renderDataBody(value: Exclude<FlowValue, 'Skip'>, apiBaseUrl: string): ReactElement {
  if ('Text' in value || 'Asset' in value || 'Workspace' in value) return renderPlainValue(value, apiBaseUrl);
  if ('Json' in value) return <JsonDataBody json={value.Json} />;
  return value satisfies never;
}

export const DataOutputRenderer: ComponentType<OutputRendererProps> = ({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement => (
  <OutputFrame value={value} check={check} testId="output-renderer-data">
    {value !== null && value !== 'Skip' ? renderDataBody(value, apiBaseUrl) : null}
  </OutputFrame>
);

export default DataOutputRenderer;
