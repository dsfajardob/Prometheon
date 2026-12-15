import { Fragment, createElement, lazy, useState } from 'react';
import type { ComponentType, LazyExoticComponent, ReactElement } from 'react';
import type {
  CardId,
  CreateSessionCardRequest,
  CreateSessionTurnInput,
  Session,
  SessionTurn,
  SessionViewContext,
  SessionViewId,
  SessionViewPlugin,
  SessionViewProps,
  SyncTurnCardsRequest,
  TurnId,
  TurnOutputRecord,
  UpdateSessionCardRequest,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  isKanbanBoardAvailable,
  useNavigationStore,
  useSessionStore,
} from '@prometheon/domain';
import { AssetsView } from './AssetsView';
import { BoardView } from './BoardView';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { PlanView } from './PlanView';
import { ReplayView } from './ReplayView';
import { SessionGraphView } from './SessionGraphView';
import { SummaryView } from './SummaryView';
import { TimelineView } from './TimelineView';
import { TurnView } from './TurnView';
import { UsageView } from './UsageView';

const alwaysAvailable = (): boolean => true;

function makePlugin(
  id: SessionViewId,
  label: string,
  Component: ComponentType<SessionViewProps>,
  isAvailable: (context: SessionViewContext) => boolean = alwaysAvailable,
): SessionViewPlugin {
  return { id, label, isAvailable, loadComponent: () => Promise.resolve({ default: Component }) };
}

const makeUpdateCard =
  (sessionId: Session['id']) =>
  async (cardId: CardId, req: UpdateSessionCardRequest): Promise<void> => {
    await useSessionStore.getState().updateCard(sessionId, cardId, req);
  };

const makeOpenTurn =
  (onSelectTurn: (turnId: TurnId) => void, onOpenView: (viewId: SessionViewId) => void) =>
  (turnId: TurnId): void => {
    onSelectTurn(turnId);
    onOpenView('turn');
  };

function SummarySessionView({ session }: SessionViewProps): ReactElement {
  return createElement(SummaryView, {
    session,
    onRemoveCard: async (cardId: CardId) => {
      await useSessionStore.getState().removeCard(session.id, cardId);
    },
  });
}

function TurnSessionView({ session, agents, flows, selectedTurnId, onOpenView }: SessionViewProps): ReactElement {
  const [editingTurn, setEditingTurn] = useState<SessionTurn | null>(null);
  const turn =
    session.turns.find((item) => item.id === selectedTurnId) ??
    session.turns.find((item) => item.id === session.active_turn_id) ??
    session.turns[0] ??
    null;
  const handleUpdateTurn = async (turnId: TurnId, req: UpdateSessionTurnRequest): Promise<void> => {
    await useSessionStore.getState().updateTurn(session.id, turnId, req);
  };

  return createElement(
    Fragment,
    null,
    createElement(TurnView, {
      session,
      turn,
      agents,
      kanbanAvailable: isKanbanBoardAvailable({ session, agents, flows }),
      onOpenBoard: () => {
        onOpenView('board');
      },
      onSyncTurnCards: (turnId: TurnId, req: SyncTurnCardsRequest) =>
        useSessionStore.getState().syncTurnCards(session.id, turnId, req),
      onEditTurn: setEditingTurn,
      onUpdateTurn: handleUpdateTurn,
      onCompleteTurn: async (turnId: TurnId, optionalOutput?: TurnOutputRecord | null) => {
        await useSessionStore.getState().executeOrAdvanceTurn(session.id, turnId, optionalOutput);
      },
    }),
    createElement(PersonalizedTurnDialog, {
      isOpen: editingTurn !== null,
      mode: 'edit',
      initialTurn: editingTurn,
      defaultRound: Math.max(1, session.current_round),
      agents,
      onClose: () => {
        setEditingTurn(null);
      },
      onCreateTurn: () => {},
      onUpdateTurn: handleUpdateTurn,
    }),
  );
}

function BoardSessionView({ session, agents, onSelectTurn, onOpenView }: SessionViewProps): ReactElement {
  return createElement(BoardView, {
    session,
    agents,
    onAddCard: async (req: CreateSessionCardRequest) => {
      await useSessionStore.getState().addCard(session.id, req);
    },
    onUpdateCard: makeUpdateCard(session.id),
    onSelectTurn: makeOpenTurn(onSelectTurn, onOpenView),
  });
}

function PlanSessionView({ session }: SessionViewProps): ReactElement {
  return createElement(PlanView, { session, onUpdateCard: makeUpdateCard(session.id) });
}

function GraphSessionView({ session, agents, selectedTurnId, onSelectTurn, onOpenView }: SessionViewProps): ReactElement {
  const [addTurnOpen, setAddTurnOpen] = useState<boolean>(false);

  return createElement(
    Fragment,
    null,
    createElement(SessionGraphView, {
      session,
      selectedTurnId,
      onSelectTurn,
      onOpenTurnTab: makeOpenTurn(onSelectTurn, onOpenView),
      onOpenAddTurn: () => {
        setAddTurnOpen(true);
      },
    }),
    createElement(PersonalizedTurnDialog, {
      isOpen: addTurnOpen,
      mode: 'create',
      initialTurn: null,
      defaultRound: Math.max(1, session.current_round),
      agents,
      onClose: () => {
        setAddTurnOpen(false);
      },
      onCreateTurn: async (input: CreateSessionTurnInput) => {
        const updated = await useSessionStore.getState().addTurn(session.id, input);
        const added = updated?.turns[updated.turns.length - 1];
        if (added !== undefined) {
          onSelectTurn(added.id);
        }
      },
    }),
  );
}

function UsageSessionView({ session }: SessionViewProps): ReactElement {
  return createElement(UsageView, {
    session,
    onOpenGlobalDashboard: () => {
      const nav = useNavigationStore.getState();
      nav.closeSession();
      nav.setActivePage('dashboard');
    },
  });
}

function AssetsSessionView({ session }: SessionViewProps): ReactElement {
  return createElement(AssetsView, { session });
}

function TimelineSessionView({ session, onSelectTurn, onOpenView }: SessionViewProps): ReactElement {
  return createElement(TimelineView, { session, onSelectTurn: makeOpenTurn(onSelectTurn, onOpenView) });
}

function ReplaySessionView({ session }: SessionViewProps): ReactElement {
  return createElement(ReplayView, { session });
}

export const summarySessionViewPlugin: SessionViewPlugin = makePlugin('summary', 'Summary', SummarySessionView);
export const turnSessionViewPlugin: SessionViewPlugin = makePlugin('turn', 'Turn', TurnSessionView);
export const boardSessionViewPlugin: SessionViewPlugin = makePlugin('board', 'Board', BoardSessionView, isKanbanBoardAvailable);
export const planSessionViewPlugin: SessionViewPlugin = makePlugin('plan', 'Plan', PlanSessionView);
export const graphSessionViewPlugin: SessionViewPlugin = makePlugin('graph', 'Graph', GraphSessionView);
export const usageSessionViewPlugin: SessionViewPlugin = makePlugin('usage', 'Usage', UsageSessionView);
export const assetsSessionViewPlugin: SessionViewPlugin = makePlugin('assets', 'Assets', AssetsSessionView);
export const timelineSessionViewPlugin: SessionViewPlugin = makePlugin('timeline', 'Timeline', TimelineSessionView);
export const replaySessionViewPlugin: SessionViewPlugin = makePlugin('replay', 'Replay', ReplaySessionView);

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

export type ResolvedSessionView =
  | { readonly lazy: false; readonly Component: ComponentType<SessionViewProps> }
  | { readonly lazy: true; readonly Component: LazyExoticComponent<ComponentType<SessionViewProps>> };

const loadedSessionViews = new WeakMap<SessionViewPlugin, ComponentType<SessionViewProps>>();
const lazySessionViews = new WeakMap<SessionViewPlugin, LazyExoticComponent<ComponentType<SessionViewProps>>>();

for (const plugin of STARTER_SESSION_VIEW_PLUGINS) {
  void plugin.loadComponent().then((mod) => {
    if (!lazySessionViews.has(plugin)) {
      loadedSessionViews.set(plugin, mod.default);
    }
  });
}

export function resolveSessionView(plugin: SessionViewPlugin): ResolvedSessionView {
  const loaded = loadedSessionViews.get(plugin);
  if (loaded !== undefined) {
    return { lazy: false, Component: loaded };
  }
  let lazyComp = lazySessionViews.get(plugin);
  if (lazyComp === undefined) {
    lazyComp = lazy(() => plugin.loadComponent());
    lazySessionViews.set(plugin, lazyComp);
  }
  return { lazy: true, Component: lazyComp };
}
