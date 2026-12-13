import type { ReactElement } from 'react';
import type { PortDataType, PortDirection } from '@prometheon/contracts';
import { joinClassNames } from './classNames';

export type UiPortDataType = PortDataType;

export interface PortPillProps {
  readonly label: string;
  readonly dataType: UiPortDataType;
  readonly direction: PortDirection;
  readonly isLoopFeedback?: boolean;
  readonly className?: string;
}

interface PortDataTypeStyle {
  readonly dotClass: string;
  readonly tagClass: string;
}

function getPortDataTypeStyle(dataType: UiPortDataType): PortDataTypeStyle {
  switch (dataType) {
    case 'Text':
      return {
        dotClass: 'bg-sky-400',
        tagClass: 'border-sky-500/40 bg-sky-500/10 text-sky-300',
      };
    case 'Json':
      return {
        dotClass: 'bg-violet-400',
        tagClass: 'border-violet-500/40 bg-violet-500/10 text-violet-300',
      };
    case 'Asset':
      return {
        dotClass: 'bg-emerald-400',
        tagClass: 'border-emerald-500/40 bg-emerald-500/10 text-emerald-300',
      };
    case 'Workspace':
      return {
        dotClass: 'bg-amber-400',
        tagClass: 'border-amber-500/40 bg-amber-500/10 text-amber-300',
      };
    case 'Any':
      return {
        dotClass: 'bg-slate-400',
        tagClass: 'border-slate-600/70 bg-slate-800/80 text-slate-300',
      };
    default:
      return dataType satisfies never;
  }
}

function getDirectionClasses(direction: 'Input' | 'Output'): string {
  switch (direction) {
    case 'Input':
      return 'flex-row justify-start';
    case 'Output':
      return 'flex-row-reverse justify-start';
    default:
      return direction satisfies never;
  }
}

export function PortPill(props: PortPillProps): ReactElement {
  const {
    label,
    dataType,
    direction,
    isLoopFeedback = false,
    className,
  } = props;

  const typeStyle = getPortDataTypeStyle(dataType);

  return (
    <div
      data-port-type={dataType}
      data-direction={direction}
      data-loop-feedback={isLoopFeedback ? 'true' : 'false'}
      className={joinClassNames(
        'inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-xs',
        getDirectionClasses(direction),
        isLoopFeedback
          ? 'border-amber-500/50 bg-amber-500/10 text-amber-100'
          : 'border-slate-800 bg-slate-900/85 text-slate-200',
        className,
      )}
    >
      <span
        aria-hidden="true"
        className={joinClassNames(
          'h-1.5 w-1.5 shrink-0 rounded-full',
          isLoopFeedback ? 'bg-amber-400' : typeStyle.dotClass,
        )}
      />
      <span className="truncate font-medium leading-4">{label}</span>
      <span
        className={joinClassNames(
          'rounded border px-1 py-0 font-mono text-[10px] leading-4',
          typeStyle.tagClass,
        )}
      >
        {dataType}
      </span>
      {isLoopFeedback ? (
        <span className="inline-flex items-center gap-0.5 rounded border border-amber-500/50 bg-amber-500/15 px-1 py-0 font-mono text-[10px] leading-4 uppercase tracking-wider text-amber-300">
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="h-2.5 w-2.5 shrink-0"
          >
            <path d="M12.5 5.5A4.75 4.75 0 1 0 12.75 9" />
            <path d="M12.5 2.75V5.5H9.75" />
          </svg>
          <span>Loop</span>
        </span>
      ) : null}
    </div>
  );
}
