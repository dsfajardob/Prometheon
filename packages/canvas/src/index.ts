export const CANVAS_READY: boolean = true;

export { FlowWorkbench } from './FlowWorkbench';
export type { FlowWorkbenchProps } from './FlowWorkbench';

export { AppSidebar } from './AppSidebar';
export type { AppSidebarProps } from './AppSidebar';

export { WorkspacePages } from './pages/WorkspacePages';
export type { WorkspacePagesProps } from './pages/WorkspacePages';

export {
  FlowCanvas,
  handleCanvasConnection,
  resolveConnectionEdgeKind,
  toReactFlowEdge,
} from './FlowCanvas';
export type {
  FlowCanvasProps,
  PrometheonFlowNode,
  PrometheonLoopPackageFlowNode,
  PrometheonLoopPackageNodeData,
  PrometheonNodeData,
  PrometheonStandardFlowNode,
  PrometheonStandardNodeData,
  PrometheonTurnGroupFlowNode,
  PrometheonTurnGroupNodeData,
  ToReactFlowEdgeOptions,
} from './FlowCanvas';

export { WorkbenchToolbar } from './WorkbenchToolbar';
export type { WorkbenchToolbarProps } from './WorkbenchToolbar';

export {
  DedicatedFlowGraphView,
  FLOW_PALETTE_MIME_TYPE,
  FlowConfigModal,
  FlowConfirmModal,
  FlowGraphPaletteSidebar,
  FlowTurnsStrip,
  FlowUpperTimelineHeader,
  FlowsDirectoryShelf,
  FlowsOverviewPage,
  MiniFlowGraphPreview,
} from './flows';
export type {
  DedicatedFlowGraphViewProps,
  FlowConfigModalProps,
  FlowConfirmAction,
  FlowConfirmModalProps,
  FlowConfirmTargetKind,
  FlowGraphPaletteSidebarProps,
  FlowPaletteDropPayload,
  FlowPaletteNodeKind,
  FlowTurnsStripProps,
  FlowUpperTimelineHeaderProps,
  FlowsDirectoryShelfProps,
  FlowsOverviewPageProps,
  MiniFlowGraphPreviewProps,
} from './flows';

export { LazyInspectorHost } from './LazyInspectorHost';
export type { LazyInspectorHostProps } from './LazyInspectorHost';

export { createDefaultPluginRegistry } from './registry';
export { resolveApiBaseUrl } from './origin';

export { HomeOverviewPage } from './home';
export type { HomeOverviewPageProps } from './home';

export { NewSessionModal, SessionWorkspace } from './session';
export type { NewSessionModalProps, SessionWorkspaceProps } from './session';

export {
  AgentsTab,
  BaseFlowCanvas,
  FlowsTab,
  FoldersTab,
  InstructionTab,
  ProjectHomePage,
  ProjectWorkspaceView,
  SpecsTab,
  buildBaseFlowTopology,
} from './workspace';
export type {
  AgentCategoryFilter,
  AgentScopeFilter,
  AgentViewMode,
  AgentsTabProps,
  BaseFlowCanvasNode,
  BaseFlowCanvasProps,
  BaseFlowTopology,
  FlowsTabProps,
  FoldersTabProps,
  InstructionTabProps,
  ProjectHomePageProps,
  ProjectWorkspaceViewProps,
  SpecsTabProps,
} from './workspace';
