import type {
  SessionViewContext,
  SessionViewId,
  SessionViewPlugin,
} from '@prometheon/contracts';
import { isKanbanBoardAvailable } from '@prometheon/domain';

const alwaysAvailable = (): boolean => true;

function makeViewPlugin(
  id: SessionViewId,
  label: string,
  loadComponent: SessionViewPlugin['loadComponent'],
  isAvailable: (context: SessionViewContext) => boolean = alwaysAvailable,
): SessionViewPlugin {
  return { id, label, isAvailable, loadComponent };
}

export const summarySessionViewPlugin: SessionViewPlugin = makeViewPlugin('summary', 'Summary', () => import('./SummaryView'));
export const turnSessionViewPlugin: SessionViewPlugin = makeViewPlugin('turn', 'Turn', () => import('./TurnView'));
export const boardSessionViewPlugin: SessionViewPlugin = makeViewPlugin('board', 'Board', () => import('./BoardView'), isKanbanBoardAvailable);
export const planSessionViewPlugin: SessionViewPlugin = makeViewPlugin('plan', 'Plan', () => import('./PlanView'));
export const graphSessionViewPlugin: SessionViewPlugin = makeViewPlugin('graph', 'Graph', () => import('./SessionGraphView'));
export const usageSessionViewPlugin: SessionViewPlugin = makeViewPlugin('usage', 'Usage', () => import('./UsageView'));
export const assetsSessionViewPlugin: SessionViewPlugin = makeViewPlugin('assets', 'Assets', () => import('./AssetsView'));
export const timelineSessionViewPlugin: SessionViewPlugin = makeViewPlugin('timeline', 'Timeline', () => import('./TimelineView'));
export const replaySessionViewPlugin: SessionViewPlugin = makeViewPlugin('replay', 'Replay', () => import('./ReplayView'));

export const STARTER_SESSION_VIEW_PLUGINS: readonly SessionViewPlugin[] = [
  summarySessionViewPlugin,
  turnSessionViewPlugin,
  boardSessionViewPlugin,
  planSessionViewPlugin,
  graphSessionViewPlugin,
  usageSessionViewPlugin,
  assetsSessionViewPlugin,
  timelineSessionViewPlugin,
  replaySessionViewPlugin,
];
