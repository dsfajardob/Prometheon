import type { ReactElement, ReactNode } from 'react';
import { joinClassNames } from './classNames';

export interface PanelProps {
  readonly title?: string;
  readonly children: ReactNode;
  readonly className?: string;
  readonly testId?: string;
}

export function Panel(props: PanelProps): ReactElement {
  const { title, children, className, testId } = props;

  return (
    <section
      data-testid={testId}
      className={joinClassNames(
        'rounded-lg border border-slate-800 bg-slate-900/75 text-slate-100',
        className,
      )}
    >
      {title !== undefined && title.length > 0 ? (
        <header className="border-b border-slate-800/90 px-3 py-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-slate-400">
            {title}
          </h3>
        </header>
      ) : null}
      <div className="p-3">{children}</div>
    </section>
  );
}
