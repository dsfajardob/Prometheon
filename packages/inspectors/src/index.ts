import type { ComponentType } from 'react';
import type {
  InspectorPanelProps,
  InspectorPlugin,
} from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { PluginTracePanelProps } from './pluginViews/PluginTracePanel';
import type { CardDiffViewerProps } from './diff/CardDiffViewer';
import type { InvocationInspectorDrawerProps } from './InvocationInspectorDrawer';
import type { HandoverDrawerProps } from './HandoverDrawer';

export const codeNodeInspectorPlugin: InspectorPlugin = {
  id: 'prometheon-code-node-inspector',
  get label(): string { return translate(getLocale(), 'inspectorPlugin.code'); },
  supports: (node): boolean => 'Code' in node.kind,
  loadComponent: (): Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }> => import('./CodeNodeInspector'),
};

export const subflowNodeInspectorPlugin: InspectorPlugin = {
  id: 'prometheon-subflow-node-inspector',
  get label(): string { return translate(getLocale(), 'inspectorPlugin.subflow'); },
  supports: (node): boolean => 'SubFlow' in node.kind,
  loadComponent: (): Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }> => import('./SubFlowNodeInspector'),
};

export const nodeInspectorPlugin: InspectorPlugin = {
  id: 'prometheon-node-inspector',
  get label(): string { return translate(getLocale(), 'inspectorPlugin.node'); },
  supports: (): boolean => true,
  loadComponent: (): Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }> => import('./NodeInspectorDrawer'),
};

export const STARTER_INSPECTOR_PLUGINS: readonly InspectorPlugin[] = [
  codeNodeInspectorPlugin,
  subflowNodeInspectorPlugin,
  nodeInspectorPlugin,
];

export {
  STARTER_OUTPUT_RENDERER_PLUGINS,
  assetOutputRendererPlugin,
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from './outputs';

export {
  AssetAndDiffPanel,
  INLINE_TRUNCATION_THRESHOLD_BYTES,
  buildAssetUrl,
  extractAssetHandles,
  extractWorkspaceSnapshots,
  formatBytes,
  resolveBlobDownloadUrl,
  summarizeUnifiedDiff,
} from './AssetAndDiffPanel';
export type {
  AssetAndDiffPanelProps,
  AssetHandleEntry,
  DiffStatSummary,
  WorkspaceSnapshotEntry,
} from './AssetAndDiffPanel';
export { NodeReplacementPanel } from './NodeReplacementPanel';
export { toolKeyArgument, toolKind, toolSentence } from './inspectWords';
export { replacementMessageText } from './nodeReplacementText';
export type { ValidationErrorWords } from './nodeReplacementText';
export type {
  NodeReplacementEvaluationView,
  NodeReplacementPanelProps,
  ReplacementCandidateKindView,
  ReplacementCandidateView,
  ReplacementLostConfigView,
} from './NodeReplacementPanel';
export { countAgentTurnsInGraph } from './agentTurns';
export { CustomMetricsSection } from './CustomMetricsSection';
export type {
  CustomMetricsSectionProps,
  PluginTraceEntry,
} from './CustomMetricsSection';
export {
  PROMPT_COUNT_SCOPE, PROMPT_ORIGIN_CATEGORY, PROMPT_SOURCE_LABEL, PromptPartsBreakdown, PromptSourceShares, PromptSourcesSummary, estimatedRows,
  promptOriginLabel,
} from './PromptSourcesPanel';
export { CodeRunOutput } from './CodeRunOutput';
export type { CodeRunLine, CodeRunOutputProps } from './CodeRunOutput';
export { projectRelativePath } from './codeProgramPaths';
export { TrialRunPanel } from './TrialRunPanel';
export type { TrialRunPanelProps } from './TrialRunPanel';
export {
  getHighlightTokenClassName,
  tokenizeCode,
  tokenizeCodeLine,
} from './codeHighlight';
export type { HighlightToken, HighlightTokenKind } from './codeHighlight';
export { MarkdownDocumentViewer } from './outputs/MarkdownDocumentViewer';
export type { MarkdownDocumentViewerProps } from './outputs/MarkdownDocumentViewer';
export { UnifiedDiffViewer } from './outputs/UnifiedDiffViewer';
export type { UnifiedDiffViewerProps } from './outputs/UnifiedDiffViewer';
export { ArtifactPreviewDrawer } from './outputs/ArtifactPreviewDrawer';
export type { ArtifactPreviewDrawerProps } from './outputs/ArtifactPreviewDrawer';
export { TestResultsPanel, formatTestDeltaLabel } from './outputs/TestResultsPanel';
export type { TestResultsPanelProps } from './outputs/TestResultsPanel';
export { AssetMediaViewer, MediaRangePlayer } from './outputs/AssetOutputRenderer';
export type {
  AssetMediaViewerProps,
  MediaRangePlayerProps,
  TimestampPinAnchor,
} from './outputs/AssetOutputRenderer';
export { MediaCompareSlider } from './outputs/MediaCompareSlider';
export type { MediaCompareMode, MediaCompareSliderProps } from './outputs/MediaCompareSlider';
export { MediaPinOverlay } from './outputs/MediaPinOverlay';
export type {
  MediaCandidateOption,
  MediaPinItem,
  MediaPinOverlayProps,
} from './outputs/MediaPinOverlay';
export { PluginViewBody, PluginViewRenderer } from './pluginViews/PluginViewRenderer';
export type { PluginViewRendererProps } from './pluginViews/PluginViewRenderer';
export { RunBatchCard, RunsView } from './pluginViews/RunsView';
export type { RunBatchCardProps } from './pluginViews/RunsView';
export { ProposalCard, ProposalsView } from './pluginViews/ProposalsView';
export type { ProposalCardProps } from './pluginViews/ProposalsView';
export type { PluginTracePanelProps } from './pluginViews/PluginTracePanel';

/** The plugin trace panel, loaded only when a run has a plugin trace to show. */
export const loadPluginTracePanel = (): Promise<{
  readonly default: ComponentType<PluginTracePanelProps>;
}> => import('./pluginViews/PluginTracePanel');

export type { CardDiffViewerProps, DiffSide } from './diff/CardDiffViewer';
export { ReviewAdvicePanel } from './diff/ReviewAdvicePanel';
export type { ReviewAdvicePanelProps } from './diff/ReviewAdvicePanel';

/** The card diff viewer, loaded only when a card's review screen opens. */
export const loadCardDiffViewer = (): Promise<{
  readonly default: ComponentType<CardDiffViewerProps>;
}> => import('./diff/CardDiffViewer');

export type { InvocationContextView, InvocationInspectorDrawerProps, InvocationTryView } from './InvocationInspectorDrawer';
export type { ProblemView } from './inspectorSections';

/** The invocation inspector drawer, loaded lazily when inspecting one invocation. */
export const loadInvocationInspectorDrawer = (): Promise<{
  readonly default: ComponentType<InvocationInspectorDrawerProps>;
}> => import('./InvocationInspectorDrawer');

export type { HandoverDrawerProps } from './HandoverDrawer';

/** The handover drawer, loaded only when a flow step's handover opens. */
export const loadHandoverDrawer = (): Promise<{
  readonly default: ComponentType<HandoverDrawerProps>;
}> => import('./HandoverDrawer');
