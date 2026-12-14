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
      return 'border-border bg-secondary text-secondary-foreground';
    case 'info':
      return 'border-status-running/35 bg-status-running/12 text-status-running';
    case 'success':
      return 'border-status-success/35 bg-status-success/12 text-status-success';
    case 'warning':
      return 'border-status-warning/40 bg-status-warning/12 text-status-warning';
    case 'danger':
      return 'border-status-error/40 bg-status-error/12 text-status-error';
    case 'accent':
      return 'border-status-accent/40 bg-status-accent/12 text-status-accent';
    default:
      return tone satisfies never;
  }
}

function getVariantClasses(variant: BadgeVariant): string {
  switch (variant) {
    case 'default':
      return 'border-primary/35 bg-primary/12 text-primary';
    case 'secondary':
      return 'border-border bg-secondary text-secondary-foreground';
    case 'outline':
      return 'border-border bg-transparent text-foreground';
    case 'destructive':
      return 'border-destructive/40 bg-destructive/12 text-destructive';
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
