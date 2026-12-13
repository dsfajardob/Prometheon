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
      return 'border-cyan-500/60 bg-cyan-500/15 text-cyan-200 hover:border-cyan-400 hover:bg-cyan-500/25 active:bg-cyan-500/30';
    case 'secondary':
      return 'border-slate-700 bg-slate-900 text-slate-200 hover:border-slate-600 hover:bg-slate-800 active:bg-slate-800/80';
    case 'danger':
      return 'border-rose-500/50 bg-rose-500/15 text-rose-200 hover:border-rose-400 hover:bg-rose-500/25 active:bg-rose-500/30';
    case 'ghost':
      return 'border-transparent bg-transparent text-slate-300 hover:bg-slate-800/70 hover:text-slate-100 active:bg-slate-800';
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
        'inline-flex items-center justify-center gap-1.5 rounded-md border font-medium select-none transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-cyan-400/70 focus-visible:ring-offset-1 focus-visible:ring-offset-slate-950 disabled:cursor-not-allowed disabled:opacity-45',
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
