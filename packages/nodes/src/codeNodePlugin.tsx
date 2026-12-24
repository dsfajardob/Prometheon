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
import { Badge, formatDataFieldsMark } from '@prometheon/ui';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell, isNodeCardDisabled, useZoomDetailTier } from './NodeCardShell';

const CODE_ACCENT_CLASS: string = 'border-status-accent/40 bg-status-accent/12 text-status-accent';
const DEFAULT_PYTHON_SCRIPT: string = 'import json, sys\npayload = json.load(sys.stdin)\nprint(json.dumps({"ok": True}))\n';
const CODE_GLYPH_ICON: ReactElement = <span className="font-mono text-[10px] font-bold leading-none">{'</>'}</span>;

function CodeNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const ports = codeNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const title = node.label.trim().length > 0 ? node.label : 'Code';

  if (!('Code' in node.kind)) {
    return (
      <NodeCardShell
        node={node} nodeId={node.id} title={title} kindLabel="Code" kindBadgeTone="accent"
        accentClass={CODE_ACCENT_CLASS} icon={CODE_GLYPH_ICON} selected={selected} runtime={runtime}
        disabled={isNodeCardDisabled(node)} zoomTier={zoomTier} inputs={ports.inputs} outputs={ports.outputs}
      >
        <p className="text-[11px] text-status-error">Mismatched node kind for Code plugin.</p>
      </NodeCardShell>
    );
  }

  const code = node.kind.Code;
  const isUnreviewed = code.reviewed === false;
  const outputStyle = getOutputKindBadgeStyle(code.output_kind);
  const dataFieldsMark =
    code.output_kind === 'Data' ? formatDataFieldsMark(code.data_fields) : null;
  const languageBadge = (
    <Badge tone="info" testId={`code-node-language-badge-${node.id}`} className="px-1.5 py-0 font-mono text-[11px]">
      {code.language}
    </Badge>
  );
  const outputPill = (
    <span
      data-testid={`code-node-output-pill-${node.id}`}
      title={`Produces ${outputStyle.label}`}
      className={joinClassNames('inline-flex items-center rounded-sm border px-1.5 py-0 font-mono text-[11px] font-medium leading-4 whitespace-nowrap', outputStyle.className)}
    >
      {code.output_kind.toLowerCase()}
    </span>
  );
  const outputHeaderGroup = (
    <span className="inline-flex items-center gap-1">
      {outputPill}
      {dataFieldsMark !== null ? (
        <span
          data-testid={`code-node-data-fields-mark-${node.id}`}
          {...(dataFieldsMark.title !== undefined ? { title: dataFieldsMark.title } : {})}
          className="text-[11px] leading-4 tabular-nums text-muted-foreground whitespace-nowrap"
        >
          {dataFieldsMark.label}
        </span>
      ) : null}
    </span>
  );

  return (
    <NodeCardShell
      node={node} nodeId={node.id} title={title} kindLabel="Code" kindBadgeTone="accent"
      accentClass={CODE_ACCENT_CLASS} icon={CODE_GLYPH_ICON} selected={selected} runtime={runtime}
      disabled={isNodeCardDisabled(node) || isUnreviewed} zoomTier={zoomTier}
      inputs={ports.inputs} outputs={ports.outputs} widthClass="w-[216px]" minHeightClass="min-h-[82px]"
      headerRight={outputHeaderGroup}
      middleSlot={<div className="flex flex-wrap items-center gap-1">{languageBadge}{outputPill}</div>}
    >
      <div className="flex flex-wrap items-center gap-1.5">
        {languageBadge}
        {isUnreviewed ? (
          <Badge tone="warning" testId={`code-node-unreviewed-badge-${node.id}`} className="px-1.5 py-0 text-[11px]">
            Unreviewed
          </Badge>
        ) : null}
        {code.writes_code === true ? (
          <Badge tone="neutral" testId={`code-node-writes-code-badge-${node.id}`} className="px-1.5 py-0 text-[11px]">
            writes code
          </Badge>
        ) : null}
      </div>
    </NodeCardShell>
  );
}

export const codeNodePlugin: NodePlugin = {
  kind: 'Code',
  displayName: 'Code',
  description: 'Runs a local Python or Shell script over workspace and stdin JSON.',
  accentClass: CODE_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      Code: { language: 'Python', script: DEFAULT_PYTHON_SCRIPT, output_kind: 'Text', writes_code: false, timeout_secs: 300, env_names: [], reviewed: true },
    };
    const ports = createDefaultPortsForKind(kind);
    return { id, label: 'Code', position, kind, inputs: ports.inputs, outputs: ports.outputs };
  },
  getPorts(node: FlowNode): { readonly inputs: readonly PortSchema[]; readonly outputs: readonly PortSchema[] } {
    if (node.inputs.length === 0 && node.outputs.length === 0) return createDefaultPortsForKind(node.kind);
    return { inputs: node.inputs, outputs: node.outputs };
  },
  CardComponent: CodeNodeCard,
};
