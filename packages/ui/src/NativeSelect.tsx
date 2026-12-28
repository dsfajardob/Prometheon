import type { ChangeEvent, ReactElement } from 'react';
import { CONTROL_HEIGHT_CLASS, cn } from './classNames';
import { FieldErrorText } from './FieldErrorText';
import { part } from './theming/part';

export interface NativeSelectOption {
  readonly value: string;
  readonly label: string;
  readonly disabled?: boolean | undefined;
}

export interface NativeSelectProps {
  readonly id: string;
  readonly label: string;
  /** Keeps the label for screen readers only, for a select in a bar whose place says it. */
  readonly labelHidden?: boolean | undefined;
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
  /** Id of another element that also describes the select (read after the hint). */
  readonly describedById?: string | undefined;
}

export function NativeSelect(props: NativeSelectProps): ReactElement {
  const {
    id,
    label,
    labelHidden = false,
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
    describedById,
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
  if (describedById !== undefined) {
    describedByParts.push(describedById);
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
    <div
      data-invalid={hasError ? 'true' : undefined}
      data-disabled={disabled ? 'true' : undefined}
      className={cn('flex flex-col gap-1', className)}
    >
      <label
        {...part('field-label', { state: { disabled, invalid: hasError } })}
        htmlFor={id}
        className={cn(
          'flex items-center gap-1 text-xs font-medium text-foreground',
          labelHidden && 'sr-only',
        )}
      >
        <span>{label}</span>
        {required ? (
          <span aria-hidden="true" className="text-destructive">
            *
          </span>
        ) : null}
      </label>

      <div className="relative">
        <select
          {...part('field', { size: 'md' })}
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
          className={cn(
            `${CONTROL_HEIGHT_CLASS.md} w-full appearance-none rounded-md border bg-field pl-3 pr-8 text-xs text-card-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:border-border disabled:bg-muted disabled:text-muted-foreground`,
            hasError
              ? 'border-destructive focus:border-destructive focus:ring-destructive/25'
              : 'border-input hover:border-border-strong',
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
          className="pointer-events-none absolute right-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
        >
          <path d="M4.5 6.25L8 9.75l3.5-3.5" />
        </svg>
      </div>

      {hasHint ? (
        <p id={hintId} className="text-[11px] leading-4 text-muted-foreground">
          {trimmedHint}
        </p>
      ) : null}

      <FieldErrorText id={errorId} message={error} />
    </div>
  );
}
