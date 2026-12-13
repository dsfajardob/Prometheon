import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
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
import { Square } from 'lucide-react';
import { joinClassNames } from './classNames';

function EndNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const isSucceeded = runtime?.status === 'Succeeded';

  return (
    <div
      data-testid={`node-card-${node.id}`}
      title="Visual flow termination — derived from the final turn"
      className={joinClassNames(
        'relative inline-flex items-center gap-2 rounded-full border border-dashed px-3.5 py-1.5 text-xs font-medium shadow-md backdrop-blur-xs transition-all',
        selected
          ? 'border-emerald-400/75 bg-[#18181d] text-zinc-100 ring-2 ring-emerald-400/20'
          : 'border-zinc-700/90 bg-[#121215]/90 text-zinc-200 hover:border-zinc-500',
      )}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="visual-end-in"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-emerald-400/70"
      />
      <Square
        className={joinClassNames(
          'h-3.5 w-3.5 shrink-0',
          isSucceeded ? 'text-emerald-400' : 'text-emerald-400/80',
        )}
        aria-hidden="true"
      />
      <span>{node.label || 'End'}</span>
    </div>
  );
}

export const endNodePlugin: NodePlugin = {
  kind: 'End',
  displayName: 'End',
  description:
    'Non-executable visual termination anchor derived from the final turn.',
  accentClass: 'border-emerald-500/40',
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = { End: {} };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'End',
      position,
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
  },
  getPorts(): {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  } {
    return {
      inputs: [],
      outputs: [],
    };
  },
  CardComponent: EndNodeCard,
};
