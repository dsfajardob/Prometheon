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
        'relative inline-flex h-[36px] items-center gap-1.5 rounded-full border px-3 text-xs font-medium shadow-sm transition-colors',
        selected
          ? 'border-zinc-400 bg-[#1a1b21] text-zinc-100 ring-1 ring-zinc-400/25'
          : 'border-zinc-700/80 bg-[#16171c] text-zinc-200 hover:border-zinc-500',
      )}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="visual-end-in"
        isConnectable={false}
        className="!pointer-events-none !h-1.5 !w-1.5 !min-h-0 !min-w-0 !border-0 !bg-emerald-400/70"
      />
      <Square
        className={joinClassNames(
          'h-3 w-3 shrink-0',
          isSucceeded ? 'text-emerald-400' : 'text-zinc-400',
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
