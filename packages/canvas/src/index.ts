export const CANVAS_READY: boolean = true;

export { FlowWorkbench } from './FlowWorkbench';
export type { FlowWorkbenchProps } from './FlowWorkbench';

export {
  FlowCanvas,
  handleCanvasConnection,
  resolveConnectionEdgeKind,
  toReactFlowEdge,
} from './FlowCanvas';
export type {
  FlowCanvasProps,
  PrometheonFlowNode,
  PrometheonNodeData,
} from './FlowCanvas';

export { WorkbenchToolbar } from './WorkbenchToolbar';
export type { WorkbenchToolbarProps } from './WorkbenchToolbar';

export { LazyInspectorHost } from './LazyInspectorHost';
export type { LazyInspectorHostProps } from './LazyInspectorHost';

export { createDefaultPluginRegistry } from './registry';
export { resolveApiBaseUrl } from './origin';
