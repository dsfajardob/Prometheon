import { useMemo } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type { FlowGraph, PluginRegistry, SessionViewContext, SessionViewId, SessionViewPlugin } from '@prometheon/contracts';
import { useAgentRosterStore, useFlowGraphStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { translate, useI18n } from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';

/**
 * One row of the palette's "This session" group: a view of the open session. Only views are
 * listed; nothing here pauses, resumes, delivers, archives or answers (a state change stays a click).
 */
export interface SessionViewCommand {
  readonly id: string;
  readonly viewId: SessionViewId;
  readonly label: string;
  readonly keywords: readonly string[];
  /** The view on screen: listed where its tab is, but selecting it goes nowhere. */
  readonly current: boolean;
}

/** What the palette needs of the open session: its views, and how to show one. */
export interface ThisSessionCommands {
  readonly views: readonly SessionViewCommand[];
  readonly onOpenView: (viewId: SessionViewId) => void;
}

/** A view's name as its tab shows it: the catalog's word, unless a plugin gave its own label. */
export function sessionViewLabel(view: SessionViewPlugin, t: UseI18nResult['t']): string {
  return view.label === translate('en', `session.view.${view.id}`) ? t(`session.view.${view.id}`) : view.label;
}

/**
 * The views the session's tab bar shows, in its order: the registry's views whose own
 * `isAvailable` holds for the context the workspace reads. The one on screen is the tab bar's: the
 * active tab, or the first view when that tab does not apply to this session.
 */
export function sessionViewCommands(
  views: readonly SessionViewPlugin[],
  context: SessionViewContext,
  activeTab: SessionViewId,
  t: UseI18nResult['t'],
): readonly SessionViewCommand[] {
  const visible = views.filter((view) => view.isAvailable(context));
  const shown = visible.find((view) => view.id === activeTab) ?? visible[0];
  return visible.map((view): SessionViewCommand => {
    const label = sessionViewLabel(view, t);
    return { id: `session-view-${view.id}`, viewId: view.id, label, keywords: [label, view.id], current: view === shown };
  });
}

/** Shows a view of the open session as its tab does: an expanded card diff closes first. */
export function openSessionView(viewId: SessionViewId): void {
  useSessionStore.getState().closeCardDiff();
  useNavigationStore.getState().setActiveSessionTab(viewId);
}

export interface ThisSessionInput {
  /** Whether the palette is open: a closed command line follows no store. */
  readonly open: boolean;
  readonly registry: PluginRegistry;
  readonly flowTemplates: readonly FlowGraph[];
  readonly createdFlows: readonly FlowGraph[];
  /** The rule that gives the session workspace its flows, so the palette sees the same Board. */
  readonly mergeFlows: (templates: readonly FlowGraph[], created: readonly FlowGraph[], active: FlowGraph) => readonly FlowGraph[];
}

/**
 * "This session" while the palette is open over a session, else `undefined`. The context is the
 * one the session's tab bar reads: the listed session, the roster's agents and the known flows with
 * the live graph on top. Nothing is read while the palette is closed, so graph edits do not
 * re-render an always-mounted command line.
 */
export function useThisSessionCommands(input: ThisSessionInput): ThisSessionCommands | undefined {
  const { open, registry, flowTemplates, createdFlows, mergeFlows } = input;
  const { t } = useI18n();
  const sessionId = useNavigationStore((state) => (open && state.activePage === 'home' ? state.activeSessionId : null));
  const activeTab = useNavigationStore((state) => state.activeSessionTab);
  const session = useSessionStore((state) => (sessionId === null ? null : (state.sessions.find((s) => s.id === sessionId) ?? null)));
  const agents = useAgentRosterStore((state) => state.agents);
  // The live graph as `useActiveFlowGraph` reads it, only while a session is listed.
  const graph = useFlowGraphStore(useShallow((state) => (session === null
    ? null
    : { flowId: state.flowId, name: state.name, description: state.description, nodes: state.nodes, edges: state.edges, flowUiMeta: state.flowUiMeta })));
  return useMemo((): ThisSessionCommands | undefined => {
    if (session === null || graph === null) return undefined;
    const active: FlowGraph = {
      id: graph.flowId,
      name: graph.name,
      description: graph.description,
      nodes: [...graph.nodes],
      edges: [...graph.edges],
      ...(graph.flowUiMeta !== null ? { ui_meta: graph.flowUiMeta } : {}),
    };
    const context: SessionViewContext = { session, agents, flows: mergeFlows(flowTemplates, createdFlows, active) };
    return { views: sessionViewCommands(registry.listSessionViews(), context, activeTab, t), onOpenView: openSessionView };
  }, [session, graph, agents, flowTemplates, createdFlows, mergeFlows, registry, activeTab, t]);
}
