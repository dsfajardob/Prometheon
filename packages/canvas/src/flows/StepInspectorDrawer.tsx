import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { describeNodeAgent } from '@prometheon/contracts';
import type {
  AgentProfile,
  DisabledNodeEffect,
  FlowEdge,
  FlowNode,
  FlowNodeTurnTask,
  FlowTurnDef,
  HandoffMode,
  NodeId,
  OutputKind,
} from '@prometheon/contracts';
import {
  createOverridesApiClient,
  formatFlowStepOutputBadge,
  isFlowNodeDisabled,
  resolveFlowStepOutputSpec,
  useFlowGraphStore,
} from '@prometheon/domain';
import type { OverridesApiClient } from '@prometheon/domain';
import { Badge, Button, DrawerShell, Input, ToggleGroup, ToggleGroupItem, cn } from '@prometheon/ui';
import {
  ArrowDownRight,
  ArrowRight,
  Bot,
  FileInput,
  MessageCircle,
  Plus,
  Power,
  Repeat,
  Trash2,
} from 'lucide-react';
import { DisableImpactConfirmModal } from './DisableImpactConfirmModal';
import { QuestionPolicyField } from './FlowDefaultPinsDialog';

const STEP_OUTPUT_KIND_OPTIONS: readonly OutputKind[] = [
  'Text',
  'Cards',
  'Code',
  'Verdict',
  'Asset',
  'Data',
  'Any',
];

export interface StepInspectorDrawerProps {
  readonly step: FlowTurnDef;
  readonly orderedSteps: readonly FlowTurnDef[];
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly rosterAgents: readonly AgentProfile[];
  readonly onClose: () => void;
  readonly onSelectStep: (stepId: string) => void;
  readonly onSelectNode: (nodeId: NodeId) => void;
  readonly onAddAgentToStep: (stepId: string, agent?: AgentProfile) => void;
  readonly onDeleteStep: (stepId: string) => void;
  readonly overridesClient?: OverridesApiClient | undefined;
}

interface UpstreamDataSourceRow {
  readonly key: string;
  readonly label: string;
  readonly kindLabel: string;
  readonly provenanceLabel: string;
  readonly isStepOutput: boolean;
  readonly targetStepId: string | null;
  readonly targetNodeId: NodeId;
  readonly edgeIds: string[];
  readonly handoffMode: HandoffMode;
}

export function StepInspectorDrawer(
  props: StepInspectorDrawerProps,
): ReactElement {
  const {
    step,
    orderedSteps,
    nodes,
    edges,
    rosterAgents,
    onClose,
    onSelectStep,
    onSelectNode,
    onAddAgentToStep,
    onDeleteStep,
  } = props;

  const stepIndex = useMemo<number>(() => {
    const idx = orderedSteps.findIndex((entry) => entry.id === step.id);
    return idx >= 0 ? idx + 1 : step.order_index;
  }, [orderedSteps, step.id, step.order_index]);

  const memberNodes = useMemo<readonly FlowNode[]>(
    () =>
      nodes.filter(
        (node) =>
          !('Start' in node.kind) &&
          !('End' in node.kind) &&
          (node.ui_meta?.turn_id === step.id ||
            (node.ui_meta?.turn_tasks ?? []).some(
              (task) => task.turn_id === step.id,
            )),
      ),
    [nodes, step.id],
  );

  const loopNodes = useMemo<readonly FlowNode[]>(
    () => memberNodes.filter((node) => 'LoopController' in node.kind),
    [memberNodes],
  );

  const workingMemberNodes = useMemo<readonly FlowNode[]>(
    () => memberNodes.filter((node) => !('LoopController' in node.kind)),
    [memberNodes],
  );

  const resolvedOutput = useMemo(
    () => resolveFlowStepOutputSpec(step, memberNodes, rosterAgents),
    [step, memberNodes, rosterAgents],
  );

  const [trackedStepId, setTrackedStepId] = useState<string>(step.id);
  const [titleDraft, setTitleDraft] = useState<string>(step.title);
  const [descriptionDraft, setDescriptionDraft] = useState<string>(
    step.description,
  );
  const [outputNameDraft, setOutputNameDraft] = useState<string>(
    resolvedOutput.name,
  );
  const [pendingDisableNodeId, setPendingDisableNodeId] =
    useState<NodeId | null>(null);
  const [disableConfirmState, setDisableConfirmState] = useState<{
    readonly nodeId: NodeId;
    readonly nodeLabel: string;
    readonly effects: readonly DisabledNodeEffect[];
  } | null>(null);
  const mountedRef = useRef<boolean>(true);
  const requestSeqRef = useRef<number>(0);

  const flowId = useFlowGraphStore((state) => state.flowId);
  const overridesClient = useMemo<OverridesApiClient>(
    () => props.overridesClient ?? createOverridesApiClient(''),
    [props.overridesClient],
  );

  useEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);

  if (trackedStepId !== step.id) {
    setTrackedStepId(step.id);
    setTitleDraft(step.title);
    setDescriptionDraft(step.description);
    setOutputNameDraft(resolvedOutput.name);
  }

  const upstreamSources = useMemo<readonly UpstreamDataSourceRow[]>(() => {
    const memberIdSet = new Set<NodeId>(memberNodes.map((node) => node.id));
    const nodeById = new Map<NodeId, FlowNode>();
    const membersByStepId = new Map<string, FlowNode[]>();
    for (const node of nodes) {
      nodeById.set(node.id, node);
      const tId = node.ui_meta?.turn_id;
      if (tId !== undefined && tId !== null && tId.length > 0) {
        const list = membersByStepId.get(tId);
        if (list === undefined) {
          membersByStepId.set(tId, [node]);
        } else {
          list.push(node);
        }
      }
    }
    const stepById = new Map<string, FlowTurnDef>();
    for (const item of orderedSteps) {
      stepById.set(item.id, item);
    }

    const seenKeys = new Set<string>();
    const rows: UpstreamDataSourceRow[] = [];

    for (const edge of edges) {
      if (
        edge.kind !== 'Forward' ||
        edge.interaction === 'Conversation' ||
        edge.interaction === 'NextRound' ||
        !memberIdSet.has(edge.target_node) ||
        memberIdSet.has(edge.source_node)
      ) {
        continue;
      }
      const sourceNode = nodeById.get(edge.source_node);
      if (
        sourceNode === undefined ||
        'Start' in sourceNode.kind ||
        'End' in sourceNode.kind
      ) {
        continue;
      }
      // Matches the prompt composer: older `full` / `data_only` edges pass the output through.
      const handoffMode: HandoffMode =
        edge.handoff_mode === 'pass_through' || edge.handoff_mode === 'full' || edge.handoff_mode === 'data_only' ? 'pass_through' : 'brief';
      const sourceStepId = sourceNode.ui_meta?.turn_id ?? null;
      if (
        sourceStepId !== null &&
        sourceStepId.length > 0 &&
        !('Input' in sourceNode.kind)
      ) {
        const upstreamStep = stepById.get(sourceStepId);
        if (upstreamStep !== undefined) {
          const dedupeKey = `step:${upstreamStep.id}`;
          if (seenKeys.has(dedupeKey)) {
            rows.find((row) => row.key === dedupeKey)?.edgeIds.push(edge.id);
            continue;
          }
          seenKeys.add(dedupeKey);
          const spec = resolveFlowStepOutputSpec(
            upstreamStep,
            membersByStepId.get(upstreamStep.id) ?? [],
            rosterAgents,
          );
          rows.push({
            key: dedupeKey,
            label: spec.name,
            kindLabel: spec.kind,
            provenanceLabel: upstreamStep.title,
            isStepOutput: true,
            targetStepId: upstreamStep.id,
            targetNodeId: sourceNode.id,
            edgeIds: [edge.id],
            handoffMode,
          });
          continue;
        }
      }

      const dedupeKey = `node:${sourceNode.id}`;
      if (seenKeys.has(dedupeKey)) {
        rows.find((row) => row.key === dedupeKey)?.edgeIds.push(edge.id);
        continue;
      }
      seenKeys.add(dedupeKey);
      const sourceAgent =
        'Input' in sourceNode.kind
          ? null
          : describeNodeAgent(sourceNode, rosterAgents);
      rows.push({
        key: dedupeKey,
        label: sourceAgent !== null ? sourceAgent.title : sourceNode.label,
        kindLabel:
          sourceAgent !== null
            ? sourceAgent.outputKind
            : (sourceNode.ui_meta?.input_media_kind ?? 'Text'),
        provenanceLabel: 'Entry input',
        isStepOutput: false,
        targetStepId: null,
        targetNodeId: sourceNode.id,
        edgeIds: [edge.id],
        handoffMode,
      });
    }

    return rows;
  }, [edges, memberNodes, nodes, orderedSteps, rosterAgents]);

  const conversationTurns = step.conversation_turns ?? null;
  const isConversationMode =
    conversationTurns !== null && conversationTurns >= 2;
  const outputSummary = formatFlowStepOutputBadge(resolvedOutput);

  function commitTitle(): void {
    const trimmed = titleDraft.trim();
    if (trimmed.length > 0 && trimmed !== step.title) {
      useFlowGraphStore.getState().renameFlowTurn(step.id, trimmed);
    } else {
      setTitleDraft(step.title);
    }
  }

  function commitDescription(): void {
    const trimmed = descriptionDraft.trim();
    if (trimmed !== step.description) {
      useFlowGraphStore.getState().updateFlowStep(step.id, {
        description: trimmed,
      });
    }
  }

  function commitOutputName(nextName: string): void {
    const trimmed = nextName.trim();
    const finalName = trimmed.length > 0 ? trimmed : resolvedOutput.name;
    setOutputNameDraft(finalName);
    useFlowGraphStore.getState().updateFlowStep(step.id, {
      output_name: finalName,
      output_kind: resolvedOutput.kind,
    });
  }

  async function handleToggleNodeEnabled(
    node: FlowNode,
    label: string,
  ): Promise<void> {
    if (isFlowNodeDisabled(node)) {
      useFlowGraphStore.getState().setNodeEnabled(node.id, true);
      return;
    }

    const requestSeq = requestSeqRef.current + 1;
    requestSeqRef.current = requestSeq;
    setPendingDisableNodeId(node.id);

    const disabledIds = new Set<NodeId>(
      nodes.filter((candidate) => isFlowNodeDisabled(candidate)).map((n) => n.id),
    );
    disabledIds.add(node.id);

    let effects: readonly DisabledNodeEffect[];
    try {
      effects = await overridesClient.predictDisabledEffects(flowId, {
        disabled_node_ids: [...disabledIds],
      });
    } catch {
      effects = [
        {
          node_id: node.id,
          severity: 'changes_flow',
          summary: `Disabling "${label}" skips this node when running the flow.`,
          affected_downstream: [],
          validation_errors: [],
        },
      ];
    }

    if (!mountedRef.current || requestSeqRef.current !== requestSeq) {
      return;
    }
    setPendingDisableNodeId(null);
    setDisableConfirmState({
      nodeId: node.id,
      nodeLabel: label,
      effects,
    });
  }

  function renderNodeEnableControls(node: FlowNode, label: string): ReactElement {
    const isDisabled = isFlowNodeDisabled(node);
    const isEnabled = !isDisabled;
    const isChecking = pendingDisableNodeId === node.id;

    return (
      <div className="flex shrink-0 items-center gap-1">
        {isDisabled ? (
          <Badge
            tone="neutral"
            testId={`step-node-disabled-badge-${node.id}`}
          >
            Disabled
          </Badge>
        ) : null}
        <Button
          variant={isEnabled ? 'ghost' : 'outline'}
          size="xs"
          testId={`step-node-toggle-enabled-${node.id}`}
          ariaPressed={isEnabled}
          ariaLabel={isEnabled ? `Disable ${label}` : `Enable ${label}`}
          title={isEnabled ? `Disable ${label}` : `Enable ${label}`}
          disabled={isChecking}
          onClick={(): void => {
            void handleToggleNodeEnabled(node, label);
          }}
        >
          <Power className="h-3 w-3" aria-hidden="true" />
          <span>{isChecking ? '...' : isEnabled ? 'Disable' : 'Enable'}</span>
        </Button>
      </div>
    );
  }

  return (
    <>
    <DrawerShell
      title={step.title}
      subtitle={`Step ${String(stepIndex)} of ${String(orderedSteps.length)} · out ${outputSummary}`}
      onClose={onClose}
      testId="step-inspector-drawer"
      defaultWidth={400}
      headerActions={
        <div className="flex items-center gap-1">
          <Button
            variant="ghost"
            size="sm"
            testId="step-inspector-add-agent"
            disabled={rosterAgents.length === 0}
            title={
              rosterAgents.length === 0
                ? 'Define an agent first'
                : `Add agent to ${step.title}`
            }
            onClick={(): void => {
              onAddAgentToStep(step.id, rosterAgents[0]);
            }}
            className="h-7 gap-1 px-2 text-xs"
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Agent</span>
          </Button>
          {orderedSteps.length > 1 ? (
            <Button
              variant="ghost"
              size="sm"
              testId="step-inspector-delete"
              aria-label={`Delete step ${step.title}`}
              onClick={(): void => {
                onDeleteStep(step.id);
              }}
              className="h-7 w-7 p-0 text-muted-foreground hover:text-status-error"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      }
    >
      <div className="prometheon-sidebar-scroll flex-1 space-y-7 overflow-y-auto p-4 text-xs">
        {/* 1. Step Identity */}
        <section className="space-y-3">
          <div className="space-y-1">
            <label
              htmlFor="step-inspector-title-input"
              className="block text-xs font-medium text-muted-foreground"
            >
              Step title
            </label>
            <input
              id="step-inspector-title-input"
              type="text"
              data-testid="step-inspector-title-input"
              value={titleDraft}
              onChange={(event): void => {
                setTitleDraft(event.currentTarget.value);
              }}
              onBlur={commitTitle}
              onKeyDown={(event): void => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitTitle();
                }
              }}
              className="h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            />
          </div>

          <div className="space-y-1">
            <label
              htmlFor="step-inspector-description-input"
              className="block text-xs font-medium text-muted-foreground"
            >
              Purpose
            </label>
            <textarea
              id="step-inspector-description-input"
              rows={2}
              data-testid="step-inspector-description-input"
              value={descriptionDraft}
              placeholder="Describe what this step accomplishes..."
              onChange={(event): void => {
                setDescriptionDraft(event.currentTarget.value);
              }}
              onBlur={commitDescription}
              className="w-full resize-none rounded-md border border-input bg-field px-2.5 py-1.5 text-xs leading-4 text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            />
          </div>
        </section>

        {/* 2. Data Contract: Receives & Produces */}
        <section className="space-y-3">
          <h3 className="text-sm font-semibold tracking-tight text-foreground">
            Inputs and output
          </h3>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <span className="font-medium">Receives</span>
              <span className="tabular-nums">
                {`${String(upstreamSources.length)} ${upstreamSources.length === 1 ? 'source' : 'sources'}`}
              </span>
            </div>

            {upstreamSources.length === 0 ? (
              <p className="text-[13px] text-muted-foreground">
                Nothing feeds this step yet.
              </p>
            ) : (
              <div className="space-y-0.5 rounded-md bg-muted/50 p-1">
                {upstreamSources.map((src) => (
                  <div key={src.key} className="flex items-center gap-1">
                    <button
                      type="button"
                      data-testid={`step-inspector-upstream-${src.key}`}
                      onClick={(): void => {
                        if (src.targetStepId !== null) {
                          onSelectStep(src.targetStepId);
                        } else {
                          onSelectNode(src.targetNodeId);
                        }
                      }}
                      className="flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent"
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        {src.isStepOutput ? (
                          <ArrowDownRight
                            className="h-3.5 w-3.5 shrink-0 text-status-running"
                            aria-hidden="true"
                          />
                        ) : (
                          <FileInput
                            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                        )}
                        <span className="min-w-0 truncate font-mono text-[11px] font-medium text-foreground">
                          {`${src.label} · ${src.kindLabel}`}
                        </span>
                      </span>
                      <span className="shrink-0 text-[10.5px] text-muted-foreground">
                        {src.provenanceLabel}
                      </span>
                    </button>
                    <ToggleGroup
                      size="xs"
                      value={src.handoffMode}
                      ariaLabel={`How ${src.label} is handed over`}
                      testId={`step-inspector-handoff-${src.key}`}
                      onValueChange={(next): void => {
                        useFlowGraphStore.getState().setEdgesHandoffMode(src.edgeIds, next === 'pass_through' ? 'pass_through' : 'brief');
                      }}
                    >
                      <ToggleGroupItem value="brief" title="The next agent gets a brief of this output" testId={`step-inspector-handoff-${src.key}-brief`}>Brief</ToggleGroupItem>
                      <ToggleGroupItem value="pass_through" title="The output is passed on unchanged" testId={`step-inspector-handoff-${src.key}-pass_through`}>Pass through</ToggleGroupItem>
                    </ToggleGroup>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="space-y-2 pt-1">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <label
                htmlFor="step-inspector-output-name"
                className="font-medium"
              >
                Final step output
              </label>
              <span className="font-mono text-[11px] text-foreground/80">
                {`→ ${outputSummary}`}
              </span>
            </div>

            <input
              id="step-inspector-output-name"
              type="text"
              data-testid="step-inspector-output-name"
              value={outputNameDraft}
              placeholder="e.g. spec, cards, implementation"
              onChange={(event): void => {
                setOutputNameDraft(event.currentTarget.value);
              }}
              onBlur={(): void => {
                commitOutputName(outputNameDraft);
              }}
              onKeyDown={(event): void => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitOutputName(outputNameDraft);
                }
              }}
              className="h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none font-mono"
            />

            <div
              role="radiogroup"
              aria-label="Step output type"
              className="grid grid-cols-4 gap-0.5 rounded-md bg-muted p-0.5"
            >
              {STEP_OUTPUT_KIND_OPTIONS.map((kind) => {
                const isActive = resolvedOutput.kind === kind;
                return (
                  <button
                    key={kind}
                    type="button"
                    role="radio"
                    aria-checked={isActive}
                    data-testid={`step-inspector-output-kind-${kind}`}
                    onClick={(): void => {
                      const trimmed = outputNameDraft.trim();
                      useFlowGraphStore.getState().updateFlowStep(step.id, {
                        output_name:
                          trimmed.length > 0 ? trimmed : resolvedOutput.name,
                        output_kind: kind,
                      });
                    }}
                    className={cn(
                      'cursor-pointer rounded-sm px-2 py-1 text-center font-mono text-[10.5px] transition-colors',
                      isActive
                        ? 'bg-card font-medium text-foreground shadow-card'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {kind}
                  </button>
                );
              })}
            </div>
          </div>
        </section>

        {/* 3. Execution Mode: Inner Loop Rounds or Conversation Turns */}
        <section className="space-y-2.5">
          <h3 className="text-sm font-semibold tracking-tight text-foreground">
            Execution inside step
          </h3>
          <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <input
              type="checkbox"
              checked={step.conversations_allowed ?? true}
              data-testid="step-inspector-conversations-allowed"
              onChange={(event): void => {
                useFlowGraphStore.getState().updateFlowStep(step.id, { conversations_allowed: event.currentTarget.checked ? null : false });
              }}
              className="size-3.5 accent-primary"
            />
            <span>Conversations allowed</span>
          </label>
          <QuestionPolicyField
            id="step-inspector-agents-may-ask"
            value={step.question_policy ?? ''}
            sameAsFlow
            selectClassName="w-40"
            onChange={(next): void => {
              useFlowGraphStore.getState().updateFlowStep(step.id, { question_policy: next === '' ? null : next });
            }}
          />

          {loopNodes.length > 0 ? (
            <div className="space-y-0.5 rounded-md bg-muted/50 p-1">
              {loopNodes.map((loopNode) => {
                const maxRounds =
                  'LoopController' in loopNode.kind
                    ? loopNode.kind.LoopController.policy.max_iterations
                    : 1;
                const loopDisabled = isFlowNodeDisabled(loopNode);
                return (
                  <div
                    key={loopNode.id}
                    className="flex items-center gap-1 rounded-sm pr-1 transition-colors hover:bg-accent"
                  >
                    <button
                      type="button"
                      data-testid={`step-inspector-select-loop-${loopNode.id}`}
                      onClick={(): void => {
                        onSelectNode(loopNode.id);
                      }}
                      className={cn(
                        'flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left',
                        loopDisabled ? 'opacity-60' : '',
                      )}
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <Repeat
                          className="h-3.5 w-3.5 shrink-0 text-status-warning"
                          aria-hidden="true"
                        />
                        <span className="min-w-0">
                          <span className="block truncate font-medium text-foreground">
                            {loopNode.label}
                          </span>
                          <span className="block text-[11px] tabular-nums text-muted-foreground">
                            {`Loop · up to ${String(maxRounds)} ${maxRounds === 1 ? 'round' : 'rounds'}`}
                          </span>
                        </span>
                      </span>
                      <ArrowRight
                        className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                    </button>
                    {renderNodeEnableControls(loopNode, loopNode.label)}
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="space-y-2.5">
              <div
                role="radiogroup"
                aria-label="Step execution mode"
                className="grid grid-cols-2 gap-0.5 rounded-md bg-muted p-0.5"
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={!isConversationMode}
                  data-testid="step-inspector-mode-single"
                  onClick={(): void => {
                    useFlowGraphStore.getState().updateFlowStep(step.id, {
                      conversation_turns: null,
                    });
                  }}
                  className={cn(
                    'cursor-pointer rounded-sm px-2.5 py-1 text-xs transition-colors',
                    !isConversationMode
                      ? 'bg-card font-medium text-foreground shadow-card'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  Single pass
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={isConversationMode}
                  data-testid="step-inspector-mode-conversation"
                  onClick={(): void => {
                    useFlowGraphStore.getState().updateFlowStep(step.id, {
                      conversation_turns:
                        conversationTurns !== null && conversationTurns >= 2
                          ? conversationTurns
                          : 4,
                    });
                  }}
                  className={cn(
                    'inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-sm px-2.5 py-1 text-xs transition-colors',
                    isConversationMode
                      ? 'bg-card font-medium text-foreground shadow-card'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <MessageCircle
                    className="h-3 w-3 shrink-0 text-status-accent"
                    aria-hidden="true"
                  />
                  <span>Conversation</span>
                </button>
              </div>

              {isConversationMode ? (
                <div className="flex items-center justify-between gap-3">
                  <label
                    htmlFor="step-inspector-conversation-turns"
                    className="text-xs font-medium text-muted-foreground"
                  >
                    Conversation turns
                  </label>
                  <input
                    id="step-inspector-conversation-turns"
                    type="number"
                    min={2}
                    max={20}
                    data-testid="step-inspector-conversation-turns"
                    value={String(conversationTurns ?? 4)}
                    onChange={(event): void => {
                      const parsed = Number(event.currentTarget.value);
                      if (Number.isFinite(parsed) && parsed >= 2) {
                        useFlowGraphStore.getState().updateFlowStep(step.id, {
                          conversation_turns: Math.min(20, Math.floor(parsed)),
                        });
                      }
                    }}
                    className="h-8 w-16 rounded-md border border-input bg-field px-2 text-right text-xs tabular-nums text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                  />
                </div>
              ) : null}
            </div>
          )}
        </section>

        {/* 4. Agents in This Step */}
        <section className="space-y-2">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              Agents in step
            </h3>
            <span className="text-xs tabular-nums text-muted-foreground">
              {String(workingMemberNodes.length)}
            </span>
          </div>

          {workingMemberNodes.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              No agents in this step yet.
            </p>
          ) : (
            <div className="space-y-0.5 rounded-md bg-muted/50 p-1">
              {workingMemberNodes.map((member) => {
                const isInputMember = 'Input' in member.kind;
                const agentInfo = isInputMember
                  ? null
                  : describeNodeAgent(member, rosterAgents);
                const memberTitle =
                  agentInfo !== null ? agentInfo.title : member.label;
                const subtitleText = isInputMember
                  ? 'Input'
                  : (agentInfo?.subtitle ?? 'No agent chosen');
                const outKind: OutputKind = agentInfo?.outputKind ?? 'Any';
                const memberDisabled = isFlowNodeDisabled(member);
                const turnTasks = member.ui_meta?.turn_tasks ?? [];
                const activeTask = turnTasks.find((t) => t.turn_id === step.id);
                const otherStepTitles = turnTasks
                  .filter((t) => t.turn_id !== step.id)
                  .map((t) => orderedSteps.find((s) => s.id === t.turn_id)?.title ?? t.turn_id);
                const updateMemberTurnTask = (patch: Partial<FlowNodeTurnTask>): void => {
                  const nextTasks: FlowNodeTurnTask[] = activeTask !== undefined
                    ? turnTasks.map((e) => (e.turn_id === step.id ? { ...e, ...patch } : e))
                    : [...turnTasks, { turn_id: step.id, task_prompt: null, output_kind: null, ...patch }];
                  useFlowGraphStore.getState().updateNode({ ...member, ui_meta: { ...(member.ui_meta ?? {}), turn_tasks: nextTasks } });
                };
                return (
                  <div key={member.id} className="space-y-1 rounded-sm p-1 transition-colors hover:bg-accent/40">
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        data-testid={`step-inspector-member-${member.id}`}
                        onClick={(): void => { onSelectNode(member.id); }}
                        className={cn('flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left', memberDisabled ? 'opacity-60' : '')}
                      >
                        <span className="flex min-w-0 items-center gap-2">
                          <Bot className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                          <span className="min-w-0">
                            <span className="block truncate font-medium text-foreground">{memberTitle}</span>
                            <span className="block truncate text-[10.5px] text-muted-foreground">
                              {otherStepTitles.length > 0 ? `${subtitleText} · also in ${otherStepTitles.join(', ')}` : subtitleText}
                            </span>
                          </span>
                        </span>
                        <span className="flex shrink-0 items-center gap-1.5 font-mono text-[10px] text-muted-foreground">
                          <span>{`→ ${activeTask?.output_kind ?? outKind}`}</span>
                          <ArrowRight className="h-3 w-3" aria-hidden="true" />
                        </span>
                      </button>
                      {!isInputMember ? renderNodeEnableControls(member, memberTitle) : null}
                    </div>
                    {!isInputMember ? (
                      <div className="flex items-center justify-between gap-2 px-2 pb-1">
                        <span className="text-[10.5px] font-medium text-muted-foreground">Context</span>
                        <ToggleGroup
                          size="xs"
                          value={member.ui_meta?.override_patch?.context_mode ?? rosterAgents.find((a) => a.id === agentInfo?.agentId)?.ui_meta?.context_mode ?? 'fresh'}
                          ariaLabel={`Context for ${memberTitle}`}
                          testId={`step-inspector-context-${member.id}`}
                          onValueChange={(next): void => {
                            useFlowGraphStore.getState().updateNode({ ...member, ui_meta: { ...(member.ui_meta ?? {}), override_patch: { ...(member.ui_meta?.override_patch ?? {}), context_mode: next === 'resume' ? 'resume' : 'fresh' } } });
                          }}
                        >
                          <ToggleGroupItem value="fresh" title="Start a clean conversation each time" testId={`step-inspector-context-${member.id}-fresh`}>Fresh</ToggleGroupItem>
                          <ToggleGroupItem value="resume" title="Pick up the earlier conversation" testId={`step-inspector-context-${member.id}-resume`}>Resume</ToggleGroupItem>
                        </ToggleGroup>
                      </div>
                    ) : null}
                    {!isInputMember ? (
                      <div className="flex items-center justify-between gap-2 px-2 pb-1">
                        <span className="shrink-0 text-[10.5px] font-medium text-muted-foreground">May change</span>
                        <Input
                          key={(member.ui_meta?.owned_paths ?? []).join(',')}
                          defaultValue={(member.ui_meta?.owned_paths ?? []).join(', ')}
                          placeholder="Any file (e.g. src/, docs/)"
                          ariaLabel={`Paths ${memberTitle} may change`}
                          testId={`step-inspector-owned-paths-${member.id}`}
                          onBlur={(e): void => {
                            const paths = e.currentTarget.value.split(',').map((p) => p.trim()).filter((p) => p.length > 0);
                            useFlowGraphStore.getState().updateNode({ ...member, ui_meta: { ...(member.ui_meta ?? {}), owned_paths: paths.length > 0 ? paths : null } });
                          }}
                          className="h-6 max-w-48 font-mono text-[10.5px]"
                        />
                      </div>
                    ) : null}
                    {!isInputMember && turnTasks.length >= 2 ? (
                      <div className="space-y-1 px-2 pb-1">
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-[10.5px] font-medium text-muted-foreground">Step output</span>
                          <select
                            aria-label={`Output type for ${memberTitle} in ${step.title}`}
                            data-testid={`step-turn-task-output-${member.id}-${step.id}`}
                            value={activeTask?.output_kind ?? ''}
                            onChange={(e): void => { updateMemberTurnTask({ output_kind: STEP_OUTPUT_KIND_OPTIONS.find((k) => k === e.currentTarget.value) ?? null }); }}
                            className="h-6 rounded-sm border border-input bg-field px-1.5 font-mono text-[10.5px] text-foreground focus:border-ring focus:outline-none"
                          >
                            <option value="">Default</option>
                            {STEP_OUTPUT_KIND_OPTIONS.map((kind) => (<option key={kind} value={kind}>{kind}</option>))}
                          </select>
                        </div>
                        <textarea
                          rows={2}
                          aria-label={`Task for ${memberTitle} in ${step.title}`}
                          data-testid={`step-turn-task-prompt-${member.id}-${step.id}`}
                          value={activeTask?.task_prompt ?? ''}
                          placeholder={`Task for ${memberTitle} in ${step.title}...`}
                          onChange={(e): void => { updateMemberTurnTask({ task_prompt: e.currentTarget.value.length > 0 ? e.currentTarget.value : null }); }}
                          className="w-full resize-none rounded-sm border border-input bg-field px-2 py-1 font-mono text-[10.5px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
                        />
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>
    </DrawerShell>
    <DisableImpactConfirmModal
      open={disableConfirmState !== null}
      mode="disable_node"
      targetLabel={disableConfirmState?.nodeLabel}
      effects={disableConfirmState?.effects ?? []}
      onConfirm={(): void => {
        if (disableConfirmState !== null) {
          useFlowGraphStore
            .getState()
            .setNodeEnabled(disableConfirmState.nodeId, false);
        }
        setDisableConfirmState(null);
      }}
      onCancel={(): void => {
        setDisableConfirmState(null);
      }}
    />
    </>
  );
}
