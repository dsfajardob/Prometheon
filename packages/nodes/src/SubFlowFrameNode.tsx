import { memo } from 'react';
import type { ComponentType, MouseEvent, ReactElement, ReactNode } from 'react';
import type { FlowNode, NodeCardProps, NodeId, OutputKind, PortSpec } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';
import { ChevronDown, ChevronRight, Workflow } from 'lucide-react';
import { joinClassNames } from './classNames';
import type { ZoomDetailTier } from './NodeCardShell';
import { subflowVersionLabel } from './subflowNodePlugin';

/** A step box or a loop box of the flow drawn inside a frame, placed from the frame's top left corner. */
export type SubFlowFrameBox = {
  readonly id: string;
  readonly title: string;
  readonly loop: boolean;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
};

/** A flow step drawn with the flow it runs: open as a frame around that flow, or folded to a small card. */
export type SubFlowFrameNodeProps = {
  readonly frameId: string;
  /** The flow step's node in the flow being edited; null for a frame inside another frame. */
  readonly nodeId: NodeId | null;
  readonly title: string;
  readonly flowName: string;
  readonly pinnedVersion: number | null;
  readonly outputKind: OutputKind;
  readonly takes: readonly string[];
  readonly returns: readonly string[];
  /** What its flow requires that the step does not hand it. */
  readonly needs: readonly string[];
  readonly open: boolean;
  readonly zoomTier: ZoomDetailTier;
  readonly alsoIn: string | null;
  readonly focused: boolean;
  readonly width: number;
  /** The open frame's height; a folded card takes the height it needs. */
  readonly height: number;
  readonly boxes: readonly SubFlowFrameBox[];
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  /** A small picture of the flow, shown while folded. */
  readonly preview: ReactNode;
  readonly selected?: boolean | undefined;
  readonly onToggleOpen: () => void;
  readonly onFocus: () => void;
  readonly onOpenFlow: () => void;
  readonly onSelect?: (() => void) | undefined;
};

function stopped(action: (() => void) | undefined): (event: MouseEvent) => void {
  return (event: MouseEvent): void => {
    event.stopPropagation();
    action?.();
  };
}

function portHandle(nodeId: string, port: PortSpec, index: number, direction: 'Input' | 'Output'): ReactElement {
  const title = `${port.label} (${port.data_type})`;
  return (
    <div
      key={port.id}
      style={{ top: `${String(22 + index * 18)}px` }}
      className={joinClassNames('pointer-events-none absolute z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center', direction === 'Input' ? 'left-0' : 'right-0 justify-end')}
    >
      <Handle
        type={direction === 'Input' ? 'target' : 'source'} position={direction === 'Input' ? Position.Left : Position.Right} id={port.id} title={title}
        data-port-type={port.data_type} data-port-direction={direction} data-port-node-id={nodeId} data-port-id={port.id}
        className="prometheon-port-handle !pointer-events-auto"
      />
      <span className="sr-only">{title}</span>
    </div>
  );
}

/** What the frame takes and returns, in one line after its flow's name. */
function interfaceLine(props: SubFlowFrameNodeProps): string {
  const returns = props.returns.length > 0 ? props.returns : [props.outputKind.toLowerCase()];
  return [props.flowName, props.takes.length > 0 ? `takes ${props.takes.join(', ')}` : null, `returns ${returns.join(', ')}`]
    .filter((part): part is string => part !== null).join(' · ');
}

function FrameBox(props: { readonly frameId: string; readonly box: SubFlowFrameBox; readonly far: boolean }): ReactElement {
  const { frameId, box, far } = props;
  const style = { left: `${String(box.x)}px`, top: `${String(box.y)}px`, width: `${String(box.width)}px`, height: `${String(box.height)}px` };
  if (far) {
    return (
      <div data-testid={`subflow-frame-bar-${frameId}-${box.id}`} style={style} className="absolute flex items-center gap-3 rounded-2xl bg-secondary px-5 text-3xl font-semibold text-secondary-foreground">
        <span aria-hidden="true" className="size-4 shrink-0 rounded-full bg-status-idle" />
        <span className="truncate">{box.title}</span>
      </div>
    );
  }
  return (
    <div
      data-testid={`subflow-frame-box-${frameId}-${box.id}`} style={style}
      className={joinClassNames('pointer-events-none absolute rounded-xl', box.loop ? 'border border-dashed border-border' : 'bg-muted/50')}
    >
      {box.loop ? null : <span className="block truncate px-3 pt-2 text-[11px] font-medium text-muted-foreground">{box.title}</span>}
    </div>
  );
}

/** Stateless: the canvas that draws it hands it every value and every action. */
export function SubFlowFrameNode(props: SubFlowFrameNodeProps): ReactElement {
  const { frameId, nodeId, title, open, zoomTier, focused, selected = false } = props;
  const portNodeId = nodeId ?? frameId;
  // From far an open frame says only its name, large enough to read, over its steps drawn as bars.
  const far = open && zoomTier === 'far';
  const header = (
    <div className="flex shrink-0 items-start gap-1.5 px-2.5 pt-2 pb-1.5">
      <button
        type="button" data-testid={`subflow-frame-chevron-${frameId}`} aria-expanded={open} aria-label={open ? `Fold ${title}` : `Open ${title}`}
        onClick={stopped(props.onToggleOpen)}
        className="nodrag nopan inline-flex size-5 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        {open ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
      </button>
      <button
        type="button" data-testid={`subflow-frame-header-${frameId}`} aria-pressed={focused} title="Click to focus this flow, double-click to open it"
        onClick={stopped(props.onFocus)} onDoubleClick={stopped(props.onOpenFlow)}
        className="nodrag nopan min-w-0 flex-1 cursor-pointer rounded-md text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <span className={joinClassNames('flex min-w-0 items-center gap-1.5 font-semibold text-foreground', far ? 'text-3xl leading-10' : 'text-xs leading-5')}>
          <Workflow className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
          <span className="truncate" title={title}>{title}</span>
          <Badge tone="neutral" testId={`subflow-frame-version-${frameId}`} className="px-1.5 py-0 font-mono text-[11px] tabular-nums">
            {subflowVersionLabel(props.pinnedVersion)}
          </Badge>
          {props.needs.length > 0 && !far ? (
            <Badge tone="warning" testId={`subflow-frame-needs-${frameId}`} className="px-1.5 py-0 text-[11px]">{`Needs ${props.needs.join(', ')}`}</Badge>
          ) : null}
        </span>
        {far ? null : <span data-testid={`subflow-frame-interface-${frameId}`} className="block truncate text-[11px] leading-4 text-muted-foreground">{interfaceLine(props)}</span>}
      </button>
    </div>
  );
  const handles = [...props.inputs.map((p, i) => portHandle(portNodeId, p, i, 'Input')), ...props.outputs.map((p, i) => portHandle(portNodeId, p, i, 'Output'))];
  if (!open) {
    return (
      <div
        data-testid={`subflow-frame-${frameId}`} data-frame-open="false" style={{ width: `${String(props.width)}px` }} onClick={stopped(props.onSelect)}
        className={joinClassNames('relative rounded-lg border bg-card text-card-foreground shadow-card', selected ? 'border-primary/60' : 'border-border')}
      >
        {handles}
        {header}
        {props.alsoIn !== null ? <p className="px-3 pb-1 text-[11px] text-muted-foreground">{props.alsoIn}</p> : null}
        <div data-testid={`subflow-frame-preview-${frameId}`} className="px-2.5 pb-2.5 [&_svg]:h-12">{props.preview}</div>
      </div>
    );
  }
  return (
    <div
      data-testid={`subflow-frame-${frameId}`} data-frame-open="true" data-zoom-tier={zoomTier} onClick={stopped(props.onSelect)}
      style={{ width: `${String(props.width)}px`, height: `${String(props.height)}px` }}
      className={joinClassNames(
        'relative rounded-2xl border bg-primary/5 transition-[border-color,box-shadow]',
        selected ? 'border-primary/60' : 'border-primary/30', focused ? 'ring-2 ring-primary/40' : '',
      )}
    >
      {handles}
      {header}
      {props.boxes.filter((box) => !far || !box.loop).map((box) => <FrameBox key={box.id} frameId={frameId} box={box} far={far} />)}
    </div>
  );
}

export type SubFlowFrameFlowNode = Node<SubFlowFrameNodeProps, 'prometheon-subflow-frame'>;

export const SubFlowFrameFlowNodeView: ComponentType<NodeProps<SubFlowFrameFlowNode>> = memo(function SubFlowFrameFlowNodeView(
  props: NodeProps<SubFlowFrameFlowNode>,
): ReactElement {
  return <SubFlowFrameNode {...props.data} selected={props.selected} />;
});

/** A node of a flow drawn inside a frame: read-only, drawn by its own kind's card. */
export type SubFlowInnerNodeData = {
  readonly node: FlowNode;
  readonly Card: ComponentType<NodeCardProps>;
  /** Opens the flow it belongs to in its editor, at this node. */
  readonly onOpenFlow: () => void;
};

export type SubFlowInnerFlowNode = Node<SubFlowInnerNodeData, 'prometheon-subflow-inner'>;

export const SubFlowInnerFlowNodeView: ComponentType<NodeProps<SubFlowInnerFlowNode>> = memo(function SubFlowInnerFlowNodeView(
  props: NodeProps<SubFlowInnerFlowNode>,
): ReactElement {
  const { node, Card, onOpenFlow } = props.data;
  return (
    <div data-testid={`subflow-inner-${node.id}`} title="Double-click to open its flow" onClick={stopped(undefined)} onDoubleClick={stopped(onOpenFlow)}>
      <Card node={node} selected={false} runtime={undefined} />
    </div>
  );
});
