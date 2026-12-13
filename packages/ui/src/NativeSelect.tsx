import type { ChangeEvent, ReactElement } from 'react';
import { joinClassNames } from './classNames';
import { FieldErrorText } from './FieldErrorText';

export interface NativeSelectOption {
  readonly value: string;
  readonly label: string;
  readonly disabled?: boolean | undefined;
}

export interface NativeSelectProps {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly options: readonly NativeSelectOption[];
  readonly placeholder?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly hint?: string | undefined;
  readonly error?: string | null | undefined;
  readonly required?: boolean | undefined;
  readonly className?: string | undefined;
  readonly name?: string | undefined;
  readonly testId?: string | undefined;
}

export function NativeSelect(props: NativeSelectProps): ReactElement {
  const {
    id,
    label,
    value,
    onChange,
    options,
    placeholder,
    disabled = false,
    hint,
    error,
    required = false,
    className,
    name,
    testId,
  } = props;

  const trimmedError = error?.trim() ?? '';
  const hasError = trimmedError.length > 0;
  const trimmedHint = hint?.trim() ?? '';
  const hasHint = trimmedHint.length > 0;

  const errorId = `${id}-error`;
  const hintId = `${id}-hint`;

  const describedByParts: string[] = [];
  if (hasHint) {
    describedByParts.push(hintId);
  }
  if (hasError) {
    describedByParts.push(errorId);
  }
  const describedBy =
    describedByParts.length > 0 ? describedByParts.join(' ') : undefined;

  function handleChange(event: ChangeEvent<HTMLSelectElement>): void {
    onChange(event.currentTarget.value);
  }

  return (
    <div className={joinClassNames('flex flex-col gap-1', className)}>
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

      <div className="relative">
        <select
          id={id}
          value={value}
          onChange={handleChange}
          disabled={disabled}
          required={required}
          aria-invalid={hasError}
          {...(describedBy !== undefined
            ? { 'aria-describedby': describedBy }
            : {})}
          {...(name !== undefined ? { name } : {})}
          {...(testId !== undefined ? { 'data-testid': testId } : {})}
          className={joinClassNames(
            'h-9 w-full appearance-none rounded-md border bg-slate-900 pl-3 pr-8 text-sm text-slate-100 transition-colors focus:border-cyan-400 focus:outline-none focus:ring-2 focus:ring-cyan-400/25 disabled:cursor-not-allowed disabled:border-slate-800 disabled:bg-slate-950/70 disabled:text-slate-500',
            hasError
              ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
              : 'border-slate-700 hover:border-slate-600',
          )}
        >
          {placeholder !== undefined && placeholder.length > 0 ? (
            <option value="" disabled={required}>
              {placeholder}
            </option>
          ) : null}
          {options.map((option) => (
            <option
              key={option.value}
              value={option.value}
              disabled={option.disabled ?? false}
            >
              {option.label}
            </option>
          ))}
        </select>

        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.75}
          strokeLinecap="round"
          strokeLinejoin="round"
          className={joinClassNames(
            'pointer-events-none absolute right-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2',
            disabled ? 'text-slate-600' : 'text-slate-400',
          )}
        >
          <path d="M4.5 6.25L8 9.75l3.5-3.5" />
        </svg>
      </div>

      {hasHint ? (
        <p id={hintId} className="text-[11px] leading-4 text-slate-400">
          {trimmedHint}
        </p>
      ) : null}

      <FieldErrorText id={errorId} message={error} />
    </div>
  );
}
