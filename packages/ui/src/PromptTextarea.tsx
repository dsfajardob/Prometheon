import { useLayoutEffect, useRef } from 'react';
import type { ChangeEvent, MouseEvent, ReactElement } from 'react';
import { cn } from './classNames';
import { FieldErrorText } from './FieldErrorText';
import { formatNumber, useI18n } from './i18n';
import { part } from './theming/part';

export interface PromptTextareaProps {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly placeholder?: string | undefined;
  readonly rows?: number | undefined;
  readonly disabled?: boolean | undefined;
  readonly error?: string | null | undefined;
  readonly hint?: string | undefined;
  readonly variables?: readonly string[] | undefined;
  readonly showMetrics?: boolean | undefined;
  readonly warnCharThreshold?: number | undefined;
  readonly warningMessage?: string | undefined;
  readonly className?: string | undefined;
  readonly required?: boolean | undefined;
  readonly name?: string | undefined;
  readonly testId?: string | undefined;
}

interface PendingSelection {
  readonly expectedValue: string;
  readonly cursor: number;
}

interface TextInsertionResult {
  readonly nextValue: string;
  readonly nextCursor: number;
}

interface KeyedVariable {
  readonly key: string;
  readonly token: string;
}

function insertAtSelection(
  currentValue: string,
  insertion: string,
  selectionStart: number,
  selectionEnd: number,
): TextInsertionResult {
  const start = Math.max(0, Math.min(selectionStart, currentValue.length));
  const end = Math.max(start, Math.min(selectionEnd, currentValue.length));
  const nextValue = `${currentValue.slice(0, start)}${insertion}${currentValue.slice(end)}`;
  return {
    nextValue,
    nextCursor: start + insertion.length,
  };
}

function buildKeyedVariables(
  variables: readonly string[],
): readonly KeyedVariable[] {
  const occurrences = new Map<string, number>();
  const keyed: KeyedVariable[] = [];

  for (const token of variables) {
    const count = occurrences.get(token) ?? 0;
    occurrences.set(token, count + 1);
    keyed.push({
      key: count === 0 ? token : `${token}#${String(count)}`,
      token,
    });
  }

  return keyed;
}

export function PromptTextarea(props: PromptTextareaProps): ReactElement {
  const { locale, t } = useI18n();
  const {
    id,
    label,
    value,
    onChange,
    placeholder,
    rows = 5,
    disabled = false,
    error,
    hint,
    variables,
    showMetrics = false,
    warnCharThreshold,
    warningMessage,
    className,
    required = false,
    name,
    testId,
  } = props;

  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const pendingSelectionRef = useRef<PendingSelection | null>(null);

  useLayoutEffect(() => {
    const pending = pendingSelectionRef.current;
    if (pending === null) {
      return;
    }
    pendingSelectionRef.current = null;
    const el = textareaRef.current;
    if (el !== null && value === pending.expectedValue) {
      el.focus();
      el.setSelectionRange(pending.cursor, pending.cursor);
    }
  }, [value]);

  const charCount = value.length;
  const estimatedTokens = Math.floor(charCount / 4);

  const trimmedError = error?.trim() ?? '';
  const hasError = trimmedError.length > 0;
  const trimmedHint = hint?.trim() ?? '';
  const hasHint = trimmedHint.length > 0;

  const showWarning =
    warnCharThreshold !== undefined && charCount > warnCharThreshold;
  const trimmedWarning = warningMessage?.trim() ?? '';
  const resolvedWarningMessage =
    trimmedWarning.length > 0
      ? trimmedWarning
      : t('ui.prompt.tooLong', { limit: formatNumber(warnCharThreshold ?? 0, locale), count: formatNumber(charCount, locale) });

  const errorId = `${id}-error`;
  const hintId = `${id}-hint`;
  const warningId = `${id}-warning`;

  const describedByParts: string[] = [];
  if (hasHint) {
    describedByParts.push(hintId);
  }
  if (showWarning) {
    describedByParts.push(warningId);
  }
  if (hasError) {
    describedByParts.push(errorId);
  }
  const describedBy =
    describedByParts.length > 0 ? describedByParts.join(' ') : undefined;

  const keyedVariables =
    variables !== undefined && variables.length > 0
      ? buildKeyedVariables(variables)
      : [];

  function handleChange(event: ChangeEvent<HTMLTextAreaElement>): void {
    onChange(event.currentTarget.value);
  }

  function handleChipMouseDown(event: MouseEvent<HTMLButtonElement>): void {
    event.preventDefault();
  }

  function handleInsertVariable(token: string): void {
    if (disabled) {
      return;
    }

    const el = textareaRef.current;
    const rawStart = el?.selectionStart ?? value.length;
    const rawEnd = el?.selectionEnd ?? rawStart;
    const { nextValue, nextCursor } = insertAtSelection(
      value,
      token,
      rawStart,
      rawEnd,
    );

    if (nextValue === value) {
      if (el !== null) {
        el.focus();
        el.setSelectionRange(nextCursor, nextCursor);
      }
      return;
    }

    pendingSelectionRef.current = {
      expectedValue: nextValue,
      cursor: nextCursor,
    };
    onChange(nextValue);

    if (el !== null) {
      el.focus();
    }
  }

  return (
    <div
      data-invalid={hasError ? 'true' : undefined}
      data-disabled={disabled ? 'true' : undefined}
      className={cn('flex flex-col gap-1', className)}
    >
      <div className="flex items-center justify-between gap-2">
        <label
          {...part('field-label', { state: { disabled, invalid: hasError } })}
          htmlFor={id}
          className="flex items-center gap-1 text-xs font-medium text-foreground"
        >
          <span>{label}</span>
          {required ? (
            <span aria-hidden="true" className="text-destructive">
              *
            </span>
          ) : null}
        </label>

        {showMetrics ? (
          <span
            data-testid={`${id}-metrics`}
            className="font-mono text-[11px] leading-4 tabular-nums text-muted-foreground"
          >
            {t('agentDialogs.prompts.metrics', { chars: charCount, tokens: estimatedTokens })}
          </span>
        ) : null}
      </div>

      <textarea
        {...part('field')}
        ref={textareaRef}
        id={id}
        value={value}
        onChange={handleChange}
        rows={rows}
        disabled={disabled}
        required={required}
        aria-invalid={hasError}
        {...(describedBy !== undefined
          ? { 'aria-describedby': describedBy }
          : {})}
        {...(placeholder !== undefined ? { placeholder } : {})}
        {...(name !== undefined ? { name } : {})}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className={cn(
          'w-full resize-y rounded-md border bg-field px-3 py-2 font-mono text-xs leading-relaxed text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:border-border disabled:bg-muted disabled:text-muted-foreground',
          hasError
            ? 'border-destructive focus:border-destructive focus:ring-destructive/25'
            : 'border-input hover:border-border-strong',
        )}
      />

      {keyedVariables.length > 0 ? (
        <div className="mt-1 flex flex-wrap items-center gap-1.5">
          <span className="text-[11px] text-muted-foreground">
            {t('agentDialogs.prompts.insert')}
          </span>
          {keyedVariables.map((entry) => (
            <button
              key={entry.key}
              {...part('chip', { tone: 'neutral' })}
              type="button"
              disabled={disabled}
              onMouseDown={handleChipMouseDown}
              onClick={(): void => {
                handleInsertVariable(entry.token);
              }}
              className="inline-flex items-center rounded-sm bg-secondary px-2 py-0.5 font-mono text-[11px] text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {entry.token}
            </button>
          ))}
        </div>
      ) : null}

      {hasHint ? (
        <p id={hintId} className="text-[11px] leading-4 text-muted-foreground">
          {trimmedHint}
        </p>
      ) : null}

      {showWarning ? (
        <div
          {...part('alert', { tone: 'warning' })}
          id={warningId}
          role="status"
          className="mt-1 flex items-start gap-2 rounded-md border border-status-warning/40 bg-status-warning/12 px-2.5 py-2 text-xs leading-relaxed text-status-warning"
        >
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="mt-0.5 size-3.5 shrink-0 text-status-warning"
          >
            <path d="M8 2.25L14.25 13H1.75L8 2.25Z" />
            <path d="M8 6.25V9.25" />
            <circle cx={8} cy={11.25} r={0.5} fill="currentColor" />
          </svg>
          <span>{resolvedWarningMessage}</span>
        </div>
      ) : null}

      <FieldErrorText id={errorId} message={error} />
    </div>
  );
}
