import type { KeyboardEvent, MouseEvent, ReactElement, ReactNode } from 'react';
import type { ThemePartVariant } from '@prometheon/contracts';
import { CONTROL_HEIGHT_CLASS, CONTROL_SQUARE_CLASS, cn } from './classNames';
import { useI18n } from './i18n';
import { part } from './theming/part';
import { useThemeSlot } from './theming/runtime';

export type ButtonVariant =
  | 'primary'
  | 'secondary'
  | 'danger'
  | 'ghost'
  | 'default'
  | 'outline'
  | 'destructive'
  | 'link';

export type ButtonSize = 'xs' | 'sm' | 'md' | 'icon' | 'icon-sm';

export interface ButtonProps {
  readonly variant?: ButtonVariant | undefined;
  readonly size?: ButtonSize | undefined;
  readonly disabled?: boolean | undefined;
  readonly type?: 'button' | 'submit' | 'reset' | undefined;
  readonly onClick?: ((event: MouseEvent<HTMLButtonElement>) => void) | undefined;
  /** E.g. to keep Enter from pressing a destructive button. */
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLButtonElement>) => void) | undefined;
  readonly ariaLabel?: string | undefined;
  readonly ariaPressed?: boolean | undefined;
  readonly ariaBusy?: boolean | undefined;
  readonly title?: string | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
  readonly testId?: string | undefined;
  /** Takes focus when it mounts, e.g. the safe choice of a confirmation. */
  readonly autoFocus?: boolean | undefined;
  /** Optional shortcut hint (e.g. `"⌘K"`), shown when `kbd.hints` is `actions`. */
  readonly shortcut?: string | undefined;
}

function getVariantClasses(variant: ButtonVariant): string {
  switch (variant) {
    case 'primary':
    case 'default':
      return 'border-transparent bg-primary-solid text-primary-solid-foreground shadow-primary hover:brightness-110 active:brightness-95';
    case 'secondary':
      return 'border-transparent bg-secondary text-secondary-foreground hover:bg-accent hover:text-accent-foreground active:opacity-90';
    case 'outline':
      return 'border-border bg-transparent text-foreground hover:border-border-strong hover:bg-accent/60 hover:text-accent-foreground';
    case 'danger':
    case 'destructive':
      return 'border-transparent bg-destructive/12 text-destructive hover:bg-destructive/20 active:bg-destructive/25';
    case 'ghost':
      return 'border-transparent bg-transparent text-muted-foreground hover:bg-accent hover:text-accent-foreground active:opacity-90';
    case 'link':
      return 'border-transparent bg-transparent text-primary underline-offset-4 hover:underline';
    default:
      return variant satisfies never;
  }
}

/** The variant in the contract's words: `default` and `destructive` are other spellings of `primary` and `danger`. */
function partVariant(variant: ButtonVariant): ThemePartVariant<'button'> {
  switch (variant) {
    case 'primary':
    case 'default':
      return 'primary';
    case 'danger':
    case 'destructive':
      return 'danger';
    case 'secondary':
    case 'outline':
    case 'ghost':
    case 'link':
      return variant;
    default:
      return variant satisfies never;
  }
}

function getSizeClasses(size: ButtonSize): string {
  switch (size) {
    case 'xs':
      return `${CONTROL_HEIGHT_CLASS.xs} px-2 text-xs rounded-sm`;
    case 'sm':
      return `${CONTROL_HEIGHT_CLASS.sm} px-2.5 text-xs rounded-md`;
    case 'md':
      return `${CONTROL_HEIGHT_CLASS.md} px-3 text-xs rounded-md`;
    case 'icon-sm':
      return `${CONTROL_SQUARE_CLASS.sm} p-0 rounded-md`;
    case 'icon':
      return `${CONTROL_SQUARE_CLASS.md} p-0 rounded-md`;
    default:
      return size satisfies never;
  }
}

export function Button(props: ButtonProps): ReactElement {
  const {
    variant = 'secondary',
    size = 'md',
    disabled = false,
    type = 'button',
    onClick,
    onKeyDown,
    ariaLabel,
    ariaPressed,
    ariaBusy,
    title,
    className,
    children,
    testId,
    autoFocus,
    shortcut,
  } = props;
  const kbdHints = useThemeSlot('kbd.hints');
  const { t } = useI18n();
  const normalizedShortcut = shortcut?.trim() ?? '';
  const showShortcut = kbdHints === 'actions' && normalizedShortcut.length > 0;
  const showShortcutKbd = showShortcut && size !== 'icon' && size !== 'icon-sm';
  const resolvedTitle = title ?? (showShortcut ? t('ui.shortcutHint', { keys: normalizedShortcut }) : undefined);

  return (
    // Pressed, busy and disabled stay in their own attributes, which a theme's state rules match.
    <button
      {...part('button', { variant: partVariant(variant), size })}
      type={type}
      disabled={disabled}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      {...(onClick !== undefined ? { onClick } : {})}
      {...(onKeyDown !== undefined ? { onKeyDown } : {})}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(ariaPressed !== undefined ? { 'aria-pressed': ariaPressed } : {})}
      {...(ariaBusy !== undefined ? { 'aria-busy': ariaBusy } : {})}
      {...(resolvedTitle !== undefined ? { title: resolvedTitle } : {})}
      {...(autoFocus === true ? { autoFocus } : {})}
      className={cn(
        'inline-flex items-center justify-center gap-1.5 border font-medium whitespace-nowrap select-none transition-[background-color,border-color,color,box-shadow,filter,opacity] duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45 disabled:shadow-none [&_svg]:size-3.5 [&_svg]:shrink-0',
        getVariantClasses(variant),
        getSizeClasses(size),
        className,
      )}
    >
      {children}
      {showShortcutKbd ? (
        <kbd
          {...part('kbd')}
          data-shortcut-hint="true"
          aria-hidden="true"
          className="ml-0.5 inline-flex h-4 min-w-4 shrink-0 items-center justify-center rounded-sm border border-current/25 px-1 font-mono text-4xs font-medium leading-none opacity-80 select-none"
        >
          {normalizedShortcut}
        </kbd>
      ) : null}
    </button>
  );
}
