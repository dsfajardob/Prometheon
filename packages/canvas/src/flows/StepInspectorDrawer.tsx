import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import {
  FLOW_INPUT_SOURCE,
  describeNodeAgent,
  flowHasCardSteps,
  isCardWorkStep,
  nodeContracts,
  stepAfterCadence,
  stepSegment,
  stepWaitsForMe,
} from '@prometheon/contracts';
import type {
  AfterCadence,
  AgentId,
  AgentProfile,
  DataFieldDef,
  DataFieldType,
  DisabledNodeEffect,
  FlowEdge,
  FlowNode,
  FlowNodeTurnTask,
  FlowTurnDef,
  HandoffMode,
  NodeId,
  OutputContract,
  OutputKind,
  StepInputDef,
  StepSegment,
} from '@prometheon/contracts';
import {
  createOverridesApiClient,
  findSecretPatternMatches,
  formatFlowStepOutputBadge,
  isFlowNodeDisabled,
  resolveFlowStepOutputSpec,
  useFlowGraphStore,
  CONVERSATION_TURNS_MAX,
  CONVERSATION_TURNS_MIN,
  clampConversationTurns,
} from '@prometheon/domain';
import type { FlowGraphStoreState, FlowStepPatch, OverridesApiClient } from '@prometheon/domain';
import { Badge, Button, DrawerShell, FieldErrorText, Icon, Input, TermHint, ToggleGroup, ToggleGroupItem, cn, formatNumber, getLocale, part, toast, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);
import { DisableImpactConfirmModal } from './DisableImpactConfirmModal';
import { FlowStepRelations } from './FlowStepRelations';
import { canConverse, stepRelations, worldFromGraph } from '../steps/stepRelations';
import { QuestionPolicyField } from './FlowDefaultPinsDialog';
import { stepNameRefusalText } from './validationWords';
import { AssetOutputPathOverride, withOutputPath } from '../workspace/ProjectAgentsOverridesView';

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
  readonly onPreloadNode?: ((nodeId: NodeId) => void) | undefined;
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
  /** The nodes whose output the row's edges bring in: the `source` of the step's `inputs` entries. */
  readonly sources: string[];
  readonly handoffMode: HandoffMode;
}

/** A notice whose Undo takes back the change just made only, and that closes once the history moves on. */
function noticeUndoable(message: string): void {
  const atChange = useFlowGraphStore.getState();
  const depth = atChange.undoStack.length;
  const snapshot = atChange.undoStack[depth - 1];
  const stillThisChange = (state: FlowGraphStoreState): boolean =>
    state.flowId === atChange.flowId && state.undoStack.length === depth && state.undoStack[depth - 1] === snapshot;
  let stopWatching = (): void => undefined;
  const toastId = toast.info(message, {
    action: {
      label: say('flowGraph.toolbar.undo'),
      onClick: (): void => {
        stopWatching();
        if (stillThisChange(useFlowGraphStore.getState())) useFlowGraphStore.getState().undoGraphMutation();
      },
    },
  });
  const unsubscribe = useFlowGraphStore.subscribe((state) => {
    if (!stillThisChange(state)) { stopWatching(); toast.dismiss(toastId); }
  });
  const expiry = setTimeout(() => { stopWatching(); }, 4500);
  stopWatching = (): void => { unsubscribe(); clearTimeout(expiry); };
}

/** The canvas's delete notice: its Undo brings back this delete only. */
function noticeStepRemoved(stepId: string, name: string): void {
  if (useFlowGraphStore.getState().flowUiMeta?.turns.some((turn) => turn.id === stepId) !== false) return;
  noticeUndoable(say('stepInspector.removed', { name }));
}

const SEGMENT_OPTIONS: readonly { readonly value: StepSegment; readonly label: MessageKey }[] = [
  { value: 'before', label: 'stepInspector.segment.before' },
  { value: 'main', label: 'stepInspector.segment.main' },
  { value: 'after', label: 'stepInspector.segment.after' },
];

const CADENCE_OPTIONS: readonly { readonly value: AfterCadence; readonly label: MessageKey }[] = [
  { value: 'each_round', label: 'stepInspector.cadence.each_round' },
  { value: 'session_end', label: 'stepInspector.cadence.session_end' },
];

/** Where the step stands in the flow, 0-based; -1 once it is gone. */
function stepPlace(stepId: string): number {
  const turns = useFlowGraphStore.getState().flowUiMeta?.turns ?? [];
  return [...turns].sort((a, b) => a.order_index - b.order_index).findIndex((turn) => turn.id === stepId);
}

/** When a step runs against the card rounds. The store moves a marked step into place in the same undo entry. */
function StepSegmentControl(props: { readonly step: FlowTurnDef }): ReactElement {
  const { step } = props;
  const cadence = stepAfterCadence(step);
  const { t } = useI18n();
  const mark = (patch: FlowStepPatch): void => {
    const from = stepPlace(step.id);
    useFlowGraphStore.getState().updateFlowStep(step.id, patch);
    const to = stepPlace(step.id);
    if (to >= 0 && to !== from) noticeUndoable(say('stepInspector.moved', { name: step.title, n: String(to + 1) }));
  };
  return (
    <div className="space-y-1.5">
      <span className="block text-xs font-medium text-foreground">{t('stepInspector.whenRuns')}</span>
      <ToggleGroup
        size="xs"
        value={stepSegment(step)}
        ariaLabel={t('stepInspector.whenRuns')}
        testId="step-inspector-segment"
        onValueChange={(next): void => {
          const segment = SEGMENT_OPTIONS.find((option) => option.value === next)?.value;
          if (segment !== undefined) mark({ segment });
        }}
      >
        {SEGMENT_OPTIONS.map((option) => (
          <ToggleGroupItem key={option.value} value={option.value} testId={`step-inspector-segment-${option.value}`}>{t(option.label)}</ToggleGroupItem>
        ))}
      </ToggleGroup>
      {cadence !== null ? (
        <>
          <div className="flex items-center justify-between gap-3">
            <span className="text-xs font-medium text-foreground">{t('stepInspector.runs')}</span>
            <ToggleGroup
              size="xs"
              value={cadence}
              ariaLabel={t('stepInspector.whenAfterRounds')}
              testId="step-inspector-cadence"
              onValueChange={(next): void => {
                const afterCadence = CADENCE_OPTIONS.find((option) => option.value === next)?.value;
                if (afterCadence !== undefined) mark({ after_cadence: afterCadence });
              }}
            >
              {CADENCE_OPTIONS.map((option) => (
                <ToggleGroupItem key={option.value} value={option.value} testId={`step-inspector-cadence-${option.value}`}>{t(option.label)}</ToggleGroupItem>
              ))}
            </ToggleGroup>
          </div>
          <p data-testid="step-inspector-cadence-note" className="text-2xs text-muted-foreground">
            {cadence === 'session_end'
              ? `${t('stepInspector.briefSession')} ${t('stepInspector.sessionEndRuns')}`
              : t('stepInspector.briefRound')}
          </p>
        </>
      ) : null}
    </div>
  );
}

const DATA_FIELD_TYPE_LABELS: Readonly<Record<DataFieldType, MessageKey>> = {
  text: 'stepInspector.field.text',
  number: 'stepInspector.field.number',
  yes_no: 'stepInspector.field.yes_no',
  list: 'stepInspector.field.list',
  object: 'stepInspector.field.object',
  date_time: 'stepInspector.field.date_time',
  assets: 'stepInspector.field.assets',
};

function resolveDeclaredFieldsForSources(
  sources: readonly string[],
  contractsByNodeId: ReadonlyMap<NodeId, OutputContract>,
): readonly DataFieldDef[] | null {
  if (sources.length === 0 || sources.includes(FLOW_INPUT_SOURCE)) {
    return null;
  }
  const collected: DataFieldDef[] = [];
  const seen = new Set<string>();
  for (const sourceId of sources) {
    const contract = contractsByNodeId.get(sourceId);
    if (contract?.kind !== 'data' || contract.fields == null || contract.fields.length === 0) {
      return null;
    }
    for (const field of contract.fields) {
      if (!seen.has(field.name)) {
        seen.add(field.name);
        collected.push(field);
      }
    }
  }
  return collected.length > 0 ? collected : null;
}

/**
 * How much a step takes of one value: Everything (no entry), Some fields or Nothing. "Some fields"
 * offers declared fields to tick when the source declares them, and keeps a typed input otherwise.
 */
function StepTakesControl(props: {
  readonly step: FlowTurnDef;
  readonly sources: readonly string[];
  readonly declaredFields: readonly DataFieldDef[] | null;
  readonly label: string;
  readonly testId: string;
}): ReactElement {
  const { step, sources, declaredFields, label, testId } = props;
  const entry = step.inputs?.find((input) => sources.includes(input.source));
  const [namingFields, setNamingFields] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const errorId = useId();
  const { t } = useI18n();
  const mode = namingFields ? 'selected_fields' : (entry?.mode ?? 'whole');
  const selectedFields: readonly string[] = entry?.mode === 'selected_fields' ? entry.fields : [];
  const fieldsText = selectedFields.join(', ');
  const write = (make: ((source: string) => StepInputDef) | null): void => {
    const rest = (step.inputs ?? []).filter((input) => !sources.includes(input.source));
    useFlowGraphStore.getState().updateFlowStep(step.id, { inputs: make === null ? rest : [...rest, ...sources.map(make)] });
  };
  const commitFields = (text: string): void => {
    if (findSecretPatternMatches(text).length > 0) {
      setError(t('stepInspector.fieldSecret'));
      return;
    }
    const fields = text.split(',').map((field) => field.trim()).filter((field) => field.length > 0);
    setError(null);
    setNamingFields(false);
    if (fields.length > 0) write((source) => ({ mode: 'selected_fields', source, fields }));
  };
  const toggleField = (fieldName: string, checked: boolean): void => {
    const nextFields = checked
      ? (selectedFields.includes(fieldName) ? [...selectedFields] : [...selectedFields, fieldName])
      : selectedFields.filter((item) => item !== fieldName);
    setError(null);
    if (nextFields.length > 0) {
      setNamingFields(false);
      write((source) => ({ mode: 'selected_fields', source, fields: nextFields }));
    } else {
      setNamingFields(true);
      write(null);
    }
  };
  const declaredNameSet = declaredFields !== null ? new Set(declaredFields.map((field) => field.name)) : null;
  const undeclaredStored = declaredNameSet !== null
    ? selectedFields.filter((fieldName) => !declaredNameSet.has(fieldName))
    : [];
  return (
    <div className="flex min-w-0 flex-col items-end gap-1">
      <ToggleGroup
        size="xs"
        value={mode}
        ariaLabel={t('stepInspector.takesOf', { label })}
        testId={testId}
        onValueChange={(next): void => {
          setError(null);
          setNamingFields(next === 'selected_fields' && entry?.mode !== 'selected_fields');
          if (next === 'whole') write(null);
          if (next === 'none') write((source) => ({ mode: 'none', source }));
        }}
      >
        <ToggleGroupItem value="whole" testId={`${testId}-whole`}>{t('stepInspector.everything')}</ToggleGroupItem>
        <ToggleGroupItem value="selected_fields" testId={`${testId}-selected_fields`}>{t('stepInspector.someFields')}</ToggleGroupItem>
        <ToggleGroupItem value="none" testId={`${testId}-none`}>{t('stepInspector.nothing')}</ToggleGroupItem>
      </ToggleGroup>
      {mode === 'selected_fields' ? (
        declaredFields !== null ? (
          <div
            role="group"
            aria-label={t('stepInspector.fieldsOf', { label })}
            data-testid={`${testId}-field-list`}
            className="w-full space-y-0.5 pt-0.5"
          >
            {declaredFields.map((field) => (
              <label
                key={field.name}
                data-testid={`${testId}-field-row-${field.name}`}
                className="flex cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1 text-left transition-colors hover:bg-accent"
              >
                <span className="flex min-w-0 items-center gap-2">
                  <input
                    {...part('checkbox', { state: { checked: selectedFields.includes(field.name) } })}
                    type="checkbox"
                    checked={selectedFields.includes(field.name)}
                    data-testid={`${testId}-field-${field.name}`}
                    onChange={(event): void => {
                      toggleField(field.name, event.currentTarget.checked);
                    }}
                    className="size-3.5 shrink-0 accent-primary"
                  />
                  <span className="truncate font-mono text-2xs text-foreground">
                    {field.name}
                  </span>
                </span>
                <span className="shrink-0 text-2xs text-muted-foreground">
                  {t(DATA_FIELD_TYPE_LABELS[field.field_type])}
                </span>
              </label>
            ))}
            {undeclaredStored.map((fieldName) => (
              <label
                key={`undeclared:${fieldName}`}
                data-testid={`${testId}-field-row-${fieldName}`}
                className="flex cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1 text-left transition-colors hover:bg-accent"
              >
                <span className="flex min-w-0 items-center gap-2">
                  <input
                    {...part('checkbox', { state: 'checked' })}
                    type="checkbox"
                    checked={true}
                    data-testid={`${testId}-field-${fieldName}`}
                    onChange={(event): void => {
                      toggleField(fieldName, event.currentTarget.checked);
                    }}
                    className="size-3.5 shrink-0 accent-primary"
                  />
                  <span className="truncate font-mono text-2xs text-foreground">
                    {fieldName}
                  </span>
                </span>
                <Badge
                  tone="warning"
                  testId={`${testId}-undeclared-${fieldName}`}
                  className="shrink-0 px-1.5 py-0"
                >
                  {t('stepInspector.notDeclared')}
                </Badge>
              </label>
            ))}
          </div>
        ) : (
          <Input
            key={fieldsText}
            defaultValue={fieldsText}
            autoFocus={namingFields}
            placeholder={t('stepInspector.fieldsPlaceholder')}
            ariaLabel={t('stepInspector.fieldsOf', { label })}
            ariaInvalid={error !== null}
            ariaDescribedBy={error !== null ? errorId : undefined}
            testId={`${testId}-fields`}
            onBlur={(event): void => { commitFields(event.currentTarget.value); }}
            onKeyDown={(event): void => {
              if (event.key === 'Enter') { event.preventDefault(); commitFields(event.currentTarget.value); }
            }}
            className="h-6 w-full font-mono text-2xs"
          />
        )
      ) : null}
      <FieldErrorText id={errorId} message={error} testId={`${testId}-error`} className="text-right" />
    </div>
  );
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
    onPreloadNode,
    onAddAgentToStep,
    onDeleteStep,
  } = props;
  const { locale, t } = useI18n();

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
  const [trackedTitle, setTrackedTitle] = useState<string>(step.title);
  const [titleDraft, setTitleDraft] = useState<string>(step.title);
  const [titleError, setTitleError] = useState<string | null>(null);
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
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const overridesClient = useMemo<OverridesApiClient>(
    () => props.overridesClient ?? createOverridesApiClient(''),
    [props.overridesClient],
  );

  const agentById = useMemo<ReadonlyMap<AgentId, AgentProfile>>(
    () => new Map(rosterAgents.map((agent) => [agent.id, agent])),
    [rosterAgents],
  );

  const contractsByNodeId = useMemo<ReadonlyMap<NodeId, OutputContract>>(
    () =>
      nodeContracts(
        {
          nodes: [...nodes],
          ui_meta: flowUiMeta ?? { is_template: false, turns: [...orderedSteps] },
        },
        agentById,
        () => false,
      ),
    [agentById, flowUiMeta, nodes, orderedSteps],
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
    setTitleError(null);
    setDescriptionDraft(step.description);
    setOutputNameDraft(resolvedOutput.name);
  }
  // A rename elsewhere (the timeline, the canvas frame) shows here at once.
  if (trackedTitle !== step.title) {
    setTrackedTitle(step.title);
    setTitleDraft(step.title);
    setTitleError(null);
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
        edge.interaction === 'Conversation' ||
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
      const fromRoundBefore =
        edge.kind === 'LoopBack' || edge.interaction === 'NextRound';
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
            const row = rows.find((entry) => entry.key === dedupeKey);
            row?.edgeIds.push(edge.id);
            if (row !== undefined && !row.sources.includes(sourceNode.id)) row.sources.push(sourceNode.id);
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
            provenanceLabel: fromRoundBefore
              ? `${upstreamStep.title} · ${t('stepInspector.roundBefore')}`
              : upstreamStep.title,
            isStepOutput: true,
            targetStepId: upstreamStep.id,
            targetNodeId: sourceNode.id,
            edgeIds: [edge.id],
            sources: [sourceNode.id],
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
        provenanceLabel: fromRoundBefore
          ? t('stepInspector.roundBefore')
          : t('stepInspector.entryInput'),
        isStepOutput: false,
        targetStepId: null,
        targetNodeId: sourceNode.id,
        edgeIds: [edge.id],
        sources: [sourceNode.id],
        handoffMode,
      });
    }

    return rows;
  }, [edges, memberNodes, nodes, orderedSteps, rosterAgents, t]);

  const conversationTurns = step.conversation_turns ?? null;
  const isConversationMode =
    conversationTurns !== null && conversationTurns >= CONVERSATION_TURNS_MIN;
  // Whether the engine would hold the conversation: the same rule as a session's step panel.
  const converses = useMemo(() => {
    const world = worldFromGraph({ steps: orderedSteps, nodes, edges, talkLines: flowUiMeta?.talk_lines ?? [] });
    const relations = stepRelations(world, step.id);
    return relations !== null && canConverse(relations);
  }, [orderedSteps, nodes, edges, flowUiMeta?.talk_lines, step.id]);
  const outputSummary = formatFlowStepOutputBadge(resolvedOutput);

  const otherStepNames = orderedSteps.filter((entry) => entry.id !== step.id).map((entry) => entry.title);
  // Only a step beside the card steps is marked; a stray mark stays visible so it can be taken off.
  const showsSegment = stepSegment(step) !== 'main' || (!isCardWorkStep(step) && flowHasCardSteps(orderedSteps));
  const isFirstStep = stepIndex <= 1;
  const isLastStep = stepIndex >= orderedSteps.length;

  /** Enter keeps the field and shows the store's refusal; leaving it gives back the old name. */
  function commitTitle(keepOnRefusal: boolean): void {
    const refusal = useFlowGraphStore.getState().renameFlowTurn(step.id, titleDraft);
    if (refusal !== null && keepOnRefusal) {
      setTitleError(refusal);
      return;
    }
    if (refusal !== null) setTitleDraft(step.title);
    setTitleError(null);
  }

  /** The focus stays on the step: when the pressed button turns off at an end, its twin takes it. */
  function moveStep(delta: -1 | 1, button: HTMLButtonElement): void {
    const to = stepIndex - 1 + delta;
    useFlowGraphStore.getState().moveFlowTurn(step.id, to);
    if (to === 0 || to === orderedSteps.length - 1) {
      button.parentElement?.querySelector<HTMLButtonElement>(`[data-testid="step-inspector-move-${delta < 0 ? 'later' : 'earlier'}"]`)?.focus();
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
          summary: t('stepInspector.disableSummary', { label }),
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
            {t('flowCanvas.disabled')}
          </Badge>
        ) : null}
        <Button
          variant={isEnabled ? 'ghost' : 'outline'}
          size="xs"
          testId={`step-node-toggle-enabled-${node.id}`}
          ariaPressed={isEnabled}
          ariaLabel={t(isEnabled ? 'stepInspector.disableNode' : 'stepInspector.enableNode', { label })}
          title={t(isEnabled ? 'stepInspector.disableNode' : 'stepInspector.enableNode', { label })}
          disabled={isChecking}
          onClick={(): void => {
            void handleToggleNodeEnabled(node, label);
          }}
        >
          <Icon name="power" className="h-3 w-3" aria-hidden="true" />
          <span>{isChecking ? '...' : t(isEnabled ? 'stepInspector.disable' : 'stepInspector.enable')}</span>
        </Button>
      </div>
    );
  }

  return (
    <>
    <DrawerShell
      title={step.title}
      subtitle={t('stepInspector.subtitle', { n: formatNumber(stepIndex, locale), total: formatNumber(orderedSteps.length, locale), out: outputSummary })}
      onClose={onClose}
      testId="step-inspector-drawer"
      defaultWidth={400}
      storageKey="prometheon.step-inspector.drawer-width.v1"
      headerActions={
        <div className="flex items-center gap-1">
          <Button
            variant="ghost"
            size="sm"
            testId="step-inspector-add-agent"
            disabled={rosterAgents.length === 0}
            title={
              rosterAgents.length === 0
                ? t('stepInspector.defineAgent')
                : t('stepInspector.addAgentTo', { step: step.title })
            }
            onClick={(): void => {
              onAddAgentToStep(step.id, rosterAgents[0]);
            }}
            className="h-7 gap-1 px-2 text-xs"
          >
            <Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{t('flowGraph.toolbar.agent')}</span>
          </Button>
          {/* A flow's only step has nothing to move past and is not deleted here. */}
          {orderedSteps.length > 1 ? (
            <>
              <Button variant="ghost" size="sm" testId="step-inspector-move-earlier" ariaLabel={t('stepInspector.moveEarlier')} title={t('stepInspector.moveEarlier')} disabled={isFirstStep} onClick={(event): void => { moveStep(-1, event.currentTarget); }} className="h-7 w-7 p-0 text-muted-foreground">
                <Icon name="chevron-left" className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="sm" testId="step-inspector-move-later" ariaLabel={t('stepInspector.moveLater')} title={t('stepInspector.moveLater')} disabled={isLastStep} onClick={(event): void => { moveStep(1, event.currentTarget); }} className="h-7 w-7 p-0 text-muted-foreground">
                <Icon name="chevron-right" className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </>
          ) : null}
          {orderedSteps.length > 1 ? (
            <Button
              variant="ghost"
              size="sm"
              testId="step-inspector-delete"
              ariaLabel={t('stepInspector.deleteStep', { step: step.title })}
              onClick={(): void => {
                onDeleteStep(step.id);
                noticeStepRemoved(step.id, step.title);
              }}
              className="h-7 w-7 p-0 text-muted-foreground hover:text-status-error"
            >
              <Icon name="trash-2" className="h-3.5 w-3.5" aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      }
    >
      <div className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-7 overflow-y-auto p-4 text-xs">
        {/* 1. Step Identity */}
        <section className="space-y-3">
          <div className="space-y-1">
            <label
              htmlFor="step-inspector-title-input"
              className="block text-xs font-medium text-muted-foreground"
            >
              {t('stepInspector.stepTitle')}
            </label>
            <input
              {...part('field', { size: 'sm', state: { invalid: titleError !== null } })}
              id="step-inspector-title-input"
              type="text"
              data-testid="step-inspector-title-input"
              value={titleDraft}
              aria-invalid={titleError !== null}
              aria-describedby={titleError !== null ? 'step-inspector-title-error' : undefined}
              onChange={(event): void => {
                setTitleDraft(event.currentTarget.value);
                setTitleError(stepNameRefusalText(event.currentTarget.value, otherStepNames));
              }}
              onBlur={(): void => { commitTitle(false); }}
              onKeyDown={(event): void => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitTitle(true);
                } else if (event.key === 'Escape') {
                  setTitleDraft(step.title);
                  setTitleError(null);
                }
              }}
              className="h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            />
            <FieldErrorText id="step-inspector-title-error" message={titleError} testId="step-inspector-title-error" />
          </div>

          <label className="flex cursor-pointer items-center justify-between gap-3">
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="text-xs font-medium text-foreground">{t('flowRepeat.waitForMe')}</span>
              <span className="text-2xs text-muted-foreground">{t('stepInspector.waitBefore')} <TermHint term="round">{t('stepInspector.waitRound')}</TermHint>{t('stepInspector.waitAfter')}</span>
            </span>
            <input
              {...part('switch', { state: { checked: stepWaitsForMe(step) } })}
              type="checkbox"
              role="switch"
              checked={stepWaitsForMe(step)}
              data-testid="step-inspector-wait-for-me"
              onChange={(event): void => {
                useFlowGraphStore.getState().updateFlowStep(step.id, { wait_for_me: event.currentTarget.checked });
              }}
              className="size-3.5 shrink-0 accent-primary"
            />
          </label>

          {showsSegment ? <StepSegmentControl step={step} /> : null}

          <label className="flex cursor-pointer items-center justify-between gap-3">
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="text-xs font-medium text-foreground">{t('stepInspector.mayRunFlow')}</span>
              <span className="text-2xs text-muted-foreground">{t('stepInspector.mayRunFlowHint')}</span>
            </span>
            <input
              {...part('switch', { state: { checked: step.allow_subflow !== false } })}
              type="checkbox"
              role="switch"
              checked={step.allow_subflow !== false}
              data-testid="step-inspector-allow-subflow"
              onChange={(event): void => {
                useFlowGraphStore.getState().updateFlowStep(step.id, { allow_subflow: event.currentTarget.checked });
              }}
              className="size-3.5 shrink-0 accent-primary"
            />
          </label>

          <div className="space-y-1">
            <label
              htmlFor="step-inspector-description-input"
              className="block text-xs font-medium text-muted-foreground"
            >
              {t('stepInspector.purpose')}
            </label>
            <textarea
              {...part('field')}
              id="step-inspector-description-input"
              rows={2}
              data-testid="step-inspector-description-input"
              value={descriptionDraft}
              placeholder={t('stepInspector.purposePlaceholder')}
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
            {t('stepInspector.inputsOutput')}
          </h3>

          <div className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">{t('stepInspector.takes')}</span>

            <div {...part('well')} className="space-y-0.5 rounded-md bg-muted/50 p-1">
              <div className="flex items-start justify-between gap-2 py-1 pl-2">
                <span className="flex min-w-0 items-center gap-2 py-1">
                  <Icon name="message-square-text" className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="truncate text-2xs font-medium text-foreground">{t('stepInspector.whatYouAsked')}</span>
                </span>
                <StepTakesControl key={`${step.id}:${FLOW_INPUT_SOURCE}`} step={step} sources={[FLOW_INPUT_SOURCE]} declaredFields={null} label="what you asked for" testId="step-inspector-takes-input" />
              </div>
              {upstreamSources.map((src) => (
                <div key={src.key} className="space-y-0.5 pb-1">
                  <div className="flex items-center gap-1">
                    <button
                      {...part('row')}
                      type="button"
                      data-testid={`step-inspector-upstream-${src.key}`}
                      onPointerEnter={(): void => {
                        if (src.targetStepId === null) {
                          onPreloadNode?.(src.targetNodeId);
                        }
                      }}
                      onFocus={(): void => {
                        if (src.targetStepId === null) {
                          onPreloadNode?.(src.targetNodeId);
                        }
                      }}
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
                          <Icon name="arrow-down-right"
                            className="h-3.5 w-3.5 shrink-0 text-status-running"
                            aria-hidden="true"
                          />
                        ) : (
                          <Icon name="file-input"
                            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                        )}
                        <span className="min-w-0 truncate font-mono text-2xs font-medium text-foreground">
                          {`${src.label} · ${src.kindLabel}`}
                        </span>
                      </span>
                      <span className="shrink-0 text-2xs text-muted-foreground">
                        {src.provenanceLabel}
                      </span>
                    </button>
                    <ToggleGroup
                      size="xs"
                      value={src.handoffMode}
                      ariaLabel={t('flowGraph.step.handoverMode', { name: src.label })}
                      testId={`step-inspector-handoff-${src.key}`}
                      onValueChange={(next): void => {
                        useFlowGraphStore.getState().setEdgesHandoffMode(src.edgeIds, next === 'pass_through' ? 'pass_through' : 'brief');
                      }}
                    >
                      <ToggleGroupItem value="brief" title={t('flowGraph.step.briefTitle')} testId={`step-inspector-handoff-${src.key}-brief`}>{t('glossary.brief.label')}</ToggleGroupItem>
                      <ToggleGroupItem value="pass_through" title={t('flowGraph.step.passThroughTitle')} testId={`step-inspector-handoff-${src.key}-pass_through`}>{t('flowGraph.step.passThrough')}</ToggleGroupItem>
                    </ToggleGroup>
                  </div>
                  <StepTakesControl
                    key={`${step.id}:${src.key}`}
                    step={step}
                    sources={src.sources}
                    declaredFields={resolveDeclaredFieldsForSources(src.sources, contractsByNodeId)}
                    label={src.label}
                    testId={`step-inspector-takes-${src.key}`}
                  />
                </div>
              ))}
            </div>
          </div>

          <div className="space-y-2 pt-1">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <label
                htmlFor="step-inspector-output-name"
                className="font-medium"
              >
                {t('stepInspector.finalOutput')}
              </label>
              <span className="font-mono text-2xs text-foreground/80">
                {`→ ${outputSummary}`}
              </span>
            </div>

            <input
              {...part('field', { size: 'sm' })}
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
              {...part('toggle-group', { size: 'xs' })}
              role="radiogroup"
              aria-label={t('stepInspector.outputType')}
              className="grid grid-cols-4 gap-0.5 rounded-md bg-muted p-0.5"
            >
              {STEP_OUTPUT_KIND_OPTIONS.map((kind) => {
                const isActive = resolvedOutput.kind === kind;
                return (
                  <button
                    {...part('toggle-item', { size: 'xs', state: { pressed: isActive } })}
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
                      'cursor-pointer rounded-sm px-2 py-1 text-center font-mono text-2xs transition-colors',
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
            <ToggleGroup
              size="xs"
              value={step.optional === true ? 'optional' : 'required'}
              ariaLabel={t('stepPanel.outputRequirement')}
              testId="step-inspector-output-requirement"
              onValueChange={(next): void => {
                useFlowGraphStore.getState().updateFlowStep(step.id, { optional: next === 'optional' });
              }}
            >
              <ToggleGroupItem value="required">{t('stepPanel.required')}</ToggleGroupItem>
              <ToggleGroupItem value="optional">{t('stepPanel.optional')}</ToggleGroupItem>
            </ToggleGroup>
          </div>
        </section>

        <FlowStepRelations step={step} orderedSteps={orderedSteps} nodes={nodes} edges={edges} />

        {/* 3. Execution Mode: Inner Loop Rounds or Conversation Turns */}
        <section className="space-y-2.5">
          <h3 className="text-sm font-semibold tracking-tight text-foreground">
            {t('stepInspector.execution')}
          </h3>
          <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <input
              {...part('checkbox', { state: { checked: step.conversations_allowed ?? true } })}
              type="checkbox"
              checked={step.conversations_allowed ?? true}
              data-testid="step-inspector-conversations-allowed"
              onChange={(event): void => {
                useFlowGraphStore.getState().updateFlowStep(step.id, { conversations_allowed: event.currentTarget.checked ? null : false });
              }}
              className="size-3.5 accent-primary"
            />
            <span>{t('stepInspector.conversationsAllowed')}</span>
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
            <div {...part('well')} className="space-y-0.5 rounded-md bg-muted/50 p-1">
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
                      {...part('row')}
                      type="button"
                      data-testid={`step-inspector-select-loop-${loopNode.id}`}
                      onPointerEnter={(): void => {
                        onPreloadNode?.(loopNode.id);
                      }}
                      onFocus={(): void => {
                        onPreloadNode?.(loopNode.id);
                      }}
                      onClick={(): void => {
                        onSelectNode(loopNode.id);
                      }}
                      className={cn(
                        'flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left',
                        loopDisabled ? 'opacity-60' : '',
                      )}
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <Icon name="repeat"
                          className="h-3.5 w-3.5 shrink-0 text-status-warning"
                          aria-hidden="true"
                        />
                        <span className="min-w-0">
                          <span className="block truncate font-medium text-foreground">
                            {loopNode.label}
                          </span>
                          <span className="block text-2xs tabular-nums text-muted-foreground">
                            {t(maxRounds === 1 ? 'stepInspector.loopUpTo.one' : 'stepInspector.loopUpTo.other', { n: formatNumber(maxRounds, locale) })}
                          </span>
                        </span>
                      </span>
                      <Icon name="arrow-right"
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
                {...part('toggle-group', { size: 'xs' })}
                role="radiogroup"
                aria-label={t('stepInspector.executionMode')}
                className="grid grid-cols-2 gap-0.5 rounded-md bg-muted p-0.5"
              >
                <button
                  {...part('toggle-item', { size: 'xs', state: { pressed: !isConversationMode } })}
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
                  {t('stepInspector.singlePass')}
                </button>
                <button
                  {...part('toggle-item', { size: 'xs', state: { pressed: isConversationMode } })}
                  type="button"
                  role="radio"
                  aria-checked={isConversationMode}
                  data-testid="step-inspector-mode-conversation"
                  onClick={(): void => {
                    useFlowGraphStore.getState().updateFlowStep(step.id, {
                      conversation_turns:
                        conversationTurns !== null && conversationTurns >= CONVERSATION_TURNS_MIN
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
                  <Icon name="message-circle"
                    className="h-3 w-3 shrink-0 text-status-accent"
                    aria-hidden="true"
                  />
                  <span>{t('flowGraph.toolbar.conversation')}</span>
                </button>
              </div>

              {isConversationMode ? (
                <div className="flex items-center justify-between gap-3">
                  <label
                    htmlFor="step-inspector-conversation-turns"
                    className="text-xs font-medium text-muted-foreground"
                  >
                    {t('flowCanvas.conversationTurns')}
                  </label>
                  <input
                    {...part('field', { size: 'sm' })}
                    id="step-inspector-conversation-turns"
                    type="number"
                    min={CONVERSATION_TURNS_MIN}
                    max={CONVERSATION_TURNS_MAX}
                    data-testid="step-inspector-conversation-turns"
                    value={String(conversationTurns ?? 4)}
                    onChange={(event): void => {
                      const turns = clampConversationTurns(Number(event.currentTarget.value));
                      if (turns !== null) {
                        useFlowGraphStore.getState().updateFlowStep(step.id, { conversation_turns: turns });
                      }
                    }}
                    className="h-8 w-16 rounded-md border border-input bg-field px-2 text-right text-xs tabular-nums text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                  />
                </div>
              ) : null}
              <p data-testid="step-inspector-turns-meaning" className="text-2xs text-muted-foreground">
                {isConversationMode
                  ? t('stepPanel.talkingTurns.meaningSome', { n: conversationTurns ?? 4 })
                  : t('stepPanel.talkingTurns.meaningNone')}
              </p>
              {isConversationMode && !converses ? (
                // Kept in the flow, so a talk line can be drawn after; until then the agents work once.
                <p data-testid="step-inspector-turns-why" className="text-2xs text-status-warning">{t('stepPanel.talkingTurns.cannot')}</p>
              ) : null}
            </div>
          )}
        </section>

        {/* 4. Agents in This Step */}
        <section className="space-y-2">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              {t('stepInspector.agentsInStep')}
            </h3>
            <span className="text-xs tabular-nums text-muted-foreground">
              {String(workingMemberNodes.length)}
            </span>
          </div>

          {workingMemberNodes.length === 0 ? (
            <p className="text-mid text-muted-foreground">
              {t('stepInspector.noAgents')}
            </p>
          ) : (
            <div {...part('well')} className="space-y-0.5 rounded-md bg-muted/50 p-1">
              {workingMemberNodes.map((member) => {
                const isInputMember = 'Input' in member.kind;
                const agentInfo = isInputMember
                  ? null
                  : describeNodeAgent(member, rosterAgents);
                const memberTitle =
                  agentInfo !== null ? agentInfo.title : member.label;
                const subtitleText = isInputMember
                  ? t('flowGraph.toolbar.input')
                  : (agentInfo?.subtitle ?? t('stepInspector.noAgentChosen'));
                const outKind: OutputKind = agentInfo?.outputKind ?? 'Any';
                const memberDisabled = isFlowNodeDisabled(member);
                const turnTasks = member.ui_meta?.turn_tasks ?? [];
                const activeTask = turnTasks.find((task) => task.turn_id === step.id);
                const otherStepTitles = turnTasks
                  .filter((task) => task.turn_id !== step.id)
                  .map((task) => orderedSteps.find((s) => s.id === task.turn_id)?.title ?? task.turn_id);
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
                        {...part('row')}
                        type="button"
                        data-testid={`step-inspector-member-${member.id}`}
                        onPointerEnter={(): void => { onPreloadNode?.(member.id); }}
                        onFocus={(): void => { onPreloadNode?.(member.id); }}
                        onClick={(): void => { onSelectNode(member.id); }}
                        className={cn('flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left', memberDisabled ? 'opacity-60' : '')}
                      >
                        <span className="flex min-w-0 items-center gap-2">
                          <Icon name="bot" className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                          <span className="min-w-0">
                            <span className="block truncate font-medium text-foreground">{memberTitle}</span>
                            <span className="block truncate text-2xs text-muted-foreground">
                              {otherStepTitles.length > 0 ? `${subtitleText} · ${t('flowCanvas.alsoIn', { titles: otherStepTitles.join(', ') })}` : subtitleText}
                            </span>
                          </span>
                        </span>
                        <span className="flex shrink-0 items-center gap-1.5 font-mono text-3xs text-muted-foreground">
                          <span>{`→ ${activeTask?.output_kind ?? outKind}`}</span>
                          <Icon name="arrow-right" className="h-3 w-3" aria-hidden="true" />
                        </span>
                      </button>
                      {!isInputMember ? renderNodeEnableControls(member, memberTitle) : null}
                    </div>
                    {!isInputMember ? (
                      <div className="flex items-center justify-between gap-2 px-2 pb-1">
                        <span className="text-2xs font-medium text-muted-foreground">{t('stepInspector.context')}</span>
                        <ToggleGroup
                          size="xs"
                          value={member.ui_meta?.override_patch?.context_mode ?? rosterAgents.find((a) => a.id === agentInfo?.agentId)?.ui_meta?.context_mode ?? 'fresh'}
                          ariaLabel={t('stepInspector.contextFor', { name: memberTitle })}
                          testId={`step-inspector-context-${member.id}`}
                          onValueChange={(next): void => {
                            useFlowGraphStore.getState().updateNode({ ...member, ui_meta: { ...(member.ui_meta ?? {}), override_patch: { ...(member.ui_meta?.override_patch ?? {}), context_mode: next === 'resume' ? 'resume' : 'fresh' } } });
                          }}
                        >
                          <ToggleGroupItem value="fresh" title={t('stepInspector.freshTitle')} testId={`step-inspector-context-${member.id}-fresh`}>{t('stepInspector.fresh')}</ToggleGroupItem>
                          <ToggleGroupItem value="resume" title={t('stepInspector.resumeTitle')} testId={`step-inspector-context-${member.id}-resume`}>{t('stepInspector.resume')}</ToggleGroupItem>
                        </ToggleGroup>
                      </div>
                    ) : null}
                    {!isInputMember ? (
                      <div className="flex items-center justify-between gap-2 px-2 pb-1">
                        <span className="shrink-0 text-2xs font-medium text-muted-foreground">{t('stepInspector.mayChange')}</span>
                        <Input
                          key={(member.ui_meta?.owned_paths ?? []).join(',')}
                          defaultValue={(member.ui_meta?.owned_paths ?? []).join(', ')}
                          placeholder={t('stepInspector.anyFile')}
                          ariaLabel={t('stepInspector.pathsFor', { name: memberTitle })}
                          testId={`step-inspector-owned-paths-${member.id}`}
                          onBlur={(e): void => {
                            const paths = e.currentTarget.value.split(',').map((p) => p.trim()).filter((p) => p.length > 0);
                            useFlowGraphStore.getState().updateNode({ ...member, ui_meta: { ...(member.ui_meta ?? {}), owned_paths: paths.length > 0 ? paths : null } });
                          }}
                          className="h-6 max-w-48 font-mono text-2xs"
                        />
                      </div>
                    ) : null}
                    {'Agent' in member.kind ? (
                      <AssetOutputPathOverride
                        id={`step-inspector-output-path-${member.id}`} className="px-2 pb-1" boundLayer="flow_node"
                        agent={rosterAgents.find((a) => a.id === agentInfo?.agentId)} flowNode={member.kind.Agent.overrides}
                        onChange={(next): void => {
                          if ('Agent' in member.kind) useFlowGraphStore.getState().updateNode({ ...member, kind: { Agent: { ...member.kind.Agent, overrides: withOutputPath(member.kind.Agent.overrides, next) } } });
                        }}
                      />
                    ) : null}
                    {!isInputMember && turnTasks.length >= 2 ? (
                      <div className="space-y-1 px-2 pb-1">
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-2xs font-medium text-muted-foreground">{t('stepInspector.stepOutput')}</span>
                          <select
                            {...part('field', { size: 'xs' })}
                            aria-label={t('stepInspector.outputTypeFor', { name: memberTitle, step: step.title })}
                            data-testid={`step-turn-task-output-${member.id}-${step.id}`}
                            value={activeTask?.output_kind ?? ''}
                            onChange={(e): void => { updateMemberTurnTask({ output_kind: STEP_OUTPUT_KIND_OPTIONS.find((k) => k === e.currentTarget.value) ?? null }); }}
                            className="h-6 rounded-sm border border-input bg-field px-1.5 font-mono text-2xs text-foreground focus:border-ring focus:outline-none"
                          >
                            <option value="">{t('stepInspector.default')}</option>
                            {STEP_OUTPUT_KIND_OPTIONS.map((kind) => (<option key={kind} value={kind}>{kind}</option>))}
                          </select>
                        </div>
                        <textarea
                          {...part('field')}
                          rows={2}
                          aria-label={t('stepInspector.taskFor', { name: memberTitle, step: step.title })}
                          data-testid={`step-turn-task-prompt-${member.id}-${step.id}`}
                          value={activeTask?.task_prompt ?? ''}
                          placeholder={`${t('stepInspector.taskFor', { name: memberTitle, step: step.title })}...`}
                          onChange={(e): void => { updateMemberTurnTask({ task_prompt: e.currentTarget.value.length > 0 ? e.currentTarget.value : null }); }}
                          className="w-full resize-none rounded-sm border border-input bg-field px-2 py-1 font-mono text-2xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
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
