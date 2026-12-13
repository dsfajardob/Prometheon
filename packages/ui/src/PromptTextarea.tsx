import { useLayoutEffect, useRef } from 'react';
import type { ChangeEvent, MouseEvent, ReactElement } from 'react';
import { joinClassNames } from './classNames';
import { FieldErrorText } from './FieldErrorText';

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
      : `Prompt exceeds ${String(warnCharThreshold ?? 0)} characters (${String(charCount)} chars). Consider keeping instructions concise to save context tokens.`;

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
    <div className={joinClassNames('flex flex-col gap-1', className)}>
      <div className="flex items-center justify-between gap-2">
        <label
          htmlFor={id}
          className="flex items-center gap-1 text-xs font-medium text-slate-200"
        >
          <span>{label}</span>
          {required ? (
            <span aria-hidden="true" className="text-rose-400">
              *
            </span>
          ) : null}
        </label>

        {showMetrics ? (
          <span
            data-testid={`${id}-metrics`}
            className="font-mono text-[11px] leading-4 tabular-nums text-slate-400"
          >
            {`${String(charCount)} chars · ~${String(estimatedTokens)} tokens`}
          </span>
        ) : null}
      </div>

      <textarea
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
        className={joinClassNames(
          'w-full resize-y rounded-md border bg-slate-900 px-3 py-2 font-mono text-xs leading-relaxed text-slate-100 placeholder:text-slate-500 transition-colors focus:border-cyan-400 focus:outline-none focus:ring-2 focus:ring-cyan-400/25 disabled:cursor-not-allowed disabled:border-slate-800 disabled:bg-slate-950/70 disabled:text-slate-500',
          hasError
            ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
            : 'border-slate-700 hover:border-slate-600',
        )}
      />

      {keyedVariables.length > 0 ? (
        <div className="mt-1 flex flex-wrap items-center gap-1.5">
          <span className="text-[11px] text-slate-400">Insert variable:</span>
          {keyedVariables.map((entry) => (
            <button
              key={entry.key}
              type="button"
              disabled={disabled}
              onMouseDown={handleChipMouseDown}
              onClick={(): void => {
                handleInsertVariable(entry.token);
              }}
              className="inline-flex items-center rounded border border-slate-700 bg-slate-900 px-2 py-0.5 font-mono text-[11px] text-cyan-300 transition-colors hover:border-cyan-500/60 hover:bg-cyan-500/10 hover:text-cyan-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-cyan-400/70 disabled:cursor-not-allowed disabled:opacity-45"
            >
              {entry.token}
            </button>
          ))}
        </div>
      ) : null}

      {hasHint ? (
        <p id={hintId} className="text-[11px] leading-4 text-slate-400">
          {trimmedHint}
        </p>
      ) : null}

      {showWarning ? (
        <div
          id={warningId}
          role="status"
          className="mt-1 flex items-start gap-2 rounded-md border border-amber-500/40 bg-amber-950/45 px-2.5 py-2 text-xs leading-relaxed text-amber-200"
        >
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-400"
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
