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
import { Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { resolveNodePartStatus } from './NodeCardShell';

function StartNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const { t } = useI18n();
  const isSucceeded = runtime?.status === 'Succeeded';

  return (
    <div
      {...part('node-card', {
        variant: 'standard',
        kind: 'start',
        state: { selected },
        status: resolveNodePartStatus(runtime?.status),
      })}
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-testid={`node-card-${node.id}`}
      title={t('nodes.start.title')}
      className={joinClassNames(
        'prometheon-node-card relative inline-flex h-[36px] items-center gap-1.5 rounded-full border bg-card px-3 text-xs font-medium text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected
          ? 'border-primary'
          : 'border-border hover:border-border-strong',
      )}
    >
      <Icon name="play"
        className={joinClassNames(
          'h-3 w-3 shrink-0',
          isSucceeded ? 'text-status-success' : 'text-muted-foreground',
        )}
        aria-hidden="true"
      />
      <span>{node.label || 'Start'}</span>
      <Handle
        {...part('port', { variant: 'dot', kind: 'output' })}
        type="source"
        position={Position.Right}
        id={CANONICAL_PORTS.START_OUT}
        data-port-type="Json"
        data-port-direction="Output"
        data-port-node-id={node.id}
        data-port-id={CANONICAL_PORTS.START_OUT}
        className="prometheon-port-handle !pointer-events-auto"
      />
    </div>
  );
}

function StartNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;
  const { t } = useI18n();

  return (
    <div className="space-y-2">
      <label
        htmlFor={`start-label-${node.id}`}
        className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
      >
        {t('nodes.start.label')}
      </label>
      <input
        {...part('field', { size: 'md' })}
        id={`start-label-${node.id}`}
        data-testid={`start-node-label-input-${node.id}`}
        type="text"
        value={node.label}
        onChange={(event) => {
          onChange({
            ...node,
            label: event.target.value,
          });
        }}
        placeholder={t('nodes.start.kind')}
        className="w-full rounded-md border border-input bg-muted px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
      />
    </div>
  );
}

export const startNodePlugin: NodePlugin = {
  kind: 'Start',
  get displayName(): string { return translate(getLocale(), 'nodes.start.kind'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.start'); },
  accentClass: 'border-border',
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
  ConfigEditorComponent: StartNodeConfigEditor,
};
