import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { FlowEdge, FlowNode, FlowTurnDef } from '@prometheon/contracts';
import { findTalkLineBetween, talkLineInStep, useFlowGraphStore } from '@prometheon/domain';
import { useI18n } from '@prometheon/ui';
import { StepRelationsSection } from '../steps/StepRelationsSection';
import type { StepRelationEditor } from '../steps/StepRelationsSection';
import { stepRelations, worldFromGraph } from '../steps/stepRelations';
import { validationErrorText } from './validationWords';

export interface FlowStepRelationsProps {
  readonly step: FlowTurnDef;
  readonly orderedSteps: readonly FlowTurnDef[];
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
}

/**
 * The step's relationships in the flow editor: the same section as a session's step panel, its
 * changes made through the flow's own store, so the flow's own checks (ports, cycles) apply and
 * each change can be undone. A talk line added or removed here changes this step only, as the
 * session's step panel does.
 */
export function FlowStepRelations(props: FlowStepRelationsProps): ReactElement | null {
  const { step, orderedSteps, nodes, edges } = props;
  const { t } = useI18n();
  const talkLines = useFlowGraphStore((state) => state.flowUiMeta?.talk_lines);
  const world = useMemo(
    () => worldFromGraph({ steps: orderedSteps, nodes, edges, talkLines: talkLines ?? [] }),
    [orderedSteps, nodes, edges, talkLines],
  );
  const relations = stepRelations(world, step.id);
  const stepId = step.id;
  const otherStepIds = useMemo(() => orderedSteps.map((s) => s.id).filter((id) => id !== stepId), [orderedSteps, stepId]);
  const editor = useMemo<StepRelationEditor>(() => {
    const store = (): ReturnType<typeof useFlowGraphStore.getState> => useFlowGraphStore.getState();
    const talkInStep = (a: string, b: string, on: boolean): void => {
      const line = findTalkLineBetween(store().flowUiMeta?.talk_lines, a, b);
      store().updateTalkLine(a, b, talkLineInStep(line, stepId, on, otherStepIds));
    };
    return {
      addLink: (from, to) => {
        const result = store().addDataLink(from, to);
        const first = result.errors[0];
        return Promise.resolve(result.ok ? null : first === undefined ? t('stepRelations.refused.not_across') : validationErrorText(first, { nodes: store().nodes }));
      },
      removeLink: (row) => { store().removeEdge(row.id); return Promise.resolve(null); },
      setWhole: (row, whole) => { store().setEdgesHandoffMode([row.id], whole ? 'pass_through' : 'brief'); return Promise.resolve(null); },
      addTalk: (a, b) => { talkInStep(a, b, true); return Promise.resolve(null); },
      removeTalk: (row) => {
        // As the daemon does: a line of this step alone goes; one shared with other steps is off here only.
        const line = store().flowUiMeta?.talk_lines?.find((l) => l.id === row.id);
        const shared = [row.a, row.b].some((n) => n.stepIds.some((id) => id !== stepId));
        if (row.named) store().toggleNodeConsultPartner(row.a.id, row.b.label, row.b.agentId);
        else if (store().edges.some((e) => e.id === row.id)) store().removeEdge(row.id);
        else if (line !== undefined && (line.turn_id === stepId || !shared)) store().removeTalkLine(line.id);
        else talkInStep(row.a.id, row.b.id, false);
        return Promise.resolve(null);
      },
      canRemoveTalk: () => true,
    };
  }, [t, stepId, otherStepIds]);
  if (relations === null) return null;
  return (
    <StepRelationsSection
      world={world}
      relations={relations}
      editor={editor}
      entryLabel={t('stepInspector.whatYouAsked')}
      testId="step-inspector-relations"
    />
  );
}
