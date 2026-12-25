import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowNode, NodeCardProps, NodeId, NodeKind, NodePlugin, NodePosition, PortSchema } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';
import { Workflow } from 'lucide-react';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell, isNodeCardDisabled, useZoomDetailTier } from './NodeCardShell';

const SUBFLOW_ACCENT_CLASS: string = 'border-primary/40 bg-primary/10 text-primary';
const SUBFLOW_ICON: ReactElement = <Workflow className="size-3.5" aria-hidden="true" />;

/** "latest" for a flow step that runs its flow as it is when the session starts, else "vN". */
function subflowVersionLabel(pinnedVersion: number | null | undefined): string {
  return pinnedVersion == null ? 'latest' : `v${String(pinnedVersion)}`;
}

function SubFlowNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot } = props;
  const ports = subflowNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const title = node.label.trim().length > 0 ? node.label : 'Flow';
  const shell = {
    node, nodeId: node.id, title, kindLabel: 'Flow', kindBadgeTone: 'info', accentClass: SUBFLOW_ACCENT_CLASS, icon: SUBFLOW_ICON,
    selected, runtime, disabled: isNodeCardDisabled(node), zoomTier, inputs: ports.inputs, outputs: ports.outputs, footerSlot,
  } as const;
  if (!('SubFlow' in node.kind)) {
    return <NodeCardShell {...shell}><p className="text-[11px] text-status-error">Mismatched node kind for the flow step.</p></NodeCardShell>;
  }
  const step = node.kind.SubFlow;
  const outputStyle = getOutputKindBadgeStyle(step.output_kind);
  const turnId = node.ui_meta?.turn_id?.trim() ?? '';
  const outputPill = (
    <span
      data-testid={`subflow-node-output-pill-${node.id}`}
      title={`Returns ${outputStyle.label}`}
      className={joinClassNames('inline-flex items-center rounded-sm border px-1.5 py-0 font-mono text-[11px] font-medium leading-4 whitespace-nowrap', outputStyle.className)}
    >
      {step.output_kind.toLowerCase()}
    </span>
  );
  const versionBadge = (
    <Badge tone="neutral" testId={`subflow-node-version-badge-${node.id}`} className="px-1.5 py-0 font-mono text-[11px] tabular-nums">
      {subflowVersionLabel(step.pinned_version)}
    </Badge>
  );
  return (
    <NodeCardShell {...shell} headerRight={outputPill} middleSlot={<div className="flex items-center gap-1">{versionBadge}{outputPill}</div>}>
      <div className="flex flex-wrap items-center gap-1">
        {versionBadge}
        {turnId.length > 0 ? (
          <Badge variant="outline" testId={`subflow-node-step-badge-${node.id}`} className="max-w-32 truncate px-1.5 py-0 text-[11px]">
            {`Step: ${turnId}`}
          </Badge>
        ) : null}
      </div>
      {step.flow_id.trim().length === 0 ? (
        <p data-testid={`subflow-node-no-flow-${node.id}`} className="pt-1 text-status-warning">Choose a flow to run</p>
      ) : null}
    </NodeCardShell>
  );
}

export const subflowNodePlugin: NodePlugin = {
  kind: 'SubFlow',
  displayName: 'Flow',
  description: 'Runs another flow as one step and returns what it returned.',
  accentClass: SUBFLOW_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = { SubFlow: { flow_id: '', output_kind: 'Any' } };
    const ports = createDefaultPortsForKind(kind);
    return { id, label: 'Flow', position, kind, inputs: ports.inputs, outputs: ports.outputs };
  },
  getPorts(node: FlowNode): { readonly inputs: readonly PortSchema[]; readonly outputs: readonly PortSchema[] } {
    if (node.inputs.length === 0 && node.outputs.length === 0) return createDefaultPortsForKind(node.kind);
    return { inputs: node.inputs, outputs: node.outputs };
  },
  CardComponent: SubFlowNodeCard,
};
