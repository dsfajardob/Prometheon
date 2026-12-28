import type { ReactElement } from 'react';
import { part } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { extractQuotaUiProps } from '../telemetry';
import {
  NodeCardBodyContent,
  NodeCardHeaderContent,
  NodeCardPorts,
  getStatusBorderClass,
  resolveNodeCardBoxClasses,
  resolveNodeCardDataProps,
} from './nodeCardParts';
import type { NodeCardFrameProps } from './nodeCardParts';

export function StandardCardFrame(props: NodeCardFrameProps): ReactElement {
  const quotaUi =
    props.runtime !== undefined
      ? extractQuotaUiProps(props.runtime.quotaStatus)
      : undefined;

  const statusBorder =
    props.runtime !== undefined
      ? getStatusBorderClass(props.runtime.status, quotaUi?.kind)
      : 'border-border hover:border-border-strong';
  const borderClass = props.selected ? 'border-primary' : statusBorder;

  return (
    <div
      {...resolveNodeCardDataProps(props, 'standard')}
      className={joinClassNames(
        'prometheon-node-card relative flex flex-col justify-between gap-1 rounded-xl border px-3 py-2 text-card-foreground shadow-2xs transition-[border-color,box-shadow,background-color]',
        resolveNodeCardBoxClasses(
          props.widthClass,
          props.minHeightClass,
          props.zoomTier,
          props.isDisabled,
        ),
        borderClass,
      )}
    >
      <NodeCardPorts frame={props} />

      <header
        {...part('node-header', {
          variant: 'standard',
          kind: props.partKind,
          status: props.partStatus,
        })}
        className="flex min-w-0 items-center justify-between gap-1.5"
      >
        <NodeCardHeaderContent
          frame={props}
          quotaKind={quotaUi?.kind}
          titleClassName="text-card-foreground"
        />
      </header>

      <NodeCardBodyContent frame={props} quotaUi={quotaUi} />
    </div>
  );
}
