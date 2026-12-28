import type { ReactElement } from 'react';
import type { PortDataType, PortDirection, ThemePartKind } from '@prometheon/contracts';
import { cn } from './classNames';
import { useI18n } from './i18n';
import { part } from './theming/part';

export type UiPortDataType = PortDataType;

export interface PortPillProps {
  readonly label: string;
  readonly dataType: UiPortDataType;
  readonly direction: PortDirection;
  readonly isLoopFeedback?: boolean | undefined;
  readonly className?: string | undefined;
}

interface PortDataTypeStyle {
  readonly kind: ThemePartKind<'port-pill'>;
  readonly dotClass: string;
  readonly tagClass: string;
}

function getPortDataTypeStyle(dataType: UiPortDataType): PortDataTypeStyle {
  switch (dataType) {
    case 'Text':
      return {
        kind: 'text',
        dotClass: 'bg-status-running',
        tagClass: 'border-status-running/35 bg-status-running/12 text-status-running',
      };
    case 'Json':
      return {
        kind: 'json',
        dotClass: 'bg-status-accent',
        tagClass: 'border-status-accent/35 bg-status-accent/12 text-status-accent',
      };
    case 'Asset':
      return {
        kind: 'asset',
        dotClass: 'bg-status-success',
        tagClass: 'border-status-success/35 bg-status-success/12 text-status-success',
      };
    case 'Workspace':
      return {
        kind: 'workspace',
        dotClass: 'bg-status-warning',
        tagClass: 'border-status-warning/40 bg-status-warning/12 text-status-warning',
      };
    case 'Any':
      return {
        kind: 'any',
        dotClass: 'bg-status-idle',
        tagClass: 'border-border bg-secondary text-secondary-foreground',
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
  const { t } = useI18n();

  const typeStyle = getPortDataTypeStyle(dataType);

  return (
    <div
      {...part('port-pill', { kind: typeStyle.kind })}
      data-port-type={dataType}
      data-direction={direction}
      data-loop-feedback={isLoopFeedback ? 'true' : 'false'}
      className={cn(
        'inline-flex items-center gap-1.5 rounded-md border px-2 py-0.5 text-xs',
        getDirectionClasses(direction),
        isLoopFeedback
          ? 'border-status-warning/50 bg-status-warning/12 text-status-warning'
          : 'border-border bg-muted text-foreground',
        className,
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          'size-1.5 shrink-0 rounded-full',
          isLoopFeedback ? 'bg-status-warning' : typeStyle.dotClass,
        )}
      />
      <span className="truncate font-medium leading-4">{label}</span>
      <span
        className={cn(
          'rounded-xs border px-1 py-0 font-mono text-[10px] leading-4',
          typeStyle.tagClass,
        )}
      >
        {dataType}
      </span>
      {isLoopFeedback ? (
        <span className="inline-flex items-center gap-0.5 rounded-xs border border-status-warning/50 bg-status-warning/15 px-1 py-0 font-mono text-[10px] leading-4 text-status-warning">
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
            strokeLinejoin="round"
            className="size-2.5 shrink-0"
          >
            <path d="M12.5 5.5A4.75 4.75 0 1 0 12.75 9" />
            <path d="M12.5 2.75V5.5H9.75" />
          </svg>
          <span>{t('glossary.loop.label')}</span>
        </span>
      ) : null}
    </div>
  );
}
