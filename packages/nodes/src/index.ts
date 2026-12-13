import type { NodePlugin } from '@prometheon/contracts';
import { endNodePlugin } from './endNodePlugin';
import { harnessNodePlugin } from './harnessNodePlugin';
import { inputNodePlugin } from './inputNodePlugin';
import { loopControllerNodePlugin } from './loopControllerNodePlugin';
import { startNodePlugin } from './startNodePlugin';

export { NodeCardShell } from './NodeCardShell';
export type { NodeCardShellProps } from './NodeCardShell';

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
export { harnessNodePlugin } from './harnessNodePlugin';
export { loopControllerNodePlugin } from './loopControllerNodePlugin';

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
  harnessNodePlugin,
  loopControllerNodePlugin,
];

export { AgentCard } from './AgentCard';
export type { AgentCardProps } from './AgentCard';

export { AGENT_PROMPT_VARIABLES, AgentProfileForm } from './AgentProfileForm';
export type {
  AgentFormValues,
  AgentNamedItem,
  AgentProfileFormProps,
  AgentScopeChoice,
  AgentVersionSnapshot,
} from './AgentProfileForm';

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
  AGENT_BUILDER_PRESETS,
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
  getPersonalizedCommandsForProvider,
  isAgentCliMissing,
  runFallbackHarnessCommand,
} from './agentHelpers';
export type {
  AgentBuilderPreset,
  AgentCategoryMeta,
  AgentIconColorMeta,
  OutputKindBadgeStyle,
} from './agentHelpers';
