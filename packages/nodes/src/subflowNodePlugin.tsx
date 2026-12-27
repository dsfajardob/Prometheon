import { createContext, useContext } from 'react';
import type { Context, ReactElement } from 'react';
import { createDefaultPortsForKind, previewSubflowInput } from '@prometheon/contracts';
import type {
  DataFieldDef, FlowContextSnapshot, FlowGraph, FlowId, FlowNode, NodeCardProps, NodeId, NodeKind, NodePlugin, NodePosition, PortSchema,
} from '@prometheon/contracts';
import { Badge, getLocale, translate, useI18n } from '@prometheon/ui';
import { Workflow } from 'lucide-react';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell, isNodeCardDisabled, useZoomDetailTier } from './NodeCardShell';

const SUBFLOW_ACCENT_CLASS: string = 'border-primary/40 bg-primary/10 text-primary';
const SUBFLOW_ICON: ReactElement = <Workflow className="size-3.5" aria-hidden="true" />;

/** What the flow editor knows about the flow steps of the flow it shows; without it a card shows neither. */
export interface SubflowCardInfo {
  readonly graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>;
  /** What the nodes returned in the last run; null while nothing ran. */
  readonly snapshot: FlowContextSnapshot | null;
  /** What each flow a step runs takes, by flow id, once read. */
  readonly takes: ReadonlyMap<FlowId, readonly DataFieldDef[]>;
}

export const SubflowCardContext: Context<SubflowCardInfo | null> = createContext<SubflowCardInfo | null>(null);

/** "latest" for a flow step that runs its flow as it is when the session starts, else "vN". */
export function subflowVersionLabel(pinnedVersion: number | null | undefined): string {
  return pinnedVersion == null ? translate(getLocale(), 'nodes.subflow.latest') : `v${String(pinnedVersion)}`;
}

function SubFlowNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot } = props;
  const { t } = useI18n();
  const ports = subflowNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const info = useContext(SubflowCardContext);
  const title = node.label.trim().length > 0 ? node.label : t('glossary.flow.label');
  const shell = {
    node, nodeId: node.id, title, kindLabel: t('glossary.flow.label'), kindBadgeTone: 'info', accentClass: SUBFLOW_ACCENT_CLASS, icon: SUBFLOW_ICON,
    selected, runtime, disabled: isNodeCardDisabled(node), zoomTier, inputs: ports.inputs, outputs: ports.outputs, footerSlot,
  } as const;
  if (!('SubFlow' in node.kind)) {
    return <NodeCardShell {...shell}><p className="text-[11px] text-status-error">Mismatched node kind for the flow step.</p></NodeCardShell>;
  }
  const step = node.kind.SubFlow;
  const handed = new Set((step.given_bindings ?? []).map((given) => given.name));
  // A pinned step keeps the takes of its version, which the editor does not read.
  const missing = step.pinned_version == null
    ? (info?.takes.get(step.flow_id) ?? []).filter((take) => take.required === true && !handed.has(take.name)).map((take) => take.name)
    : [];
  const preview = info?.snapshot != null && zoomTier === 'near' ? previewSubflowInput(info.graph, node.id, info.snapshot, isNodeCardDisabled).trim() : '';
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
            {t('nodes.stepPrefix', { step: turnId })}
          </Badge>
        ) : null}
        {missing.length > 0 ? (
          <Badge tone="warning" testId={`subflow-node-missing-given-${node.id}`} title={t('nodes.subflow.needsHint')} className="px-1.5 py-0 text-[11px]">
            {t('nodes.subflow.needs', { list: missing.join(', ') })}
          </Badge>
        ) : null}
      </div>
      {preview.length > 0 ? (
        <p data-testid={`subflow-node-input-preview-${node.id}`} title={preview} className="line-clamp-3 pt-1 font-mono text-[11px] leading-4 whitespace-pre-wrap text-muted-foreground">
          {preview}
        </p>
      ) : null}
      {step.flow_id.trim().length === 0 ? (
        <p data-testid={`subflow-node-no-flow-${node.id}`} className="pt-1 text-status-warning">{t('nodes.subflow.chooseFlow')}</p>
      ) : null}
    </NodeCardShell>
  );
}

export const subflowNodePlugin: NodePlugin = {
  kind: 'SubFlow',
  get displayName(): string { return translate(getLocale(), 'glossary.flow.label'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.subflow'); },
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
