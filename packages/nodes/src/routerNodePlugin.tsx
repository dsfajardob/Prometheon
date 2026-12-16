import type { ReactElement } from 'react';
import { CANONICAL_PORTS, createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode,
  NodeCardProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PortSchema,
} from '@prometheon/contracts';
import { Handle, Position } from '@xyflow/react';
import { GitFork } from 'lucide-react';
import { joinClassNames } from './classNames';

function RouterNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const router = 'Router' in node.kind ? node.kind.Router : null;
  const defaults = createDefaultPortsForKind(node.kind);
  const outputPorts = node.outputs.length > 0 ? node.outputs : defaults.outputs;
  const statusClass =
    runtime?.status === 'Running'
      ? 'bg-status-running animate-pulse'
      : runtime?.status === 'Succeeded'
        ? 'bg-status-success'
        : runtime?.status === 'Failed'
          ? 'bg-status-error'
          : 'bg-status-idle';

  return (
    <div
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`node-card-${node.id}`}
      className={joinClassNames(
        'prometheon-node-card relative min-w-[164px] rounded-xl border bg-card px-3 py-2 text-xs text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected ? 'border-primary' : 'border-border hover:border-border-strong',
      )}
    >
      <Handle
        type="target"
        position={Position.Left}
        id={CANONICAL_PORTS.ROUTER_IN}
        data-port-type="Any"
        data-port-direction="Input"
        data-port-node-id={node.id}
        data-port-id={CANONICAL_PORTS.ROUTER_IN}
        className="prometheon-port-handle !pointer-events-auto"
      />
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className={joinClassNames('h-2 w-2 shrink-0 rounded-full', statusClass)} aria-hidden="true" />
          <GitFork className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
          <span className="truncate font-medium">{node.label || 'Router'}</span>
        </div>
        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] tabular-nums text-muted-foreground">
          {String(router?.routes?.length ?? outputPorts.length)} out
        </span>
      </div>
      {outputPorts.map((port, index) => {
        const top = outputPorts.length === 1 ? 50 : 25 + (index * 50) / Math.max(1, outputPorts.length - 1);
        return (
          <Handle
            key={port.id}
            type="source"
            position={Position.Right}
            id={port.id}
            style={{ top: `${String(top)}%` }}
            data-port-type={port.data_type}
            data-port-direction="Output"
            data-port-node-id={node.id}
            data-port-id={port.id}
            className="prometheon-port-handle !pointer-events-auto"
          />
        );
      })}
    </div>
  );
}

export const routerNodePlugin: NodePlugin = {
  kind: 'Router',
  displayName: 'Router',
  description: 'Routes execution along conditional output branches.',
  accentClass: 'border-border',
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = { Router: { route_field: null, routes: [] } };
    const ports = createDefaultPortsForKind(kind);
    return { id, label: 'Router', position, kind, inputs: ports.inputs, outputs: ports.outputs };
  },
  getPorts(node: FlowNode): { readonly inputs: readonly PortSchema[]; readonly outputs: readonly PortSchema[] } {
    const defaults = createDefaultPortsForKind(node.kind);
    return {
      inputs: node.inputs.length > 0 ? node.inputs : defaults.inputs,
      outputs: node.outputs.length > 0 ? node.outputs : defaults.outputs,
    };
  },
  CardComponent: RouterNodeCard,
};
