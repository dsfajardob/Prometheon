import { memo, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import { describeNodeAgent } from '@prometheon/contracts';
import type { FlowTurnDef, OutputKind } from '@prometheon/contracts';
import {
  LOOP_PACKAGE_MIN_HEIGHT,
  LOOP_PACKAGE_MIN_WIDTH,
  TURN_GROUP_PAD_TOP,
  formatFlowStepOutputBadge,
  isAutoGate,
  isFlowNodeDisabled,
  selectNodeRuntime,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type { FlowStepOutputSpec } from '@prometheon/domain';
import {
  LoopPackageContainer,
  SubFlowFrameFlowNodeView,
  SubFlowInnerFlowNodeView,
  TurnGroupContainer,
} from '@prometheon/nodes';
import {
  Badge,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import { BaseEdge, Handle, Position } from '@xyflow/react';
import type { EdgeProps, EdgeTypes, NodeProps, NodeTypes } from '@xyflow/react';
import { FLOW_EDGE_RENDERERS } from '../FlowEdgeRenderers';
import { useGraphSkin } from '../graphSkin';
import { useStepHoverStore } from '../stepHoverStore';
import type {
  PrometheonInputsGroupFlowNode,
  PrometheonLoopPackageFlowNode,
  PrometheonStandardFlowNode,
  PrometheonTurnGroupFlowNode,
  PrometheonVisualLoopRouterFlowNode,
} from '../flowCanvasTypes';
import { num, resolveHeatRingClass, say } from './flowCanvasConstants';
import { isWorkspaceInputNode } from './flowCanvasConsultAndWireless';
import {
  AgentCanTalkFooter,
  AgentDataInputsFooter,
  InputDataFeedsFooter,
} from './FlowCanvasNodeFooters';

const PrometheonCanvasNode: ComponentType<
  NodeProps<PrometheonStandardFlowNode>
> = memo(function PrometheonCanvasNodeInner(
  props: NodeProps<PrometheonStandardFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data, selected } = props;
  const resolvedInstanceId = data.instanceId ?? data.flowNode.id;
  const alsoInTitles = data.alsoInStepTitles ?? [];
  const runtime = useRunTelemetryStore(
    selectNodeRuntime(data.logicalNodeId ?? data.flowNode.id),
  );
  const plugin = data.registry.getNodePlugin(data.flowNode.kind);
  const CardComponent = plugin.CardComponent;
  const heatMode = data.heatMode ?? 'none';
  const heatRingClass = resolveHeatRingClass(heatMode, runtime);
  const isSameAgentHighlighted = data.isSameAgentHighlighted === true;
  const sameAgentClass = isSameAgentHighlighted
    ? 'rounded-xl ring-1 ring-status-warning/60'
    : '';
  const isDisabled = isFlowNodeDisabled(data.flowNode);
  const disabledClass = isDisabled ? 'opacity-55 saturate-50' : '';
  const wrapperClass = cn(
    'relative',
    heatRingClass,
    sameAgentClass,
    disabledClass,
  );

  const isInputNode = 'Input' in data.flowNode.kind;
  const isWorkingAgentNode =
    ('Agent' in data.flowNode.kind || 'Harness' in data.flowNode.kind) &&
    (data.flowNode.ui_meta?.gate_role ?? null) === null;
  // A Code card takes values in like an agent (the ⇥ In chip) but never talks.
  const isCodeNode = 'Code' in data.flowNode.kind;
  const showAllDataWires = data.showAllDataWires === true;
  const openPopoverKind = data.openPopoverKind ?? null;
  const isConsultPopoverOpen = openPopoverKind === 'consult';
  const isDataInPopoverOpen = openPopoverKind === 'data-in';
  const isDataFeedsPopoverOpen = openPopoverKind === 'data-feeds';

  const consultPartners = data.consultPartners ?? [];
  const consultCandidates = data.consultCandidates ?? [];
  const wirelessDataInputs = data.wirelessDataInputs ?? [];
  const dataInputCandidates = data.dataInputCandidates ?? [];
  const dataFeeds = data.dataFeeds ?? [];
  const dataFeedCandidates = data.dataFeedCandidates ?? [];

  const showDataFeedsFooter =
    isInputNode &&
    !showAllDataWires &&
    (dataFeeds.length > 0 || selected || isDataFeedsPopoverOpen);
  const showDataInputsFooter =
    (isWorkingAgentNode || isCodeNode) &&
    !showAllDataWires &&
    (wirelessDataInputs.length > 0 || selected || isDataInPopoverOpen);
  const showCanTalkFooter =
    isWorkingAgentNode &&
    data.hideTalkLines !== true &&
    (consultPartners.length > 0 || selected || isConsultPopoverOpen);

  const nodeDisplayLabel = isWorkingAgentNode
    ? describeNodeAgent(data.flowNode, data.rosterAgents).title
    : data.flowNode.label;

  const footerSlot = showDataFeedsFooter ? (
    <InputDataFeedsFooter
      nodeId={data.flowNode.id}
      nodeLabel={data.flowNode.label}
      isWorkspace={isWorkspaceInputNode(data.flowNode)}
      feeds={dataFeeds}
      candidates={dataFeedCandidates}
      isOpen={isDataFeedsPopoverOpen}
      onOpenChange={data.onCardPopoverOpenChange}
      onFocusDataNode={data.onFocusDataNode}
    />
  ) : showDataInputsFooter || showCanTalkFooter ? (
    <div className="flex h-[16px] items-center justify-between gap-1.5">
      <div className="min-w-0 flex-1">
        {showDataInputsFooter ? (
          <AgentDataInputsFooter
            nodeId={data.flowNode.id}
            nodeLabel={nodeDisplayLabel}
            inputs={wirelessDataInputs}
            candidates={dataInputCandidates}
            isOpen={isDataInPopoverOpen}
            compact={showCanTalkFooter}
            onOpenChange={data.onCardPopoverOpenChange}
            onFocusDataNode={data.onFocusDataNode}
          />
        ) : null}
      </div>
      {showCanTalkFooter ? (
        <div className="shrink-0">
          <AgentCanTalkFooter
            nodeId={data.flowNode.id}
            nodeLabel={nodeDisplayLabel}
            partners={consultPartners}
            candidates={consultCandidates}
            isOpen={isConsultPopoverOpen}
            compact={showDataInputsFooter}
            onOpenChange={data.onCardPopoverOpenChange}
            onFocusPartner={data.onFocusConsultPartner}
          />
        </div>
      ) : null}
    </div>
  ) : undefined;

  return (
    <div
      data-heat-active={
        heatMode !== 'none'
          ? heatRingClass.length > 0
            ? 'true'
            : 'false'
          : undefined
      }
      data-same-agent-highlight={isSameAgentHighlighted ? 'true' : 'false'}
      data-disabled={isDisabled ? 'true' : undefined}
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      data-instance-id={resolvedInstanceId}
      data-zoom-tier={data.zoomTier ?? 'near'}
      className={wrapperClass}
    >
      {alsoInTitles.length > 0 ? (
        <div className="pointer-events-none absolute -top-2.5 left-2 z-20 max-w-[172px]">
          <Badge tone="warning" testId={`node-also-in-badge-${resolvedInstanceId}`} title={t('flowCanvas.alsoActive', { titles: alsoInTitles.join(', ') })} className="max-w-full truncate px-1.5 py-0">
            {t('flowCanvas.alsoIn', { titles: alsoInTitles.join(', ') })}
          </Badge>
        </div>
      ) : null}
      {isDisabled ? (
        <div className="pointer-events-none absolute -top-2 right-2 z-20">
          <Badge
            tone="neutral"
            testId={`canvas-node-disabled-badge-${data.flowNode.id}`}
            className="border-border bg-muted text-muted-foreground"
          >
            {t('flowCanvas.disabled')}
          </Badge>
        </div>
      ) : null}
      <Handle
        type="target"
        position={Position.Left}
        id="__visual_macro_in__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <CardComponent
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
        footerSlot={footerSlot}
        rosterAgents={data.rosterAgents}
        {...(isCodeNode ? { codeTiming: { maxRounds: data.loopMaxRounds ?? null } } : {})}
      />
      <Handle
        type="source"
        position={Position.Right}
        id="__visual_macro_out__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonLoopPackageNode: ComponentType<
  NodeProps<PrometheonLoopPackageFlowNode>
> = memo(function PrometheonLoopPackageNodeInner(
  props: NodeProps<PrometheonLoopPackageFlowNode>,
): ReactElement {
  const { data, selected } = props;
  const runtime = useRunTelemetryStore(selectNodeRuntime(data.flowNode.id));

  return (
    <div
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="h-full w-full"
    >
      <LoopPackageContainer
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
        packagedStepCount={data.packagedStepCount}
        subflowMemberCount={data.subflowMemberCount}
        minWidth={LOOP_PACKAGE_MIN_WIDTH}
        minHeight={LOOP_PACKAGE_MIN_HEIGHT}
        onAddStepInsideLoop={data.onAddStepInsideLoop}
      />
    </div>
  );
});

const STEP_OUTPUT_KINDS: readonly OutputKind[] = [
  'Text',
  'Cards',
  'Code',
  'Verdict',
  'Asset',
  'Data',
  'Any',
];

interface StepOutputEditorPopoverProps {
  readonly turn: FlowTurnDef;
  readonly resolvedOutput: FlowStepOutputSpec;
  readonly isOpen: boolean;
  readonly onOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly onOpenStepPanel?: ((turnId: string) => void) | undefined;
}

function StepOutputEditorPopover(
  props: StepOutputEditorPopoverProps,
): ReactElement {
  const { t } = useI18n();
  const { turn, resolvedOutput, isOpen, onOpenChange, onOpenStepPanel } = props;
  const [nameDraft, setNameDraft] = useState<string>(resolvedOutput.name);
  const badgeText = formatFlowStepOutputBadge(resolvedOutput);
  const conversationTurns = turn.conversation_turns ?? null;

  const commitOutputName = (raw: string): void => {
    const trimmed = raw.trim();
    useFlowGraphStore.getState().updateFlowStep(turn.id, {
      output_name: trimmed.length > 0 ? trimmed : resolvedOutput.name,
      output_kind: resolvedOutput.kind,
    });
  };

  return (
    <div
      className="nodrag nopan pointer-events-auto"
      onMouseDown={(event): void => {
        event.stopPropagation();
      }}
      onClick={(event): void => {
        event.stopPropagation();
      }}
    >
      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          if (nextOpen) {
            setNameDraft(resolvedOutput.name);
          }
          onOpenChange?.(turn.id, nextOpen);
        }}
      >
        <PopoverTrigger
          testId={`step-output-trigger-${turn.id}`}
          ariaLabel={t('flowCanvas.configureOutput', { step: turn.title })}
          className="!border-0 !bg-transparent !shadow-none h-[18px] gap-1.5 px-1.5 font-mono text-3xs font-medium leading-none text-foreground/80 transition-colors hover:!bg-card/80 hover:text-primary"
        >
          <span className="font-sans text-3xs font-normal text-muted-foreground">
            {t('flowCanvas.out')}
          </span>
          <span
            title={badgeText}
            className="inline-flex max-w-[164px] min-w-0 items-center"
          >
            <span className="min-w-0 truncate">{resolvedOutput.name}</span>
            <span aria-hidden="true" className="shrink-0 px-1">
              {' · '}
            </span>
            <span className="shrink-0 whitespace-nowrap">
              {resolvedOutput.kind}
            </span>
          </span>
          <span aria-hidden="true" className="text-muted-foreground">
            →
          </span>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          testId={`step-output-popover-${turn.id}`}
          className="z-50 w-64 space-y-2.5 rounded-xl p-2.5"
        >
          <div className="flex items-start justify-between gap-2 border-b border-border pb-1.5">
            <div className="min-w-0">
              <div className="truncate text-2xs font-semibold text-popover-foreground">
                {t('flowCanvas.stepOutput', { step: turn.title })}
              </div>
              <div className="text-3xs text-muted-foreground">
                {t('flowCanvas.outputHint')}
              </div>
            </div>
            {onOpenStepPanel !== undefined ? (
              <button
                type="button"
                {...part('button', { variant: 'link', size: 'xs' })}
                data-testid={`step-output-open-panel-${turn.id}`}
                onClick={(): void => {
                  onOpenChange?.(turn.id, false);
                  onOpenStepPanel(turn.id);
                }}
                className="shrink-0 cursor-pointer rounded-sm px-1.5 py-0.5 text-3xs font-medium text-primary transition-colors hover:bg-primary/12"
              >
                Panel →
              </button>
            ) : null}
          </div>

          <div className="space-y-1">
            <label
              htmlFor={`step-output-name-${turn.id}`}
              className="block text-3xs font-semibold uppercase tracking-wider text-muted-foreground"
            >
              {t('flowCanvas.outputName')}
            </label>
            <input
              id={`step-output-name-${turn.id}`}
              type="text"
              {...part('field', { size: 'sm' })}
              data-testid={`step-output-name-input-${turn.id}`}
              value={nameDraft}
              onChange={(event): void => {
                setNameDraft(event.currentTarget.value);
              }}
              onBlur={(): void => {
                commitOutputName(nameDraft);
              }}
              onKeyDown={(event): void => {
                event.stopPropagation();
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitOutputName(nameDraft);
                  onOpenChange?.(turn.id, false);
                }
              }}
              placeholder="e.g. spec, cards, implementation"
              className="h-7 w-full rounded-md border border-input bg-background px-2 font-mono text-2xs text-foreground focus:border-ring focus:outline-none"
            />
          </div>

          <div className="space-y-1">
            <div className="text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
              {t('flowCanvas.outputType')}
            </div>
            <div className="flex flex-wrap gap-1">
              {STEP_OUTPUT_KINDS.map((kind) => {
                const selected = resolvedOutput.kind === kind;
                return (
                  <button
                    key={kind}
                    type="button"
                    {...part('chip', { tone: 'neutral', state: { pressed: selected } })}
                    data-testid={`step-output-kind-${turn.id}-${kind}`}
                    aria-pressed={selected}
                    onClick={(): void => {
                      useFlowGraphStore.getState().updateFlowStep(turn.id, {
                        output_name:
                          nameDraft.trim().length > 0
                            ? nameDraft.trim()
                            : resolvedOutput.name,
                        output_kind: kind,
                      });
                    }}
                    className={cn(
                      'cursor-pointer rounded-md border px-2 py-0.5 font-mono text-3xs font-medium transition-colors',
                      selected
                        ? 'border-primary bg-primary/15 text-primary'
                        : 'border-border bg-secondary text-secondary-foreground hover:border-border-strong hover:bg-accent',
                    )}
                  >
                    {kind}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="space-y-1 border-t border-border pt-2">
            <div className="flex items-center justify-between gap-2">
              <label
                htmlFor={`step-conv-turns-${turn.id}`}
                className="text-3xs font-semibold uppercase tracking-wider text-muted-foreground"
              >
                {t('flowCanvas.conversationTurns')}
              </label>
              <span className="text-3xs text-muted-foreground">
                Multi-agent talk
              </span>
            </div>
            <input
              id={`step-conv-turns-${turn.id}`}
              type="number"
              {...part('field', { size: 'sm' })}
              min={0}
              max={20}
              data-testid={`step-conversation-turns-input-${turn.id}`}
              value={conversationTurns !== null ? String(conversationTurns) : ''}
              placeholder={t('flowCanvas.singlePass')}
              onChange={(event): void => {
                const raw = event.currentTarget.value.trim();
                const parsed = raw.length > 0 ? Number(raw) : 0;
                useFlowGraphStore.getState().updateFlowStep(turn.id, {
                  conversation_turns:
                    Number.isFinite(parsed) && parsed >= 1
                      ? Math.floor(parsed)
                      : null,
                });
              }}
              onKeyDown={(event): void => {
                event.stopPropagation();
              }}
              className="h-7 w-full rounded-md border border-input bg-background px-2 font-mono text-2xs tabular-nums text-foreground focus:border-ring focus:outline-none"
            />
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

const PrometheonTurnGroupNode: ComponentType<
  NodeProps<PrometheonTurnGroupFlowNode>
> = memo(function PrometheonTurnGroupNodeInner(
  props: NodeProps<PrometheonTurnGroupFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data } = props;
  const {
    layout,
    active,
    isDropTarget = false,
    stepOutputSpec,
    conversationBadgeLabel,
    isOutputPopoverOpen = false,
    onOutputPopoverOpenChange,
    consultAgentNames,
    onSelectTurn,
    onAddAgentToTurn,
    addAgentDisabled,
    onRenameTurn,
  } = data;
  const resolvedConsultNames = consultAgentNames ?? layout.consultAgentNames;
  // Only this frame re-renders when its step is pointed at in the Step DAG timeline.
  const isPointedAtInTimeline = useStepHoverStore(
    (state) => state.hoveredStepId === layout.turn.id,
  );
  // The flow's default YOLO switches decide this step's gate without the user.
  const gateKind = layout.turn.gate?.kind ?? null;
  const autoGate = useFlowGraphStore(
    (state) => isAutoGate(gateKind, state.flowUiMeta?.default_yolo),
  );

  const outputSlot =
    stepOutputSpec !== undefined ? (
      <StepOutputEditorPopover
        turn={layout.turn}
        resolvedOutput={stepOutputSpec}
        isOpen={isOutputPopoverOpen}
        onOpenChange={onOutputPopoverOpenChange}
        onOpenStepPanel={onSelectTurn}
      />
    ) : undefined;

  return (
    <div
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="relative"
      style={{
        width: `${String(layout.width)}px`,
        height: `${String(layout.height)}px`,
      }}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="turn-entry"
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
      <TurnGroupContainer
        turn={layout.turn}
        tone={layout.tone}
        width={layout.width}
        height={layout.height}
        bodyTop={TURN_GROUP_PAD_TOP}
        memberCount={layout.memberNodeIds.length}
        conversationBadgeLabel={conversationBadgeLabel}
        outputSlot={outputSlot}
        consultAgentNames={[]}
        active={active}
        highlighted={isPointedAtInTimeline}
        isDropTarget={isDropTarget}
        onSelectTurn={onSelectTurn}
        onAddAgentToTurn={onAddAgentToTurn}
        addAgentDisabled={addAgentDisabled}
        onRenameTurn={onRenameTurn}
      />
      {autoGate && gateKind !== null ? (
        <span
          data-testid={`flow-step-auto-gate-${layout.turn.id}`}
          data-gate-kind={gateKind}
          title={t('flowCanvas.yoloGate')}
          className="pointer-events-none absolute top-1/2 -right-3 flex -translate-y-1/2 flex-col items-center gap-0.5"
        >
          <span aria-hidden="true" className="size-3 rotate-45 rounded-xs border border-status-warning bg-status-warning/25" />
          <span
            {...part('badge', { variant: 'secondary', tone: 'warning' })}
            className="rounded-sm bg-popover/90 px-1 text-4xs font-medium text-status-warning"
          >
            {t('flowCanvas.auto')}
          </span>
        </span>
      ) : null}
      {resolvedConsultNames.length > 0 ? (
        <div
          data-testid={`turn-group-consults-${layout.turn.id}`}
          className="sr-only"
        >
          {resolvedConsultNames.join(', ')}
        </div>
      ) : null}
      <Handle
        type="source"
        position={Position.Right}
        id="turn-exit"
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonInputsGroupNode: ComponentType<
  NodeProps<PrometheonInputsGroupFlowNode>
> = memo(function PrometheonInputsGroupNodeInner(
  props: NodeProps<PrometheonInputsGroupFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data } = props;
  const { width, height, inputCount } = data;

  return (
    <div
      {...part('step-frame', { variant: 'plain' })}
      data-testid="flow-entry-inputs-container"
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      style={{
        width: `${String(width)}px`,
        height: `${String(height)}px`,
      }}
      className="pointer-events-none relative flex select-none flex-col justify-between rounded-2xl border border-dashed border-border-strong bg-muted/45 px-3 py-2 backdrop-blur-xs"
    >
      <Handle
        type="target"
        position={Position.Left}
        id="inputs-entry"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-xs font-semibold leading-4 text-foreground">
          <Icon name="file-input"
            className="h-3.5 w-3.5 shrink-0 text-status-running"
            aria-hidden="true"
          />
          <span>{t('flowCanvas.inputs')}</span>
        </span>
        <span className="font-mono text-3xs leading-4 tabular-nums text-muted-foreground">
          {t(inputCount === 1 ? 'flowCanvas.sources.one' : 'flowCanvas.sources.other', { n: num(inputCount) })}
        </span>
      </div>
      <Handle
        type="source"
        position={Position.Right}
        id="inputs-exit"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonVisualLoopRouterNode: ComponentType<
  NodeProps<PrometheonVisualLoopRouterFlowNode>
> = memo(function PrometheonVisualLoopRouterNodeInner(
  props: NodeProps<PrometheonVisualLoopRouterFlowNode>,
): ReactElement {
  const { data } = props;

  return (
    <div
      {...part('node-card', { variant: 'standard', kind: 'gate' })}
      data-testid={`visual-loop-router-${data.loopNodeId}`}
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="relative flex h-[34px] w-[104px] cursor-pointer items-center justify-center rounded-lg border border-border-strong bg-card px-2.5 py-1 text-2xs font-medium whitespace-nowrap text-card-foreground shadow-xs transition-colors hover:border-primary/60 hover:bg-accent"
    >
      <Handle
        type="target"
        position={Position.Left}
        id="router-in"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <span>{say('flowCanvas.router')}</span>
      <Handle
        type="target"
        position={Position.Bottom}
        id="router-feedback"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <Handle
        type="source"
        position={Position.Right}
        id="router-out"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonLoopBackEdge: ComponentType<EdgeProps> = memo(
  function PrometheonLoopBackEdgeInner(props: EdgeProps): ReactElement {
    const { sourceX, sourceY, targetX, targetY, style, markerEnd, data } = props;
    const rawRailY =
      typeof data === 'object' &&
      data !== null &&
      'returnRailY' in data &&
      typeof data['returnRailY'] === 'number'
        ? data['returnRailY']
        : undefined;
    const railY = Math.max(
      sourceY + 18,
      targetY + 18,
      rawRailY ?? Math.max(sourceY, targetY) + 72,
    );
    const rightX = sourceX + 14;
    const radius = useGraphSkin().corners.loopRail;
    const path = [
      `M ${String(sourceX)} ${String(sourceY)}`,
      `L ${String(rightX - radius)} ${String(sourceY)}`,
      `Q ${String(rightX)} ${String(sourceY)} ${String(rightX)} ${String(sourceY + radius)}`,
      `L ${String(rightX)} ${String(railY - radius)}`,
      `Q ${String(rightX)} ${String(railY)} ${String(rightX - radius)} ${String(railY)}`,
      `L ${String(targetX + radius)} ${String(railY)}`,
      `Q ${String(targetX)} ${String(railY)} ${String(targetX)} ${String(railY - radius)}`,
      `L ${String(targetX)} ${String(targetY)}`,
    ].join(' ');
    return (
      <BaseEdge
        path={path}
        {...(style !== undefined ? { style } : {})}
        {...(markerEnd !== undefined ? { markerEnd } : {})}
      />
    );
  },
);

export const EDGE_TYPES: EdgeTypes = {
  'prometheon-loop-back': PrometheonLoopBackEdge,
  ...FLOW_EDGE_RENDERERS,
};

export const NODE_TYPES: NodeTypes = {
  'prometheon-node': PrometheonCanvasNode,
  'prometheon-loop-package': PrometheonLoopPackageNode,
  'prometheon-turn-group': PrometheonTurnGroupNode,
  'prometheon-inputs-group': PrometheonInputsGroupNode,
  'prometheon-visual-loop-router': PrometheonVisualLoopRouterNode,
  'prometheon-subflow-frame': SubFlowFrameFlowNodeView,
  'prometheon-subflow-inner': SubFlowInnerFlowNodeView,
};
