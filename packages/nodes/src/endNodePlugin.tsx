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
import { Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { resolveNodePartStatus } from './NodeCardShell';

function EndNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const { t } = useI18n();
  const isSucceeded = runtime?.status === 'Succeeded';

  return (
    <div
      {...part('node-card', {
        variant: 'standard',
        kind: 'end',
        state: { selected },
        status: resolveNodePartStatus(runtime?.status),
      })}
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`node-card-${node.id}`}
      title={t('nodes.end.title')}
      className={joinClassNames(
        'prometheon-node-card relative inline-flex h-[36px] items-center gap-1.5 rounded-full border bg-card px-3 text-xs font-medium text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected
          ? 'border-primary'
          : 'border-border hover:border-border-strong',
      )}
    >
      <Handle
        {...part('port', { variant: 'dot', kind: 'input', state: { disabled: true } })}
        type="target"
        position={Position.Left}
        id="visual-end-in"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !min-h-0 !min-w-0 !border !border-status-success/60 !bg-card"
      />
      <Icon name="square"
        className={joinClassNames(
          'h-3 w-3 shrink-0',
          isSucceeded ? 'text-status-success' : 'text-muted-foreground',
        )}
        aria-hidden="true"
      />
      <span>{node.label || 'End'}</span>
    </div>
  );
}

export const endNodePlugin: NodePlugin = {
  kind: 'End',
  get displayName(): string { return translate(getLocale(), 'nodes.end.kind'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.end'); },
  accentClass: 'border-status-success/40',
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
