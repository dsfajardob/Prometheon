import type { ComponentType } from 'react';
import type {
  InspectorPanelProps,
  InspectorPlugin,
} from '@prometheon/contracts';

export const nodeInspectorPlugin: InspectorPlugin = {
  id: 'prometheon-node-inspector',
  label: 'Node Inspector',
  supports: (): boolean => true,
  loadComponent: (): Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }> => import('./NodeInspectorDrawer'),
};

export const STARTER_INSPECTOR_PLUGINS: readonly InspectorPlugin[] = [
  nodeInspectorPlugin,
];

export { NodeInspectorDrawer, formatBreakReason } from './NodeInspectorDrawer';

export { XtermLogViewer, formatLogChunkForXterm } from './XtermLogViewer';
export type { XtermLogViewerProps } from './XtermLogViewer';

export {
  AssetAndDiffPanel,
  extractAssetHandles,
  extractWorkspaceSnapshots,
  formatBytes,
  summarizeUnifiedDiff,
} from './AssetAndDiffPanel';
export type {
  AssetAndDiffPanelProps,
  AssetHandleEntry,
  DiffStatSummary,
  WorkspaceSnapshotEntry,
} from './AssetAndDiffPanel';
