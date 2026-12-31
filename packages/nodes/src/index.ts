import type { NodePlugin } from '@prometheon/contracts';
import { endNodePlugin } from './endNodePlugin';
import { agentNodePlugin } from './agentNodePlugin';
import { codeNodePlugin } from './codeNodePlugin';
import { inputNodePlugin } from './inputNodePlugin';
import { loopControllerNodePlugin } from './loopControllerNodePlugin';
import { routerNodePlugin } from './routerNodePlugin';
import { startNodePlugin } from './startNodePlugin';
import { subflowNodePlugin } from './subflowNodePlugin';

export {
  NodeCardShell,
  isNodeCardDisabled,
  resolveZoomDetailTier,
  useZoomDetailTier,
} from './NodeCardShell';
export { LimitRing } from './NodeCardShell';
export { PlanMeterRing, PlanWindowsLine } from './PlanMeterRing';
export type { NodeCardShellProps, ZoomDetailTier } from './NodeCardShell';

export { LoopPackageContainer } from './LoopPackageContainer';
export type { LoopPackageContainerProps } from './LoopPackageContainer';

export { TurnGroupContainer } from './TurnGroupContainer';
export type {
  TurnGroupContainerProps,
  TurnGroupTone,
} from './TurnGroupContainer';

export { startNodePlugin } from './startNodePlugin';
export { endNodePlugin } from './endNodePlugin';
export { inputNodePlugin } from './inputNodePlugin';
export { FlowStepsProvider, agentNodePlugin } from './agentNodePlugin';
export type { FlowStepsProviderProps } from './agentNodePlugin';
export { codeNodePlugin } from './codeNodePlugin';
export { loopControllerNodePlugin } from './loopControllerNodePlugin';
export { routerNodePlugin } from './routerNodePlugin';
export { SubflowCardContext, subflowNodePlugin } from './subflowNodePlugin';
export type { SubflowCardInfo } from './subflowNodePlugin';
export { SubFlowFrameFlowNodeView, SubFlowFrameNode, SubFlowInnerFlowNodeView } from './SubFlowFrameNode';
export type { SubFlowFrameBox, SubFlowFrameFlowNode, SubFlowFrameNodeProps, SubFlowInnerFlowNode, SubFlowInnerNodeData } from './SubFlowFrameNode';

export {
  extractQuotaUiProps,
  formatBreakReason,
  formatDurationMs,
  getBreakReasonTone,
} from './telemetry';
export type { QuotaUiProps } from './telemetry';

export const STARTER_NODE_PLUGINS: readonly NodePlugin[] = [
  startNodePlugin,
  endNodePlugin,
  inputNodePlugin,
  agentNodePlugin,
  codeNodePlugin,
  loopControllerNodePlugin,
  routerNodePlugin,
  subflowNodePlugin,
];

export { AgentCard } from './AgentCard';
export type { AgentCardProps } from './AgentCard';

export { OutputPathField } from './OutputPathField';
export type { OutputPathFieldProps } from './OutputPathField';

export { ModelControl, formatOverrideLayerLabel } from './ModelControl';
export type { ModelControlChange, ModelControlProps } from './ModelControl';
export { MultiAgentControl, NodeHarnessesProvider, multiAgentAvailability, multiAgentReaches, useNodeHarnesses } from './MultiAgentControl';
export type { MultiAgentAvailability, MultiAgentControlProps } from './MultiAgentControl';

export {
  AGENT_PROMPT_VARIABLES,
  AgentProfileForm,
  CustomAgentActionsProvider,
  LocalChatModelsProvider,
} from './AgentProfileForm';
export type {
  AgentFormValues,
  AgentNamedItem,
  AgentProfileFormProps,
  AgentScopeChoice,
  CustomAgentActionsContextValue,
} from './AgentProfileForm';
export { CustomAgentPanel } from './CustomAgentPanel';
export { FallbackModelsPicker, proposeFallbackCandidates, MAX_FALLBACKS } from './FallbackModelsPicker';
export type { FallbackCandidate, FallbackModelsPickerProps, FallbackNeeds, FallbackTier } from './FallbackModelsPicker';
export { LimitHoldsProvider, NodeFallbackBadge, describeNodeFallback, findHold, limitReasonLabel, useLimitHolds } from './NodeFallbackBadge';
export type { NodeFallbackState } from './NodeFallbackBadge';
export type { CustomAgentPanelProps } from './CustomAgentPanel';
export { TestAgentDialog } from './agentForm/TestAgentDialog';
export type { TestAgentDialogProps, TestAgentWorkspaceOption } from './agentForm/TestAgentDialog';

export { InsideAgentEditor } from './InsideAgentEditor';
export type { InsideAgentEditorProps } from './InsideAgentEditor';

export { BaseFlowSlotNode, BaseFlowTerminalNode } from './BaseFlowSlotNode';
export type {
  BaseFlowSlotFlowNode,
  BaseFlowSlotNodeData,
  BaseFlowTerminalFlowNode,
  BaseFlowTerminalKind,
  BaseFlowTerminalNodeData,
} from './BaseFlowSlotNode';

export {
  AGENT_CATEGORIES_META,
  AGENT_ICON_COLORS,
  AGENT_ICON_GLYPHS,
  buildPreviewAgentConfigJson,
  createDefaultAgentUiMetadata,
  getAgentCategoryMeta,
  getAgentIconColorMeta,
  getDefaultProviderBinaryName,
  getDefaultProviderDisplayName,
  getHarnessClassNameForProvider,
  getOutputKindBadgeStyle,
  isAgentCliMissing,
  isRunnableHarnessCommand,
} from './agentHelpers';
export type {
  AgentCategoryMeta,
  AgentIconColorMeta,
  OutputKindBadgeStyle,
} from './agentHelpers';
