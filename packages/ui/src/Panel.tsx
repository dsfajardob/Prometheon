import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';

export interface PanelProps {
  readonly title?: string | undefined;
  readonly headerRight?: ReactNode | undefined;
  readonly children: ReactNode;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function Panel(props: PanelProps): ReactElement {
  const { title, headerRight, children, className, testId } = props;

  return (
    <section
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'rounded-lg border border-border bg-card text-card-foreground',
        className,
      )}
    >
      {title !== undefined && title.length > 0 ? (
        <header className="flex items-center justify-between gap-2 border-b border-border px-3 py-2">
          <h3 className="text-xs font-semibold tracking-tight text-muted-foreground">
            {title}
          </h3>
          {headerRight !== undefined ? (
            <div className="flex items-center gap-1.5">{headerRight}</div>
          ) : null}
        </header>
      ) : null}
      <div className="p-3">{children}</div>
    </section>
  );
}
