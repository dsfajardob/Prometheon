import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { part } from './theming/part';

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
      {...part('panel')}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'rounded-lg border border-border bg-card text-card-foreground shadow-card',
        className,
      )}
    >
      {title !== undefined && title.length > 0 ? (
        <header
          {...part('card-header')}
          className="flex items-center justify-between gap-2 px-4 pt-3.5"
        >
          <h3 className="text-[13px] font-medium tracking-tight text-foreground">
            {title}
          </h3>
          {headerRight !== undefined ? (
            <div className="flex items-center gap-1.5">{headerRight}</div>
          ) : null}
        </header>
      ) : null}
      <div className="p-4">{children}</div>
    </section>
  );
}
