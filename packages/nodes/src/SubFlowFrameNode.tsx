import { memo } from 'react';
import type { ComponentType, KeyboardEvent, MouseEvent, ReactElement, ReactNode } from 'react';
import type { FlowNode, NodeCardProps, NodeId, OutputKind, PortSpec } from '@prometheon/contracts';
import { Badge, Icon, getLocale, part, translate, useI18n,
  joinClassNames,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';
import type { ZoomDetailTier } from './NodeCardShell';
import { subflowVersionLabel } from './subflowNodePlugin';

/** Where a step, a node or a session of a running tree stands: an 8px light that pulses only while it runs. */
export type SubFlowLight = 'idle' | 'running' | 'waiting' | 'done' | 'failed';

const LIGHT_CLASS: Readonly<Record<SubFlowLight, string>> = {
  idle: 'bg-status-idle', running: 'bg-status-running animate-pulse', waiting: 'bg-status-warning', done: 'bg-status-success', failed: 'bg-status-error',
};

function Light(props: { readonly light: SubFlowLight; readonly testId?: string | undefined }): ReactElement {
  return <span aria-hidden="true" data-testid={props.testId} data-light={props.light} className={joinClassNames('size-2 shrink-0 rounded-full', LIGHT_CLASS[props.light])} />;
}

/** A step box or a loop box of the flow drawn inside a frame, placed from the frame's top left corner. */
export type SubFlowFrameBox = {
  readonly id: string;
  readonly title: string;
  readonly loop: boolean;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  /** On a session's graph: where the step stands in the frame's session. */
  readonly light?: SubFlowLight | undefined;
};

/** A node of the frame's flow on a session's graph, placed from the frame's top left corner. */
export type SubFlowLiveNode = {
  readonly id: string;
  readonly label: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly light: SubFlowLight;
};

/** What the frame's session does now; only a session's graph gives it. */
export type SubFlowFrameLive = {
  readonly light: SubFlowLight;
  /** One line on where the session stands, as the daemon writes it. */
  readonly summary: string;
  /** On a step that works once per card: how many of its sessions are at work, and its cards. */
  readonly atWork: number | null;
  /** Collected assets of this frame's session tree; shown in the header when > 0. */
  readonly assetCount?: number | undefined;
  readonly cards: readonly { readonly code: string; readonly light: SubFlowLight; readonly selected: boolean }[];
  readonly onSelectCard: (code: string) => void;
  readonly nodes: readonly SubFlowLiveNode[];
  readonly onOpenNode: (nodeId: string) => void;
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
  readonly live?: SubFlowFrameLive | undefined;
};

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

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
  return [props.flowName, props.takes.length > 0 ? tr('nodes.subflow.takes', { list: props.takes.join(', ') }) : null, tr('nodes.subflow.returns', { list: returns.join(', ') })]
    .filter((segment): segment is string => segment !== null).join(' · ');
}

function LiveParts(props: { readonly frameId: string; readonly live: SubFlowFrameLive }): ReactElement {
  const { frameId, live } = props;
  return (
    <>
      {live.cards.length > 0 ? (
        <div role="group" aria-label={tr('nodes.subflow.cards')} data-testid={`subflow-frame-cards-${frameId}`} className="flex flex-wrap items-center gap-1 px-2.5 pb-1.5">
          {live.cards.map((card) => (
            <button
              {...part('chip', { tone: card.selected ? 'accent' : 'neutral', state: { selected: card.selected } })}
              key={card.code} type="button" aria-pressed={card.selected} data-testid={`subflow-frame-card-${frameId}-${card.code}`} onClick={stopped(() => { live.onSelectCard(card.code); })}
              className={joinClassNames('nodrag nopan inline-flex h-5 cursor-pointer items-center gap-1 rounded-sm px-1.5 font-mono text-2xs tabular-nums transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50', card.selected ? 'bg-primary/14 text-foreground' : 'bg-secondary text-secondary-foreground hover:bg-accent')}
            >
              <Light light={card.light} />
              {card.code}
            </button>
          ))}
        </div>
      ) : null}
      {live.nodes.map((n) => (
        <button
          {...part('node-card', { variant: 'standard', kind: 'agent', status: n.light === 'waiting' ? 'blocked' : n.light })}
          key={n.id} type="button" data-testid={`subflow-frame-node-${frameId}-${n.id}`} data-light={n.light} title={tr('nodes.subflow.inspect', { name: n.label })} onClick={stopped(() => { live.onOpenNode(n.id); })}
          style={{ left: `${String(n.x)}px`, top: `${String(n.y)}px`, width: `${String(n.width)}px` }}
          className="nodrag nopan absolute flex h-9 cursor-pointer items-center gap-2 rounded-lg border border-border bg-card px-3 text-left text-xs font-medium text-card-foreground shadow-card transition-colors hover:border-border-strong focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <Light light={n.light} />
          <span className="truncate">{n.label}</span>
        </button>
      ))}
    </>
  );
}

function FrameBox(props: { readonly frameId: string; readonly box: SubFlowFrameBox; readonly far: boolean }): ReactElement {
  const { frameId, box, far } = props;
  const style = { left: `${String(box.x)}px`, top: `${String(box.y)}px`, width: `${String(box.width)}px`, height: `${String(box.height)}px` };
  if (far) {
    return (
      <div {...part('step-frame', { variant: 'tinted' })} data-testid={`subflow-frame-bar-${frameId}-${box.id}`} style={style} className="absolute flex items-center gap-3 rounded-2xl bg-secondary px-5 text-3xl font-semibold text-secondary-foreground">
        <span aria-hidden="true" className="size-4 shrink-0 rounded-full bg-status-idle" />
        <span className="truncate">{box.title}</span>
      </div>
    );
  }
  return (
    <div
      {...(box.loop ? part('loop-frame') : part('step-frame', { variant: 'tinted' }))}
      data-testid={`subflow-frame-box-${frameId}-${box.id}`} style={style}
      className={joinClassNames('pointer-events-none absolute rounded-xl', box.loop ? 'border border-dashed border-border' : 'bg-muted/50')}
    >
      {box.loop ? null : (
        <span className="flex items-center gap-1.5 truncate px-3 pt-2 text-2xs font-medium text-muted-foreground">
          {box.light === undefined ? null : <Light light={box.light} testId={`subflow-frame-light-${frameId}-${box.id}`} />}
          {box.title}
        </span>
      )}
    </div>
  );
}

/** Stateless: the canvas that draws it hands it every value and every action. */
export function SubFlowFrameNode(props: SubFlowFrameNodeProps): ReactElement {
  // Subscribes to the language, so a switch redraws the frame even under the memoized view (LANGUAGE-FIX).
  useI18n();
  const { frameId, nodeId, title, open, zoomTier, focused, selected = false, live } = props;
  const portNodeId = nodeId ?? frameId;
  // From far an open frame says only its name, large enough to read, over its steps drawn as bars.
  const far = open && zoomTier === 'far';
  const header = (
    <div className="flex shrink-0 items-start gap-1.5 px-2.5 pt-2 pb-1.5">
      <button
        {...part('button', { variant: 'ghost', size: 'icon-sm' })}
        type="button" data-testid={`subflow-frame-chevron-${frameId}`} aria-expanded={open} aria-label={tr(open ? 'nodes.subflow.fold' : 'nodes.subflow.open', { title })}
        onClick={stopped(props.onToggleOpen)}
        className="nodrag nopan inline-flex size-5 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        {open ? <Icon name="chevron-down" className="size-3.5" aria-hidden="true" /> : <Icon name="chevron-right" className="size-3.5" aria-hidden="true" />}
      </button>
      <button
        {...part('button', { variant: 'ghost', size: 'sm', state: { pressed: focused } })}
        type="button" data-testid={`subflow-frame-header-${frameId}`} aria-pressed={focused} title={tr(live === undefined ? 'nodes.subflow.focusHint' : 'nodes.subflow.openSession')}
        onClick={stopped(props.onFocus)} onDoubleClick={stopped(props.onOpenFlow)}
        className="nodrag nopan min-w-0 flex-1 cursor-pointer rounded-md text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <span className={joinClassNames('flex min-w-0 items-center gap-1.5 font-semibold text-foreground', far ? 'text-3xl leading-10' : 'text-xs leading-5')}>
          {live === undefined ? <Icon name="workflow" className="size-3.5 shrink-0 text-primary" aria-hidden="true" /> : <Light light={live.light} testId={`subflow-frame-light-${frameId}`} />}
          <span className="truncate" title={title}>{title}</span>
          <Badge tone="neutral" testId={`subflow-frame-version-${frameId}`} className="px-1.5 py-0 font-mono text-2xs tabular-nums">
            {subflowVersionLabel(props.pinnedVersion)}
          </Badge>
          {props.needs.length > 0 && !far ? (
            <Badge tone="warning" testId={`subflow-frame-needs-${frameId}`} className="px-1.5 py-0 text-2xs">{tr('nodes.subflow.needs', { list: props.needs.join(', ') })}</Badge>
          ) : null}
          {live?.atWork != null ? <Badge tone="info" testId={`subflow-frame-at-work-${frameId}`} className="px-1.5 py-0 text-2xs tabular-nums">{`${String(live.atWork)} at work`}</Badge> : null}
          {live?.assetCount != null && live.assetCount > 0 ? (
            <Badge tone="neutral" testId={`subflow-frame-assets-${frameId}`} className="px-1.5 py-0 text-2xs tabular-nums">
              {tr(live.assetCount === 1 ? 'nodes.subflow.assets.one' : 'nodes.subflow.assets.other', { count: live.assetCount })}
            </Badge>
          ) : null}
        </span>
        {far ? null : <span data-testid={`subflow-frame-interface-${frameId}`} className="block truncate text-2xs leading-4 text-muted-foreground">{live === undefined ? interfaceLine(props) : live.summary}</span>}
      </button>
    </div>
  );
  const handles = [...props.inputs.map((p, i) => portHandle(portNodeId, p, i, 'Input')), ...props.outputs.map((p, i) => portHandle(portNodeId, p, i, 'Output'))];
  if (!open) {
    return (
      <div
        {...part('node-card', { variant: 'standard', kind: 'subflow', state: { selected } })}
        data-testid={`subflow-frame-${frameId}`} data-frame-open="false" style={{ width: `${String(props.width)}px` }} onClick={stopped(props.onSelect)}
        className={joinClassNames('relative rounded-lg border bg-card text-card-foreground shadow-card', selected ? 'border-primary/60' : 'border-border')}
      >
        {handles}
        {header}
        {live === undefined ? null : <LiveParts frameId={frameId} live={{ ...live, nodes: [] }} />}
        {props.alsoIn !== null ? <p className="px-3 pb-1 text-2xs text-muted-foreground">{props.alsoIn}</p> : null}
        <div data-testid={`subflow-frame-preview-${frameId}`} className="px-2.5 pb-2.5 [&_svg]:h-12">{props.preview}</div>
      </div>
    );
  }
  return (
    <div
      {...part('step-frame', { variant: 'tinted', state: { selected } })}
      data-testid={`subflow-frame-${frameId}`} data-frame-open="true" data-zoom-tier={zoomTier} onClick={stopped(props.onSelect)}
      style={{ width: `${String(props.width)}px`, height: `${String(props.height)}px` }}
      className={joinClassNames(
        'relative rounded-2xl border bg-primary/5 transition-[border-color,box-shadow]',
        selected ? 'border-primary/60' : 'border-primary/30', focused ? 'ring-2 ring-primary/40' : '',
      )}
    >
      {handles}
      {live === undefined ? null : <Handle type="target" position={Position.Bottom} id="handover-in" className="!h-2 !w-2 !border-port-border !bg-port-bg" />}
      {header}
      {props.boxes.filter((box) => !far || !box.loop).map((box) => <FrameBox key={box.id} frameId={frameId} box={box} far={far} />)}
      {live === undefined || far ? null : <LiveParts frameId={frameId} live={live} />}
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
  useI18n();
  const { node, Card, onOpenFlow } = props.data;
  const openLabel = tr('nodes.subflow.openFlow');
  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
      event.preventDefault();
      event.stopPropagation();
      onOpenFlow();
    }
  };
  return (
    <div
      role="button"
      tabIndex={0}
      aria-label={openLabel}
      data-testid={`subflow-inner-${node.id}`}
      title={openLabel}
      onClick={stopped(undefined)}
      onDoubleClick={stopped(onOpenFlow)}
      onKeyDown={handleKeyDown}
      className="cursor-pointer rounded-xl focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
    >
      <Card node={node} selected={false} runtime={undefined} />
    </div>
  );
});
