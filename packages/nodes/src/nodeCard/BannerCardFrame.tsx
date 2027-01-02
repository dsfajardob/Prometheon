import type { ReactElement } from 'react';
import { part, joinClassNames } from '@prometheon/ui';
import { extractQuotaUiProps } from '../telemetry';
import {
  NodeCardBodyContent,
  NodeCardHeaderContent,
  NodeCardSurface,
  getBannerOuterBorderClass,
  getBannerStatusRuleClass,
  resolveNodeCardBoxClasses,
  resolveNodeCardDataProps,
} from './nodeCardParts';
import type { NodeCardFrameProps } from './types';

/**
 * Alternative `node.card: banner` frame (D-105, spec §3.4).
 * Keeps the standard card's box dimensions and port positions while drawing
 * the title row as a filled band across the top with a 2px status rule below.
 */
export function BannerCardFrame(props: NodeCardFrameProps): ReactElement {
  const quotaUi =
    props.runtime !== undefined
      ? extractQuotaUiProps(props.runtime.quotaStatus)
      : undefined;

  const borderClass = props.selected
    ? 'border-primary'
    : getBannerOuterBorderClass(props.runtime?.status, quotaUi?.kind);
  const statusRuleClass = getBannerStatusRuleClass(
    props.runtime?.status,
    quotaUi?.kind,
  );

  return (
    <NodeCardSurface
      frame={props}
      attributes={resolveNodeCardDataProps(props, 'banner')}
      className={joinClassNames(
        'prometheon-node-card relative flex flex-col rounded-xl border text-card-foreground shadow-2xs transition-[border-color,box-shadow,background-color]',
        resolveNodeCardBoxClasses(
          props.widthClass,
          props.minHeightClass,
          props.zoomTier,
          props.isDisabled,
        ),
        borderClass,
      )}
    >
      <header
        {...part('node-header', {
          variant: 'banner',
          kind: props.partKind,
          status: props.partStatus,
        })}
        className={joinClassNames(
          'flex min-h-[24px] min-w-0 items-center justify-between gap-1.5 rounded-t-xl border-b-2 bg-muted px-3 py-0.5 text-foreground',
          statusRuleClass,
        )}
      >
        {/* The band owns the ink (a theme may set the part's `color`); the title inherits it. */}
        <NodeCardHeaderContent
          frame={props}
          quotaKind={quotaUi?.kind}
          titleClassName=""
        />
      </header>

      {props.zoomTier !== 'far' ? (
        <div className="flex flex-1 flex-col justify-between gap-1 px-3 pb-2 pt-1">
          <NodeCardBodyContent frame={props} quotaUi={quotaUi} />
        </div>
      ) : null}
    </NodeCardSurface>
  );
}
