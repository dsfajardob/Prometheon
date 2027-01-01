import type { AgentId, AgentProfile, FlowNode, NodeId, PluginRegistry } from '@prometheon/contracts';
import type { FlowStepOutputSpec, TurnContainerLayout } from '@prometheon/domain';
import type { SubFlowFrameFlowNode, SubFlowInnerFlowNode, ZoomDetailTier } from '@prometheon/nodes';
import type { Node } from '@xyflow/react';

export type FlowCanvasHeatMode = 'none' | 'tokens' | 'iterations';
export type CardPopoverKind = 'consult' | 'data-in' | 'data-feeds';

export interface NodeWirelessDataEntry {
  readonly nodeId: NodeId;
  readonly label: string;
  readonly dataKindLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly isWorkspace: boolean;
  readonly wireless: boolean;
  readonly isStepOutput?: boolean | undefined;
}

export interface NodeWirelessDataCandidate {
  readonly nodeId: NodeId;
  readonly label: string;
  readonly dataKindLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly group: 'inputs' | 'outputs' | 'consumers';
  readonly connected: boolean;
}

export interface NodeConsultPartnerEntry {
  readonly key: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
  readonly targetNodeIds: readonly NodeId[];
  readonly turnAppearanceCount: number;
  readonly highlighted: boolean;
}

export interface NodeConsultCandidateOption {
  readonly key: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly roleLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly inFlow: boolean;
}

export type PrometheonStandardNodeData = {
  readonly flowNode: FlowNode;
  readonly instanceId?: string | undefined;
  readonly logicalNodeId?: NodeId | undefined;
  readonly instanceTurnId?: string | null | undefined;
  readonly alsoInStepTitles?: readonly string[] | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly registry: PluginRegistry;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly heatMode?: FlowCanvasHeatMode | undefined;
  readonly isSameAgentHighlighted?: boolean | undefined;
  readonly consultPartners?: readonly NodeConsultPartnerEntry[] | undefined;
  readonly consultCandidates?: readonly NodeConsultCandidateOption[] | undefined;
  readonly wirelessDataInputs?: readonly NodeWirelessDataEntry[] | undefined;
  readonly dataInputCandidates?:
    | readonly NodeWirelessDataCandidate[]
    | undefined;
  readonly dataFeeds?: readonly NodeWirelessDataEntry[] | undefined;
  readonly dataFeedCandidates?:
    | readonly NodeWirelessDataCandidate[]
    | undefined;
  readonly showAllDataWires?: boolean | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly isTurnFaded?: boolean | undefined;
  readonly openPopoverKind?: CardPopoverKind | null | undefined;
  /** The round cap of the loop the node sits in (a Code card's time line); null outside a loop. */
  readonly loopMaxRounds?: number | null | undefined;
  readonly onCardPopoverOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
  readonly onFocusConsultPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  /** How many of the loop's members are flow steps (the box then counts passes). */
  readonly subflowMemberCount: number;
  readonly isTurnFaded?: boolean | undefined;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonTurnGroupNodeData = {
  readonly layout: TurnContainerLayout;
  readonly active: boolean;
  readonly isTurnFaded?: boolean | undefined;
  readonly isDropTarget?: boolean | undefined;
  readonly stepOutputSpec?: FlowStepOutputSpec | undefined;
  readonly conversationBadgeLabel?: string | undefined;
  readonly isOutputPopoverOpen?: boolean | undefined;
  readonly onOutputPopoverOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly consultAgentNames?: readonly string[] | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly addAgentDisabled?: boolean | undefined;
  readonly onRenameTurn?:
    | ((turnId: string, nextTitle: string) => string | null)
    | undefined;
};

export type PrometheonInputsGroupNodeData = {
  readonly width: number;
  readonly height: number;
  readonly inputCount: number;
  readonly isTurnFaded?: boolean | undefined;
};

export type PrometheonVisualLoopRouterNodeData = {
  readonly loopNodeId: NodeId;
  readonly isTurnFaded?: boolean | undefined;
};

export type PrometheonNodeData =
  | PrometheonStandardNodeData
  | PrometheonLoopPackageNodeData
  | PrometheonTurnGroupNodeData
  | PrometheonInputsGroupNodeData
  | PrometheonVisualLoopRouterNodeData;

export type PrometheonStandardFlowNode = Node<
  PrometheonStandardNodeData,
  'prometheon-node'
>;

export type PrometheonLoopPackageFlowNode = Node<
  PrometheonLoopPackageNodeData,
  'prometheon-loop-package'
>;

export type PrometheonTurnGroupFlowNode = Node<
  PrometheonTurnGroupNodeData,
  'prometheon-turn-group'
>;

export type PrometheonInputsGroupFlowNode = Node<
  PrometheonInputsGroupNodeData,
  'prometheon-inputs-group'
>;

export type PrometheonVisualLoopRouterFlowNode = Node<
  PrometheonVisualLoopRouterNodeData,
  'prometheon-visual-loop-router'
>;

export type PrometheonFlowNode =
  | PrometheonStandardFlowNode
  | PrometheonLoopPackageFlowNode
  | PrometheonTurnGroupFlowNode
  | PrometheonInputsGroupFlowNode
  | PrometheonVisualLoopRouterFlowNode
  | SubFlowFrameFlowNode
  | SubFlowInnerFlowNode;
