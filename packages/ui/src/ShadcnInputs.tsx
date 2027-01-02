import { createContext, useContext } from 'react';
import type {
  ChangeEvent,
  FocusEvent,
  KeyboardEvent,
  ReactElement,
  ReactNode,
} from 'react';
import { CONTROL_HEIGHT_CLASS, cn } from './classNames';
import { part } from './theming/part';

export interface InputProps {
  readonly id?: string | undefined;
  readonly name?: string | undefined;
  readonly type?: 'text' | 'search' | 'number' | 'url' | 'email' | undefined;
  readonly value?: string | number | undefined;
  readonly defaultValue?: string | number | undefined;
  readonly placeholder?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly readOnly?: boolean | undefined;
  readonly required?: boolean | undefined;
  readonly autoFocus?: boolean | undefined;
  readonly autoComplete?: string | undefined;
  readonly spellCheck?: boolean | undefined;
  readonly min?: number | undefined;
  readonly max?: number | undefined;
  readonly step?: number | undefined;
  readonly ariaLabel?: string | undefined;
  readonly ariaInvalid?: boolean | undefined;
  readonly ariaDescribedBy?: string | undefined;
  readonly onChange?: ((event: ChangeEvent<HTMLInputElement>) => void) | undefined;
  readonly onBlur?: ((event: FocusEvent<HTMLInputElement>) => void) | undefined;
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLInputElement>) => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** Whether `className` sets the width itself: a `w-*` class without a variant (not `max-w-*` or `min-w-*`). */
function setsWidth(className: string | undefined): boolean {
  return className?.split(/\s+/).some((name) => /^!?w-/.test(name)) === true;
}

export function Input(props: InputProps): ReactElement {
  const {
    id,
    name,
    type = 'text',
    value,
    defaultValue,
    placeholder,
    disabled = false,
    readOnly = false,
    required = false,
    autoFocus = false,
    autoComplete,
    spellCheck,
    min,
    max,
    step,
    ariaLabel,
    ariaInvalid,
    ariaDescribedBy,
    onChange,
    onBlur,
    onKeyDown,
    className,
    testId,
  } = props;

  return (
    <input
      {...part('field', { size: 'md' })}
      type={type}
      disabled={disabled}
      readOnly={readOnly}
      required={required}
      autoFocus={autoFocus}
      {...(autoComplete !== undefined ? { autoComplete } : {})}
      {...(spellCheck !== undefined ? { spellCheck } : {})}
      {...(id !== undefined ? { id } : {})}
      {...(name !== undefined ? { name } : {})}
      {...(value !== undefined ? { value } : {})}
      {...(defaultValue !== undefined ? { defaultValue } : {})}
      {...(placeholder !== undefined ? { placeholder } : {})}
      {...(min !== undefined ? { min } : {})}
      {...(max !== undefined ? { max } : {})}
      {...(step !== undefined ? { step } : {})}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(ariaInvalid !== undefined ? { 'aria-invalid': ariaInvalid } : {})}
      {...(ariaDescribedBy !== undefined
        ? { 'aria-describedby': ariaDescribedBy }
        : {})}
      {...(onChange !== undefined ? { onChange } : {})}
      {...(onBlur !== undefined ? { onBlur } : {})}
      {...(onKeyDown !== undefined ? { onKeyDown } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        // `cn` only joins, so a width the caller gives replaces the default instead of losing to it.
        setsWidth(className) ? null : 'w-full',
        `${CONTROL_HEIGHT_CLASS.md} rounded-md border border-input bg-field px-2.5 text-xs text-card-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 aria-[invalid=true]:border-destructive aria-[invalid=true]:focus:ring-destructive/25 disabled:cursor-not-allowed disabled:border-border disabled:bg-muted disabled:text-muted-foreground`,
        className,
      )}
    />
  );
}

export interface TextareaProps {
  readonly id?: string | undefined;
  readonly name?: string | undefined;
  readonly value?: string | undefined;
  readonly defaultValue?: string | undefined;
  readonly placeholder?: string | undefined;
  readonly rows?: number | undefined;
  readonly disabled?: boolean | undefined;
  readonly readOnly?: boolean | undefined;
  readonly required?: boolean | undefined;
  readonly spellCheck?: boolean | undefined;
  readonly ariaLabel?: string | undefined;
  readonly ariaInvalid?: boolean | undefined;
  readonly ariaDescribedBy?: string | undefined;
  readonly onChange?: ((event: ChangeEvent<HTMLTextAreaElement>) => void) | undefined;
  readonly onBlur?: ((event: FocusEvent<HTMLTextAreaElement>) => void) | undefined;
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLTextAreaElement>) => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function Textarea(props: TextareaProps): ReactElement {
  const {
    id,
    name,
    value,
    defaultValue,
    placeholder,
    rows = 4,
    disabled = false,
    readOnly = false,
    required = false,
    spellCheck,
    ariaLabel,
    ariaInvalid,
    ariaDescribedBy,
    onChange,
    onBlur,
    onKeyDown,
    className,
    testId,
  } = props;

  return (
    <textarea
      {...part('field')}
      rows={rows}
      disabled={disabled}
      readOnly={readOnly}
      required={required}
      {...(spellCheck !== undefined ? { spellCheck } : {})}
      {...(id !== undefined ? { id } : {})}
      {...(name !== undefined ? { name } : {})}
      {...(value !== undefined ? { value } : {})}
      {...(defaultValue !== undefined ? { defaultValue } : {})}
      {...(placeholder !== undefined ? { placeholder } : {})}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(ariaInvalid !== undefined ? { 'aria-invalid': ariaInvalid } : {})}
      {...(ariaDescribedBy !== undefined
        ? { 'aria-describedby': ariaDescribedBy }
        : {})}
      {...(onChange !== undefined ? { onChange } : {})}
      {...(onBlur !== undefined ? { onBlur } : {})}
      {...(onKeyDown !== undefined ? { onKeyDown } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'w-full resize-y rounded-md border border-input bg-field px-2.5 py-2 text-xs leading-relaxed text-card-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 aria-[invalid=true]:border-destructive aria-[invalid=true]:focus:ring-destructive/25 disabled:cursor-not-allowed disabled:border-border disabled:bg-muted disabled:text-muted-foreground',
        className,
      )}
    />
  );
}

export interface SelectProps {
  readonly id?: string | undefined;
  readonly name?: string | undefined;
  readonly value: string;
  readonly onValueChange: (value: string) => void;
  readonly disabled?: boolean | undefined;
  readonly ariaLabel?: string | undefined;
  readonly ariaInvalid?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function Select(props: SelectProps): ReactElement {
  const {
    id,
    name,
    value,
    onValueChange,
    disabled = false,
    ariaLabel,
    ariaInvalid,
    className,
    testId,
    children,
  } = props;

  return (
    <div className={cn('relative inline-flex items-center', className)}>
      <select
        {...part('field', { size: 'md' })}
        value={value}
        disabled={disabled}
        onChange={(event): void => {
          onValueChange(event.currentTarget.value);
        }}
        {...(id !== undefined ? { id } : {})}
        {...(name !== undefined ? { name } : {})}
        {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
        {...(ariaInvalid !== undefined ? { 'aria-invalid': ariaInvalid } : {})}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className={`${CONTROL_HEIGHT_CLASS.md} w-full appearance-none rounded-md border border-input bg-field pl-2.5 pr-7 text-xs text-card-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:bg-muted disabled:text-muted-foreground`}
      >
        {children}
      </select>
      <svg
        aria-hidden="true"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.75}
        strokeLinecap="round"
        strokeLinejoin="round"
        className="pointer-events-none absolute right-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
      >
        <path d="M4.5 6.25L8 9.75l3.5-3.5" />
      </svg>
    </div>
  );
}

export interface SelectGroupProps {
  readonly label?: string | undefined;
  readonly children: ReactNode;
}

export function SelectGroup(props: SelectGroupProps): ReactElement {
  if (props.label !== undefined && props.label.length > 0) {
    return <optgroup label={props.label}>{props.children}</optgroup>;
  }
  return <>{props.children}</>;
}

export interface SelectItemProps {
  readonly value: string;
  readonly disabled?: boolean | undefined;
  readonly children: ReactNode;
}

export function SelectItem(props: SelectItemProps): ReactElement {
  return (
    <option value={props.value} disabled={props.disabled ?? false}>
      {props.children}
    </option>
  );
}

interface ToggleGroupContextValue {
  readonly value: string;
  readonly onValueChange: (next: string) => void;
  readonly size: 'xs' | 'sm' | 'md';
}

const ToggleGroupContext = createContext<ToggleGroupContextValue | null>(null);

export interface ToggleGroupProps {
  readonly value: string;
  readonly onValueChange: (next: string) => void;
  readonly ariaLabel?: string | undefined;
  readonly size?: 'xs' | 'sm' | 'md' | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function ToggleGroup(props: ToggleGroupProps): ReactElement {
  const {
    value,
    onValueChange,
    ariaLabel,
    size = 'sm',
    className,
    testId,
    children,
  } = props;

  return (
    <ToggleGroupContext.Provider value={{ value, onValueChange, size }}>
      <div
        {...part('toggle-group', { size })}
        role="group"
        {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className={cn(
          'inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5',
          className,
        )}
      >
        {children}
      </div>
    </ToggleGroupContext.Provider>
  );
}

export interface ToggleGroupItemProps {
  readonly value: string;
  readonly disabled?: boolean | undefined;
  readonly ariaLabel?: string | undefined;
  readonly title?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function ToggleGroupItem(props: ToggleGroupItemProps): ReactElement {
  const {
    value,
    disabled = false,
    ariaLabel,
    title,
    className,
    testId,
    children,
  } = props;
  const ctx = useContext(ToggleGroupContext);
  const active = ctx?.value === value;
  const size = ctx?.size ?? 'sm';

  const sizeClass =
    size === 'xs'
      ? `${CONTROL_HEIGHT_CLASS.xs} px-2 text-2xs`
      : size === 'sm'
        ? `${CONTROL_HEIGHT_CLASS.sm} px-2.5 text-xs`
        : `${CONTROL_HEIGHT_CLASS.md} px-3 text-xs`;

  return (
    // Pressed is aria-pressed, which a theme's state rule matches.
    <button
      {...part('toggle-item', { size })}
      type="button"
      disabled={disabled}
      aria-pressed={active}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(title !== undefined ? { title } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled && ctx !== null) {
          ctx.onValueChange(value);
        }
      }}
      className={cn(
        'inline-flex items-center justify-center gap-1.5 rounded-sm font-medium transition-colors select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0',
        sizeClass,
        active
          ? 'bg-card text-card-foreground shadow-card'
          : 'text-muted-foreground hover:text-foreground',
        className,
      )}
    >
      {children}
    </button>
  );
}

export interface FieldGroupProps {
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function FieldGroup(props: FieldGroupProps): ReactElement {
  return (
    <div className={cn('flex flex-col gap-3', props.className)}>
      {props.children}
    </div>
  );
}

/** What a Field says of its control, for its label: the part `field-label` is disabled or invalid with it. */
interface FieldState {
  readonly invalid: boolean;
  readonly disabled: boolean;
}

const FieldStateContext = createContext<FieldState | null>(null);

export interface FieldProps {
  readonly orientation?: 'vertical' | 'horizontal' | undefined;
  readonly invalid?: boolean | undefined;
  readonly disabled?: boolean | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function Field(props: FieldProps): ReactElement {
  const {
    orientation = 'vertical',
    invalid = false,
    disabled = false,
    className,
    children,
  } = props;

  return (
    <div
      data-invalid={invalid ? 'true' : undefined}
      data-disabled={disabled ? 'true' : undefined}
      className={cn(
        orientation === 'horizontal'
          ? 'flex items-center justify-between gap-3'
          : 'flex flex-col gap-1',
        className,
      )}
    >
      <FieldStateContext.Provider value={{ invalid, disabled }}>{children}</FieldStateContext.Provider>
    </div>
  );
}

export interface FieldLabelProps {
  readonly htmlFor?: string | undefined;
  readonly required?: boolean | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function FieldLabel(props: FieldLabelProps): ReactElement {
  const field = useContext(FieldStateContext);
  return (
    <label
      {...part('field-label', field === null ? undefined : { state: field })}
      {...(props.htmlFor !== undefined ? { htmlFor: props.htmlFor } : {})}
      className={cn(
        'flex items-center gap-1 text-xs font-medium text-foreground',
        props.className,
      )}
    >
      <span>{props.children}</span>
      {props.required ? (
        <span aria-hidden="true" className="text-destructive">
          *
        </span>
      ) : null}
    </label>
  );
}

export interface FieldDescriptionProps {
  readonly id?: string | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function FieldDescription(props: FieldDescriptionProps): ReactElement {
  return (
    <p
      {...(props.id !== undefined ? { id: props.id } : {})}
      className={cn('text-2xs leading-4 text-muted-foreground', props.className)}
    >
      {props.children}
    </p>
  );
}
