import type { ReactElement, ReactNode } from 'react';
import { joinClassNames } from './classNames';

export type BadgeTone =
  | 'neutral'
  | 'info'
  | 'success'
  | 'warning'
  | 'danger'
  | 'accent';

export interface BadgeProps {
  readonly tone?: BadgeTone;
  readonly children: ReactNode;
  readonly className?: string;
  readonly testId?: string;
}

function getToneClasses(tone: BadgeTone): string {
  switch (tone) {
    case 'neutral':
      return 'border-slate-700 bg-slate-900/90 text-slate-300';
    case 'info':
      return 'border-cyan-500/40 bg-cyan-500/10 text-cyan-300';
    case 'success':
      return 'border-emerald-500/40 bg-emerald-500/10 text-emerald-300';
    case 'warning':
      return 'border-amber-500/40 bg-amber-500/10 text-amber-300';
    case 'danger':
      return 'border-rose-500/40 bg-rose-500/10 text-rose-300';
    case 'accent':
      return 'border-violet-500/40 bg-violet-500/10 text-violet-300';
    default:
      return tone satisfies never;
  }
}

export function Badge(props: BadgeProps): ReactElement {
  const { tone = 'neutral', children, className, testId } = props;

  return (
    <span
      data-testid={testId}
      className={joinClassNames(
        'inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
        getToneClasses(tone),
        className,
      )}
    >
      {children}
    </span>
  );
}
