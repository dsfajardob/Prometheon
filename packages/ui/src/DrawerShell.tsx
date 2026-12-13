import type { ReactElement, ReactNode } from 'react';
import { Button } from './Button';

export interface DrawerShellProps {
  readonly title: string;
  readonly subtitle?: string;
  readonly onClose: () => void;
  readonly headerActions?: ReactNode;
  readonly children: ReactNode;
  readonly testId?: string;
}

export function DrawerShell(props: DrawerShellProps): ReactElement {
  const { title, subtitle, onClose, headerActions, children, testId } = props;

  return (
    <aside
      aria-label={title}
      data-testid={testId}
      className="w-[480px] max-w-[45vw] h-full border-l border-slate-800 bg-slate-950 flex flex-col text-slate-100 shadow-2xl"
    >
      <header className="flex items-start justify-between gap-3 border-b border-slate-800 bg-slate-900/60 px-4 py-3">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-sm font-semibold tracking-tight text-slate-100">
            {title}
          </h2>
          {subtitle !== undefined && subtitle.length > 0 ? (
            <p className="mt-0.5 truncate font-mono text-xs text-slate-400">
              {subtitle}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {headerActions !== undefined ? (
            <div className="flex items-center gap-1.5">{headerActions}</div>
          ) : null}
          <Button
            variant="ghost"
            size="sm"
            onClick={onClose}
            ariaLabel="Close drawer"
            title="Close"
            className="px-1.5"
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.75}
              strokeLinecap="round"
              className="h-3.5 w-3.5"
            >
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </Button>
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto p-4">{children}</div>
    </aside>
  );
}
