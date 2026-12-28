import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { part } from './theming/part';
import type { PartAttributes } from './theming/part';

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
  /** Optional part attributes override (e.g. `part('status', { status })` for status badges). */
  readonly part?: PartAttributes<'badge'> | PartAttributes<'status'> | undefined;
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

/** The badge in the contract's words: a tone, or a variant; `destructive` is no variant there but the danger tone. */
function badgePart(variant: BadgeVariant | undefined, tone: BadgeTone): PartAttributes<'badge'> {
  switch (variant) {
    case undefined:
      return part('badge', { tone });
    case 'destructive':
      return part('badge', { tone: 'danger' });
    case 'default':
    case 'secondary':
    case 'outline':
      return part('badge', { variant });
    default:
      return variant satisfies never;
  }
}

export function Badge(props: BadgeProps): ReactElement {
  const { tone = 'neutral', variant, part: partOverride, children, className, testId, title } = props;

  return (
    <span
      {...(partOverride ?? badgePart(variant, tone))}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      {...(title !== undefined ? { title } : {})}
      className={cn(
        'inline-flex items-center gap-1.5 rounded-pill border px-2 py-0.5 text-2xs font-medium leading-4 whitespace-nowrap',
        variant !== undefined ? getVariantClasses(variant) : getToneClasses(tone),
        className,
      )}
    >
      {children}
    </span>
  );
}
