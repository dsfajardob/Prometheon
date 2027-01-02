import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { part } from './theming/part';
import { useThemeSlot } from './theming/runtime';

export interface PanelProps {
  readonly title?: string | undefined;
  readonly headerRight?: ReactNode | undefined;
  readonly children: ReactNode;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function Panel(props: PanelProps): ReactElement {
  const { title, headerRight, children, className, testId } = props;
  const groupHeader = useThemeSlot('group.header');
  const hasTitle = title !== undefined && title.length > 0;
  const isLegend = groupHeader === 'legend' && hasTitle;

  return (
    <section
      {...part('panel')}
      {...(isLegend ? { 'data-group-header': 'legend' } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'rounded-lg border border-border bg-card text-card-foreground shadow-card',
        isLegend ? 'relative mt-2' : undefined,
        className,
      )}
    >
      {hasTitle ? (
        isLegend ? (
          <header
            {...part('card-header')}
            data-group-header="legend"
            className="absolute inset-x-3 top-0 flex -translate-y-1/2 items-center justify-between gap-2"
          >
            <h3
              {...part('legend')}
              className="min-w-0 truncate bg-card px-1.5 text-mid font-medium tracking-tight text-foreground"
            >
              {title}
            </h3>
            {headerRight !== undefined ? (
              <div className="flex shrink-0 items-center gap-1.5 bg-card px-1">{headerRight}</div>
            ) : null}
          </header>
        ) : (
          <header
            {...part('card-header')}
            className="flex items-center justify-between gap-2 px-4 pt-3.5"
          >
            <h3 className="text-mid font-medium tracking-tight text-foreground">
              {title}
            </h3>
            {headerRight !== undefined ? (
              <div className="flex items-center gap-1.5">{headerRight}</div>
            ) : null}
          </header>
        )
      ) : null}
      <div className={isLegend ? 'px-4 pb-4 pt-5' : 'p-4'}>{children}</div>
    </section>
  );
}
