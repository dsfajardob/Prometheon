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
import { Play } from 'lucide-react';
import { joinClassNames } from './classNames';

function StartNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const isSucceeded = runtime?.status === 'Succeeded';

  return (
    <div
      data-testid={`node-card-${node.id}`}
      className={joinClassNames(
        'relative flex items-center gap-2 rounded-lg border px-3.5 py-2 text-xs font-medium transition-colors',
        selected
          ? 'border-zinc-500 bg-[#18181d] text-zinc-100 shadow-lg'
          : 'border-zinc-800 bg-[#141418] text-zinc-200 hover:border-zinc-700',
      )}
    >
      <Play
        className={joinClassNames(
          'h-3.5 w-3.5 shrink-0',
          isSucceeded ? 'text-emerald-400' : 'text-zinc-400',
        )}
        aria-hidden="true"
      />
      <span>{node.label || 'Start'}</span>
      <Handle
        type="source"
        position={Position.Right}
        id={CANONICAL_PORTS.START_OUT}
        className="!h-2.5 !w-2.5 !border !border-zinc-600 !bg-zinc-300"
      />
    </div>
  );
}

export const startNodePlugin: NodePlugin = {
  kind: 'Start',
  displayName: 'Start',
  description: 'Entry anchor initiating the first turn of the flow.',
  accentClass: 'border-zinc-700',
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = { Start: {} };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Start',
      position,
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
  },
  getPorts(node: FlowNode): {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  } {
    const defaults = createDefaultPortsForKind(node.kind);
    return {
      inputs: node.inputs.length > 0 ? node.inputs : defaults.inputs,
      outputs: node.outputs.length > 0 ? node.outputs : defaults.outputs,
    };
  },
  CardComponent: StartNodeCard,
};
