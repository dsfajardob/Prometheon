import type { ReactElement, ReactNode } from 'react';
import { joinClassNames } from './classNames';

export type ButtonVariant = 'primary' | 'secondary' | 'danger' | 'ghost';
export type ButtonSize = 'sm' | 'md';

export interface ButtonProps {
  readonly variant?: ButtonVariant;
  readonly size?: ButtonSize;
  readonly disabled?: boolean;
  readonly type?: 'button' | 'submit' | 'reset';
  readonly onClick?: () => void;
  readonly ariaLabel?: string;
  readonly title?: string;
  readonly className?: string;
  readonly children: ReactNode;
  readonly testId?: string;
}

function getVariantClasses(variant: ButtonVariant): string {
  switch (variant) {
    case 'primary':
      return 'border-zinc-200 bg-zinc-100 text-zinc-950 hover:bg-white active:bg-zinc-200 font-medium';
    case 'secondary':
      return 'border-zinc-800 bg-zinc-900 text-zinc-200 hover:border-zinc-700 hover:bg-zinc-800 active:bg-zinc-800/80';
    case 'danger':
      return 'border-rose-500/40 bg-rose-500/10 text-rose-300 hover:border-rose-500/70 hover:bg-rose-500/20 active:bg-rose-500/25';
    case 'ghost':
      return 'border-transparent bg-transparent text-zinc-300 hover:bg-zinc-800/80 hover:text-zinc-100 active:bg-zinc-800';
    default:
      return variant satisfies never;
  }
}

function getSizeClasses(size: ButtonSize): string {
  switch (size) {
    case 'sm':
      return 'h-7 px-2.5 text-xs';
    case 'md':
      return 'h-8 px-3 text-xs tracking-wide';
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
    ariaLabel,
    title,
    className,
    children,
    testId,
  } = props;

  return (
    <button
      type={type}
      disabled={disabled}
      data-testid={testId}
      className={joinClassNames(
        'inline-flex items-center justify-center gap-1.5 rounded-lg border font-medium select-none transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-zinc-400/70 focus-visible:ring-offset-1 focus-visible:ring-offset-[#0b0b0d] disabled:cursor-not-allowed disabled:opacity-45',
        getVariantClasses(variant),
        getSizeClasses(size),
        className,
      )}
      {...(onClick !== undefined ? { onClick } : {})}
      {...(ariaLabel !== undefined ? { 'aria-label': ariaLabel } : {})}
      {...(title !== undefined ? { title } : {})}
    >
      {children}
    </button>
  );
}
