import type { ReactElement } from 'react';
import { CANONICAL_PORTS, createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode,
  NodeCardProps,
  NodeConfigEditorProps,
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
      className={joinClassNames(
        'relative flex items-center gap-2 rounded-full border bg-[#121215]/95 px-3.5 py-1.5 text-xs font-medium shadow-[0_8px_20px_rgba(0,0,0,0.4)] backdrop-blur-xs transition-all',
        selected
          ? 'border-zinc-200 bg-[#18181d] text-zinc-100 ring-2 ring-zinc-200/20 shadow-[0_10px_24px_rgba(0,0,0,0.55)]'
          : 'border-zinc-800 text-zinc-200 hover:border-zinc-600',
      )}
    >
      <Handle
        type="target"
        position={Position.Left}
        id={CANONICAL_PORTS.END_IN}
        className="!h-2.5 !w-2.5 !border-2 !border-zinc-950 !bg-emerald-400 transition-transform hover:scale-125"
      />
      <Square
        className={joinClassNames(
          'h-3.5 w-3.5 shrink-0',
          isSucceeded ? 'text-emerald-400' : 'text-zinc-400',
        )}
        aria-hidden="true"
      />
      <span>{node.label || 'End'}</span>
    </div>
  );
}

function EndNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;

  return (
    <div className="space-y-2">
      <label
        htmlFor={`end-label-${node.id}`}
        className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
      >
        End Label
      </label>
      <input
        id={`end-label-${node.id}`}
        data-testid={`end-node-label-input-${node.id}`}
        type="text"
        value={node.label}
        onChange={(event) => {
          onChange({
            ...node,
            label: event.target.value,
          });
        }}
        placeholder="End"
        className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
      />
    </div>
  );
}

export const endNodePlugin: NodePlugin = {
  kind: 'End',
  displayName: 'End',
  description: 'Terminal anchor marking flow completion.',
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
  CardComponent: EndNodeCard,
  ConfigEditorComponent: EndNodeConfigEditor,
};
