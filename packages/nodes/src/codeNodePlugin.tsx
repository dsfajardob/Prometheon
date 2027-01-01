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
import {
  Badge, codeLatencyText, codeProgramFile, codeRunnerLabel, effectiveCodeRunner, formatDataFieldsMark, getLocale, joinClassNames, translate,
  useI18n, useLiveClock,
} from '@prometheon/ui';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { NodeCardShell, isNodeCardDisabled, useZoomDetailTier } from './NodeCardShell';

const CODE_ACCENT_CLASS: string = 'border-status-accent/40 bg-status-accent/12 text-status-accent';
const DEFAULT_PYTHON_SCRIPT: string = 'import json, sys\npayload = json.load(sys.stdin)\nprint(json.dumps({"ok": True}))\n';
const CODE_GLYPH_ICON: ReactElement = <span className="font-mono text-3xs font-bold leading-none">{'</>'}</span>;

/** The card's time line: the run's clock and the usual time here, or when the node is stopped. */
function CodeLatencyLine(props: {
  readonly nodeId: NodeId;
  readonly runtime: NodeCardProps['runtime'];
  readonly timing: NodeCardProps['codeTiming'];
  readonly timeoutSecs: number;
}): ReactElement {
  const { nodeId, runtime, timing, timeoutSecs } = props;
  const { locale } = useI18n();
  const running = runtime?.status === 'Running';
  const nowMs = useLiveClock(running);
  const text = codeLatencyText({
    status: runtime?.status ?? null,
    startedAtMs: runtime?.startedAtMs ?? null,
    nowMs,
    round: Math.max(1, runtime?.iteration ?? 1),
    maxRounds: timing?.maxRounds ?? null,
    lastMs: runtime?.lastMs ?? null,
    typicalMs: timing?.typicalMs,
    timeoutSecs,
  }, { sayRound: false, locale });
  return (
    <p data-testid={`code-node-latency-${nodeId}`} className="truncate text-2xs leading-4 tabular-nums text-muted-foreground">
      {text}
    </p>
  );
}

function CodeNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot, codeTiming } = props;
  const { t } = useI18n();
  const ports = codeNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const title = node.label.trim().length > 0 ? node.label : t('nodes.code.kind');

  if (!('Code' in node.kind)) {
    return (
      <NodeCardShell
        node={node} nodeId={node.id} title={title} kindLabel={t('nodes.code.kind')} kindBadgeTone="accent"
        accentClass={CODE_ACCENT_CLASS} icon={CODE_GLYPH_ICON} selected={selected} runtime={runtime}
        disabled={isNodeCardDisabled(node)} zoomTier={zoomTier} inputs={ports.inputs} outputs={ports.outputs}
      >
        <p className="text-2xs text-status-error">Mismatched node kind for Code plugin.</p>
      </NodeCardShell>
    );
  }

  const code = node.kind.Code;
  const isUnreviewed = code.reviewed === false;
  const outputStyle = getOutputKindBadgeStyle(code.output_kind);
  const dataFieldsMark =
    code.output_kind === 'Data' ? formatDataFieldsMark(code.data_fields) : null;
  const programFile = codeProgramFile(code.program);
  const runnerBadge = (
    <Badge tone="info" testId={`code-node-runner-badge-${node.id}`} className="px-1.5 py-0 text-2xs">
      {codeRunnerLabel(effectiveCodeRunner(code.program?.runner, code.language))}
    </Badge>
  );
  const outputPill = (
    <span
      data-testid={`code-node-output-pill-${node.id}`}
      title={t('nodes.agent.produces', { kind: outputStyle.label })}
      className={joinClassNames('inline-flex items-center rounded-sm border px-1.5 py-0 font-mono text-2xs font-medium leading-4 whitespace-nowrap', outputStyle.className)}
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
          className="text-2xs leading-4 tabular-nums text-muted-foreground whitespace-nowrap"
        >
          {dataFieldsMark.label}
        </span>
      ) : null}
    </span>
  );

  return (
    <NodeCardShell
      node={node} nodeId={node.id} title={title} kindLabel={t('nodes.code.kind')} kindBadgeTone="accent"
      accentClass={CODE_ACCENT_CLASS} icon={CODE_GLYPH_ICON} selected={selected} runtime={runtime}
      disabled={isNodeCardDisabled(node) || isUnreviewed} zoomTier={zoomTier}
      inputs={ports.inputs} outputs={ports.outputs} widthClass="w-[216px]" minHeightClass="min-h-[82px]"
      headerRight={outputHeaderGroup}
      footerSlot={footerSlot}
      middleSlot={<div className="flex flex-wrap items-center gap-1">{runnerBadge}{outputPill}</div>}
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <span
          data-testid={`code-node-program-${node.id}`}
          title={programFile ?? undefined}
          className={joinClassNames('min-w-0 flex-1 truncate text-2xs leading-4', programFile !== null ? 'font-mono text-foreground' : 'text-muted-foreground')}
        >
          {programFile ?? t('nodes.code.writtenHere')}
        </span>
        {runnerBadge}
      </div>
      {isUnreviewed || code.writes_code === true ? (
      <div className="mt-1 flex flex-wrap items-center gap-1.5">
        {isUnreviewed ? (
          <Badge tone="warning" testId={`code-node-unreviewed-badge-${node.id}`} className="px-1.5 py-0 text-2xs">
            {t('nodes.code.unreviewed')}
          </Badge>
        ) : null}
        {code.writes_code === true ? (
          <Badge tone="neutral" testId={`code-node-writes-code-badge-${node.id}`} className="px-1.5 py-0 text-2xs">
            {t('nodes.code.writesCode')}
          </Badge>
        ) : null}
      </div>
      ) : null}
      <CodeLatencyLine nodeId={node.id} runtime={runtime} timing={codeTiming} timeoutSecs={code.timeout_secs ?? 300} />
    </NodeCardShell>
  );
}

export const codeNodePlugin: NodePlugin = {
  kind: 'Code',
  get displayName(): string { return translate(getLocale(), 'nodes.code.kind'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.code'); },
  accentClass: CODE_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      // Python text started with `python3`, so a new node runs without `uv`.
      Code: { language: 'Python', script: DEFAULT_PYTHON_SCRIPT, output_kind: 'Text', writes_code: false, timeout_secs: 300, env_names: [], reviewed: true, program: { runner: 'Python' } },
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
