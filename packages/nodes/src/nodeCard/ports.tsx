import { useEffect, useRef } from 'react';
import type { CSSProperties, ReactElement } from 'react';
import type {
  NodeId,
  PortSpec,
  ThemePartVariant,
  ThemeSlotValues,
} from '@prometheon/contracts';
import { part } from '@prometheon/ui';
import { Handle, Position, useUpdateNodeInternals } from '@xyflow/react';
import type { NodeCardFrameProps } from './nodeCardParts';

export type NodePortsPlace = ThemeSlotValues['node.ports'];

export interface PortPlacementSpec {
  readonly place: NodePortsPlace;
  readonly position: Position;
  readonly style: CSSProperties;
  readonly wrapperClassName: string;
}

/**
 * Keeps the outer 14x14 px `<Handle>` hit target transparent and un-bordered even when a pack
 * styles `parts.port` background or border-width directly (GRAPH-03 / GRAPH-05). `border-color`
 * still cascades from `[data-part="port"]` into the `::after` glyph via `border-color: inherit`.
 */
export const PORT_HIT_BOX_STYLE: CSSProperties = {
  backgroundColor: 'transparent',
  borderWidth: 0,
};

const FOOT_EDGE_INSET_PCT = 12;
const FOOT_MAX_STEP_PCT = 10;
const FOOT_COMPACT_SPAN_PCT = 30;
const FOOT_DENSE_INSET_PCT = 10;
const FOOT_DENSE_SPAN_PCT = 34;

export function computePortTopPercent(index: number, count: number): number {
  if (count <= 1) {
    return 50;
  }
  return Math.round((22 + (index / (count - 1)) * 56) * 10) / 10;
}

/**
 * Distance in percent from the card's left edge (for inputs) or right edge (for outputs) when
 * `node.ports === 'foot'`. Keeps inputs strictly in the bottom-left half (`<= 44%`) and outputs
 * strictly in the bottom-right half (`>= 56%`), inset from rounded card corners, with non-overlap
 * for 1–6 ports on standard 204–216 px cards.
 */
export function computeFootPortOffsetPercent(index: number, count: number): number {
  if (count <= 1) {
    return FOOT_EDGE_INSET_PCT;
  }
  if (count <= 4) {
    const step = Math.min(FOOT_MAX_STEP_PCT, FOOT_COMPACT_SPAN_PCT / (count - 1));
    return Math.round((FOOT_EDGE_INSET_PCT + index * step) * 10) / 10;
  }
  return (
    Math.round(
      (FOOT_DENSE_INSET_PCT + (index / (count - 1)) * FOOT_DENSE_SPAN_PCT) * 10,
    ) / 10
  );
}

/** Horizontal `left` percentage for an input port along the bottom-left edge. */
export function computeFootInputLeftPercent(index: number, count: number): number {
  return computeFootPortOffsetPercent(index, count);
}

/** Horizontal `right` percentage for an output port along the bottom-right edge (left-to-right order). */
export function computeFootOutputRightPercent(index: number, count: number): number {
  return computeFootPortOffsetPercent(count - 1 - index, count);
}

/** Pure helper computing wrapper placement and xyflow handle `Position` for a port. */
export function resolvePortPlacement(
  place: NodePortsPlace,
  direction: 'input' | 'output',
  index: number,
  count: number,
): PortPlacementSpec {
  if (place === 'foot') {
    if (direction === 'input') {
      const leftPercent = computeFootInputLeftPercent(index, count);
      return {
        place,
        position: Position.Bottom,
        style: { left: `${String(leftPercent)}%` },
        wrapperClassName:
          'pointer-events-none absolute bottom-0 z-20 flex h-3.5 w-3.5 -translate-x-1/2 items-end justify-center',
      };
    }
    const rightPercent = computeFootOutputRightPercent(index, count);
    return {
      place,
      position: Position.Bottom,
      style: { right: `${String(rightPercent)}%` },
      wrapperClassName:
        'pointer-events-none absolute bottom-0 z-20 flex h-3.5 w-3.5 translate-x-1/2 items-end justify-center',
    };
  }

  const topPercent = computePortTopPercent(index, count);
  if (direction === 'input') {
    return {
      place,
      position: Position.Left,
      style: { top: `${String(topPercent)}%` },
      wrapperClassName:
        'pointer-events-none absolute left-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center',
    };
  }
  return {
    place,
    position: Position.Right,
    style: { top: `${String(topPercent)}%` },
    wrapperClassName:
      'pointer-events-none absolute right-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center justify-end',
  };
}

export function renderInputMicroHandle(
  nodeId: NodeId,
  portSpec: PortSpec,
  index: number,
  count: number,
  portShape: ThemePartVariant<'port'>,
  isDisabled: boolean,
  portsPlace: NodePortsPlace = 'sides',
): ReactElement {
  const portTitle = `${portSpec.label} (${portSpec.data_type})`;
  const placement = resolvePortPlacement(portsPlace, 'input', index, count);

  return (
    <div
      key={portSpec.id}
      data-testid={`port-row-in-${portSpec.id}`}
      data-port-place={placement.place}
      style={placement.style}
      className={placement.wrapperClassName}
    >
      <Handle
        {...part('port', {
          variant: portShape,
          kind: 'input',
          state: { disabled: isDisabled },
        })}
        type="target"
        position={placement.position}
        id={portSpec.id}
        title={portTitle}
        style={PORT_HIT_BOX_STYLE}
        data-port-type={portSpec.data_type}
        data-port-direction="Input"
        data-port-node-id={nodeId}
        data-port-id={portSpec.id}
        {...(portSpec.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
        className="prometheon-port-handle !pointer-events-auto"
      />
      <span className="sr-only">{portTitle}</span>
    </div>
  );
}

export function renderOutputMicroHandle(
  nodeId: NodeId,
  portSpec: PortSpec,
  index: number,
  count: number,
  portShape: ThemePartVariant<'port'>,
  isDisabled: boolean,
  portsPlace: NodePortsPlace = 'sides',
): ReactElement {
  const portTitle = `${portSpec.label} (${portSpec.data_type})`;
  const placement = resolvePortPlacement(portsPlace, 'output', index, count);

  return (
    <div
      key={portSpec.id}
      data-testid={`port-row-out-${portSpec.id}`}
      data-port-place={placement.place}
      style={placement.style}
      className={placement.wrapperClassName}
    >
      <Handle
        {...part('port', {
          variant: portShape,
          kind: 'output',
          state: { disabled: isDisabled },
        })}
        type="source"
        position={placement.position}
        id={portSpec.id}
        title={portTitle}
        style={PORT_HIT_BOX_STYLE}
        data-port-type={portSpec.data_type}
        data-port-direction="Output"
        data-port-node-id={nodeId}
        data-port-id={portSpec.id}
        {...(portSpec.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
        className="prometheon-port-handle !pointer-events-auto"
      />
      <span className="sr-only">{portTitle}</span>
    </div>
  );
}

export function NodeCardPorts(props: {
  readonly frame: NodeCardFrameProps;
}): ReactElement {
  const { frame } = props;
  const portsPlace: NodePortsPlace = frame.portsPlace ?? 'sides';
  const updateNodeInternals = useUpdateNodeInternals();
  const prevTopologyRef = useRef<string | null>(null);
  const inputIds = frame.inputs.map((p) => p.id).join(',');
  const outputIds = frame.outputs.map((p) => p.id).join(',');
  const topologyKey = `${portsPlace}|${inputIds}|${outputIds}`;

  useEffect(() => {
    if (prevTopologyRef.current !== null && prevTopologyRef.current !== topologyKey) {
      updateNodeInternals(frame.nodeId);
    }
    prevTopologyRef.current = topologyKey;
  }, [frame.nodeId, topologyKey, updateNodeInternals]);

  return (
    <>
      {frame.inputs.map((portSpec, index) =>
        renderInputMicroHandle(
          frame.nodeId,
          portSpec,
          index,
          frame.inputs.length,
          frame.portShape,
          frame.isDisabled,
          portsPlace,
        ),
      )}
      {frame.outputs.map((portSpec, index) =>
        renderOutputMicroHandle(
          frame.nodeId,
          portSpec,
          index,
          frame.outputs.length,
          frame.portShape,
          frame.isDisabled,
          portsPlace,
        ),
      )}
    </>
  );
}
