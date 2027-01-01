import type { ReactElement } from 'react';
import { readCodeLine } from '@prometheon/contracts';
import type { LogStream, Value } from '@prometheon/contracts';
import { cn, part, useI18n } from '@prometheon/ui';

/** One printed line of a program. */
export interface CodeRunLine {
  readonly stream: LogStream;
  readonly text: string;
}

export interface CodeRunOutputProps {
  /** What it printed, oldest first, masked. */
  readonly lines: readonly CodeRunLine[];
  /** The value read from what it printed; `null` before it ends or when nothing was read. */
  readonly result: Value | null;
  /** Why it failed, in plain words (a missing or wrong field is named). */
  readonly error: string | null;
  /** The field names its output declares: a `key: value` line of one of them gives a value. */
  readonly declared: readonly string[];
  readonly testId: string;
}

const isRecordValue = (value: Value): value is { [key in string]: Value } => typeof value === 'object' && value !== null && !Array.isArray(value);

const shown = (value: Value): string => (typeof value === 'string' ? value : JSON.stringify(value));

/**
 * What a Code node's program printed and what was read from it: its lines (a line that gives
 * values reads bolder than a log line; weight, not colour), then the values as key and value, then
 * why it failed. Each part shows only when it has something.
 */
export function CodeRunOutput(props: CodeRunOutputProps): ReactElement | null {
  const { lines, result, error, declared, testId } = props;
  const { t } = useI18n();
  const entries = result !== null && isRecordValue(result) ? Object.entries(result) : [];
  const plain = result !== null && !isRecordValue(result) ? shown(result) : null;
  if (lines.length === 0 && result === null && (error === null || error.trim().length === 0)) return null;
  return (
    <div data-testid={testId} className="space-y-2 text-2xs">
      {lines.length > 0 ? (
        <div {...part('well')} data-testid={`${testId}-lines`} aria-label={t('codeRun.printed')} className="max-h-48 overflow-auto rounded-md bg-muted/60 px-2.5 py-2 font-mono leading-5 text-foreground">
          {lines.map((line, index) => {
            const givesValues = line.stream === 'Stdout' && readCodeLine(line.text, declared) !== null;
            return (
              <div
                // Lines keep their order; an index is their identity.
                key={String(index)}
                data-line-kind={givesValues ? 'value' : 'log'}
                className={cn('whitespace-pre-wrap break-words', givesValues ? 'font-semibold' : 'font-normal')}
              >
                {line.text.length > 0 ? line.text : '\u00a0'}
              </div>
            );
          })}
        </div>
      ) : null}
      {entries.length > 0 ? (
        <dl data-testid={`${testId}-result`} aria-label={t('codeRun.values')} className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-3 gap-y-0.5 font-mono tabular-nums">
          {entries.map(([key, value]) => (
            <div key={key} data-testid={`${testId}-value-${key}`} className="contents">
              <dt className="truncate text-muted-foreground">{key}</dt>
              <dd title={shown(value)} className="truncate text-foreground">{shown(value)}</dd>
            </div>
          ))}
        </dl>
      ) : plain !== null ? (
        <p data-testid={`${testId}-result`} className="truncate font-mono text-foreground">{plain}</p>
      ) : null}
      {error !== null && error.trim().length > 0 ? (
        <p role="alert" data-testid={`${testId}-error`} className="text-status-error">{error}</p>
      ) : null}
    </div>
  );
}
