import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';

export type BadgeTone =
  | 'neutral'
  | 'info'
  | 'success'
  | 'warning'
  | 'danger'
  | 'accent';

export type BadgeVariant = 'default' | 'secondary' | 'outline' | 'destructive';

export interface BadgeProps {
  readonly tone?: BadgeTone | undefined;
  readonly variant?: BadgeVariant | undefined;
  readonly children: ReactNode;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly title?: string | undefined;
}

function getToneClasses(tone: BadgeTone): string {
  switch (tone) {
    case 'neutral':
      return 'border-transparent bg-secondary text-secondary-foreground';
    case 'info':
      return 'border-transparent bg-status-running/14 text-status-running';
    case 'success':
      return 'border-transparent bg-status-success/14 text-status-success';
    case 'warning':
      return 'border-transparent bg-status-warning/14 text-status-warning';
    case 'danger':
      return 'border-transparent bg-status-error/14 text-status-error';
    case 'accent':
      return 'border-transparent bg-status-accent/14 text-status-accent';
    default:
      return tone satisfies never;
  }
}

function getVariantClasses(variant: BadgeVariant): string {
  switch (variant) {
    case 'default':
      return 'border-transparent bg-primary/14 text-primary';
    case 'secondary':
      return 'border-transparent bg-secondary text-secondary-foreground';
    case 'outline':
      return 'border-border bg-transparent text-foreground';
    case 'destructive':
      return 'border-transparent bg-destructive/14 text-destructive';
    default:
      return variant satisfies never;
  }
}

export function Badge(props: BadgeProps): ReactElement {
  const { tone = 'neutral', variant, children, className, testId, title } = props;

  return (
    <span
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      {...(title !== undefined ? { title } : {})}
      className={cn(
        'inline-flex items-center gap-1.5 rounded-sm border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
        variant !== undefined ? getVariantClasses(variant) : getToneClasses(tone),
        className,
      )}
    >
      {children}
    </span>
  );
}
