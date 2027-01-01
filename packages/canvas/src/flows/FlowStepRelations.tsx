import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { FlowEdge, FlowNode, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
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
 * each change can be undone.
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
  const editor = useMemo<StepRelationEditor>(() => {
    const store = (): ReturnType<typeof useFlowGraphStore.getState> => useFlowGraphStore.getState();
    return {
      addLink: (from, to) => {
        const result = store().toggleWirelessDataLink(from, to);
        const first = result.errors[0];
        return Promise.resolve(result.ok ? null : first === undefined ? t('stepRelations.refused.not_across') : validationErrorText(first, { nodes: store().nodes }));
      },
      removeLink: (row) => { store().removeEdge(row.id); return Promise.resolve(null); },
      setWhole: (row, whole) => { store().setEdgesHandoffMode([row.id], whole ? 'pass_through' : 'brief'); return Promise.resolve(null); },
      addTalk: (a, b) => { store().updateTalkLine(a, b, { enabled: true, direction: 'two_way' }); return Promise.resolve(null); },
      removeTalk: (row) => {
        if (row.named) store().toggleNodeConsultPartner(row.a.id, row.b.label, row.b.agentId);
        else if (store().edges.some((e) => e.id === row.id)) store().removeEdge(row.id);
        else store().updateTalkLine(row.a.id, row.b.id, { enabled: false });
        return Promise.resolve(null);
      },
      canRemoveTalk: () => true,
    };
  }, [t]);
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
