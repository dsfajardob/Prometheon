import type { ReactElement } from 'react';
import { cn } from './classNames';
import { part } from './theming/part';

export interface SwitchProps {
  readonly id?: string | undefined;
  readonly checked: boolean;
  readonly onCheckedChange: (checked: boolean) => void;
  readonly disabled?: boolean | undefined;
  readonly ariaLabel?: string | undefined;
  readonly ariaLabelledBy?: string | undefined;
  readonly ariaDescribedBy?: string | undefined;
  readonly ariaBusy?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * Accessible on/off toggle switch emitting both `switch` (track) and `switch-thumb` (knob)
 * theme contract parts so pack styles apply consistently across all themes.
 */
export function Switch(props: SwitchProps): ReactElement {
  const {
    id,
    checked,
    onCheckedChange,
    disabled = false,
    ariaLabel,
    ariaLabelledBy,
    ariaDescribedBy,
    ariaBusy,
    className,
    testId,
  } = props;

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      {...part('switch', { state: { checked, disabled } })}
      {...(id !== undefined ? { id } : {})}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(ariaLabelledBy !== undefined ? { 'aria-labelledby': ariaLabelledBy } : {})}
      {...(ariaDescribedBy !== undefined ? { 'aria-describedby': ariaDescribedBy } : {})}
      {...(ariaBusy !== undefined ? { 'aria-busy': ariaBusy } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled) {
          onCheckedChange(!checked);
        }
      }}
      className={cn(
        'inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-pill border p-0.5 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 disabled:cursor-not-allowed disabled:opacity-50',
        checked ? 'border-transparent bg-primary' : 'border-input bg-muted',
        className,
      )}
    >
      <span
        aria-hidden="true"
        {...part('switch-thumb', { state: { checked, disabled } })}
        className={cn(
          'pointer-events-none block size-4 rounded-full shadow-2xs transition-transform',
          checked ? 'translate-x-4 bg-primary-foreground' : 'translate-x-0 bg-card',
        )}
      />
    </button>
  );
}
