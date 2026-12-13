import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type { SessionViewTab } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import type {
  AgentProfile,
  CardId,
  CommitAuthorMode,
  CreateSessionCardRequest,
  CreateSessionTurnInput,
  DeliveryPolicy,
  Session,
  SessionTurn,
  TurnId,
  TurnOutputRecord,
  UpdateSessionCardRequest,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  ArrowLeft,
  Check,
  Copy,
  GitBranch,
  Pencil,
  Plus,
  Undo2,
  Zap,
} from 'lucide-react';
import { AssetsView } from './AssetsView';
import { BoardView } from './BoardView';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { PlanView } from './PlanView';
import { ReplayView } from './ReplayView';
import { formatSessionStatusDotClass } from './sessionFormatters';
import { SessionGraphView } from './SessionGraphView';
import { SessionTurnLine } from './SessionTurnLine';
import { SummaryView } from './SummaryView';
import { TimelineView } from './TimelineView';
import { TurnView } from './TurnView';
import { UsageView } from './UsageView';

export interface SessionWorkspaceProps {
  readonly session: Session;
  readonly activeTab: SessionViewTab;
  readonly agents: readonly AgentProfile[];
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onChangeTab: (tab: SessionViewTab) => void;
  readonly onBackToHome: () => void;
  readonly onOpenGlobalDashboard?: (() => void) | undefined;
  readonly onCopyToProject?: ((session: Session) => void) | undefined;
}

const DELIVERY_POLICY_LABELS: Readonly<Record<DeliveryPolicy, string>> = {
  AfterEachRoundIntegration:
    'After each round, once Integration has passed',
  AfterFinalTurn: 'After final turn',
  Manual: 'Manual',
};

const ALL_DELIVERY_POLICIES: readonly DeliveryPolicy[] = [
  'AfterEachRoundIntegration',
  'AfterFinalTurn',
  'Manual',
];

const COMMIT_AUTHOR_LABELS: Readonly<Record<CommitAuthorMode, string>> = {
  KeepAgentName: "Keep the agent's name",
  UseGitConfig: 'Use git config',
};

const ALL_COMMIT_AUTHOR_MODES: readonly CommitAuthorMode[] = [
  'KeepAgentName',
  'UseGitConfig',
];

function formatTabLabel(tab: SessionViewTab): string {
  switch (tab) {
    case 'summary':
      return 'Summary';
    case 'turn':
      return 'Turn';
    case 'board':
      return 'Board';
    case 'plan':
      return 'Plan';
    case 'graph':
      return 'Graph';
    case 'usage':
      return 'Usage';
    case 'assets':
      return 'Assets';
    case 'timeline':
      return 'Timeline';
    case 'replay':
      return 'Replay';
    default: {
      const unreachable: never = tab;
      return unreachable;
    }
  }
}

export function SessionWorkspace(props: SessionWorkspaceProps): ReactElement {
  const {
    session,
    activeTab,
    agents,
    spec003Client,
    onChangeTab,
    onBackToHome,
    onOpenGlobalDashboard,
    onCopyToProject,
  } = props;

  const [selectedTurnId, setSelectedTurnId] = useState<TurnId | null>(
    session.active_turn_id ?? session.turns[0]?.id ?? null,
  );
  const [editingTitle, setEditingTitle] = useState<boolean>(false);
  const [titleDraft, setTitleDraft] = useState<string>(session.title);
  const [turnDialogState, setTurnDialogState] = useState<
    | { readonly open: false }
    | { readonly open: true; readonly mode: 'create'; readonly turn: null }
    | {
        readonly open: true;
        readonly mode: 'edit';
        readonly turn: SessionTurn;
      }
  >({ open: false });
  const [deliveryNotice, setDeliveryNotice] = useState<string | null>(null);

  const resolvedSelectedTurn = useMemo<SessionTurn | null>(() => {
    const matched = session.turns.find((t) => t.id === selectedTurnId);
    if (matched !== undefined) {
      return matched;
    }
    const activeMatched = session.turns.find(
      (t) => t.id === session.active_turn_id,
    );
    return activeMatched ?? session.turns[0] ?? null;
  }, [session.turns, session.active_turn_id, selectedTurnId]);

  const doneCardsCount = session.cards.filter(
    (card) => card.column === 'Done',
  ).length;
  const doneTurnsCount = session.turns.filter(
    (turn) => turn.status === 'Done',
  ).length;
  const waitingItemsCount =
    session.turns.filter((t) => t.status === 'WaitingForYou').length +
    session.cards.filter(
      (c) => c.column === 'HumanReview' || c.column === 'Blocked',
    ).length;

  const progressSummaryText =
    session.cards.length > 0
      ? `${String(doneCardsCount)} of ${String(session.cards.length)} cards are done`
      : `${String(doneTurnsCount)} of ${String(session.turns.length)} turns done`;

  const handleRenameSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = titleDraft.trim();
    setEditingTitle(false);
    if (trimmed.length === 0 || trimmed === session.title) {
      setTitleDraft(session.title);
      return;
    }
    void useSessionStore
      .getState()
      .updateSession(session.id, { title: trimmed }, spec003Client);
  };

  const handleToggleYolo = (): void => {
    void useSessionStore
      .getState()
      .updateSession(
        session.id,
        { yolo_enabled: !session.yolo_enabled },
        spec003Client,
      );
  };

  const handleDeliverNow = (): void => {
    const nextRound = Math.max(session.delivered_round + 1, session.current_round);
    void useSessionStore
      .getState()
      .updateSession(
        session.id,
        { delivered_round: nextRound },
        spec003Client,
      );
    setDeliveryNotice(`Delivered round ${String(nextRound)}.`);
  };

  const handleTakeBackDelivery = (): void => {
    const nextRound = Math.max(0, session.delivered_round - 1);
    void useSessionStore
      .getState()
      .updateSession(
        session.id,
        { delivered_round: nextRound },
        spec003Client,
      );
    setDeliveryNotice(
      nextRound === 0
        ? `Took back delivery of ${session.project_name}.`
        : `Reverted delivery to round ${String(nextRound)}.`,
    );
  };

  const handleCreateTurn = async (
    input: CreateSessionTurnInput,
  ): Promise<void> => {
    const updated = await useSessionStore
      .getState()
      .addTurn(session.id, input, spec003Client);
    if (updated !== null) {
      const added = updated.turns[updated.turns.length - 1];
      if (added !== undefined) {
        setSelectedTurnId(added.id);
      }
    }
  };

  const handleUpdateTurn = async (
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
  ): Promise<void> => {
    await useSessionStore
      .getState()
      .updateTurn(session.id, turnId, req, spec003Client);
  };

  const handleCompleteTurn = async (
    turnId: TurnId,
    optionalOutput?: TurnOutputRecord | null,
  ): Promise<void> => {
    await useSessionStore
      .getState()
      .executeOrAdvanceTurn(session.id, turnId, optionalOutput, spec003Client);
  };

  const handleAddCard = async (
    req: CreateSessionCardRequest,
  ): Promise<void> => {
    await useSessionStore
      .getState()
      .addCard(session.id, req, spec003Client);
  };

  const handleUpdateCard = async (
    cardId: CardId,
    req: UpdateSessionCardRequest,
  ): Promise<void> => {
    await useSessionStore
      .getState()
      .updateCard(session.id, cardId, req, spec003Client);
  };

  const handleRemoveCard = async (cardId: CardId): Promise<void> => {
    await useSessionStore
      .getState()
      .removeCard(session.id, cardId, spec003Client);
  };

  return (
    <div
      data-testid="session-workspace"
      className="flex min-h-screen flex-col bg-[#0b0b0d] text-zinc-100"
    >
      {/* Row 1: Session Header */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800/80 bg-[#0b0b0d] px-4 py-2.5">
        <div className="flex min-w-0 flex-1 items-center gap-2.5">
          <button
            type="button"
            data-testid="session-back-home"
            onClick={onBackToHome}
            className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs font-medium text-zinc-300 hover:border-zinc-700 hover:text-zinc-100"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            Home
          </button>

          <span
            className={`h-2.5 w-2.5 shrink-0 rounded-full ${formatSessionStatusDotClass(session.status)}`}
            title={session.status}
          />

          {editingTitle ? (
            <form
              onSubmit={handleRenameSubmit}
              className="flex items-center gap-1.5"
            >
              <input
                type="text"
                data-testid="session-title-input"
                value={titleDraft}
                onChange={(e) => {
                  setTitleDraft(e.target.value);
                }}
                autoFocus
                className="w-72 rounded border border-zinc-700 bg-[#121215] px-2 py-0.5 text-sm font-semibold text-zinc-100 focus:outline-none"
              />
              <button
                type="submit"
                aria-label="Save session title"
                className="rounded border border-zinc-700 bg-zinc-900 p-1 text-emerald-400 hover:bg-zinc-800"
              >
                <Check className="h-3.5 w-3.5" />
              </button>
            </form>
          ) : (
            <div className="flex min-w-0 items-center gap-1.5">
              <h1
                data-testid="session-title"
                className="truncate text-sm font-semibold text-zinc-100"
              >
                {session.title}
              </h1>
              <button
                type="button"
                aria-label="Rename session"
                data-testid="session-rename-button"
                onClick={() => {
                  setTitleDraft(session.title);
                  setEditingTitle(true);
                }}
                className="shrink-0 rounded p-1 text-zinc-500 hover:bg-zinc-900 hover:text-zinc-200"
              >
                <Pencil className="h-3 w-3" />
              </button>
            </div>
          )}

          <span className="hidden shrink-0 text-xs text-zinc-400 xl:inline">
            {progressSummaryText}
          </span>

          <span className="shrink-0 rounded border border-zinc-800 bg-[#121215] px-2 py-0.5 text-[11px] font-medium text-zinc-300">
            {session.project_name}
          </span>

          <span className="hidden max-w-xs truncate text-xs text-zinc-500 lg:inline">
            Spec: {session.brief}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <button
            type="button"
            data-testid="session-yolo-toggle"
            onClick={handleToggleYolo}
            className={
              session.yolo_enabled
                ? 'inline-flex items-center gap-1 rounded-lg border border-amber-500/40 bg-amber-500/10 px-2.5 py-1 text-xs font-medium text-amber-300'
                : 'inline-flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs font-medium text-zinc-300 hover:border-zinc-700'
            }
          >
            <Zap className="h-3 w-3" />
            {session.yolo_enabled ? 'YOLO on' : 'YOLO off'}
          </button>

          <span className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300">
            {waitingItemsCount > 0
              ? `Review later: ${String(waitingItemsCount)}`
              : 'Review later'}
          </span>

          <button
            type="button"
            data-testid="session-add-turn-button"
            onClick={() => {
              setTurnDialogState({ open: true, mode: 'create', turn: null });
            }}
            className="inline-flex items-center gap-1 rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-xs font-medium text-zinc-100 hover:bg-zinc-800"
          >
            <Plus className="h-3.5 w-3.5" />
            Add turn
          </button>
        </div>
      </header>

      {/* Row 2: Delivery Strip */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-800/80 bg-[#0d0d10] px-4 py-2 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-zinc-400">
            Delivered, round {String(session.delivered_round)}
          </span>

          <button
            type="button"
            data-testid="session-deliver-now"
            onClick={handleDeliverNow}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
          >
            <GitBranch className="h-3 w-3 text-zinc-400" />
            Deliver now
          </button>

          <select
            aria-label="Delivery policy"
            value={session.delivery_policy}
            onChange={(e) => {
              const val = e.target.value;
              if (
                val === 'AfterEachRoundIntegration' ||
                val === 'AfterFinalTurn' ||
                val === 'Manual'
              ) {
                void useSessionStore
                  .getState()
                  .updateSession(
                    session.id,
                    { delivery_policy: val },
                    spec003Client,
                  );
              }
            }}
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-200 focus:outline-none"
          >
            {ALL_DELIVERY_POLICIES.map((policy) => (
              <option key={policy} value={policy}>
                {DELIVERY_POLICY_LABELS[policy]}
              </option>
            ))}
          </select>

          <select
            aria-label="Commit author mode"
            value={session.commit_author_mode}
            onChange={(e) => {
              const val = e.target.value;
              if (val === 'KeepAgentName' || val === 'UseGitConfig') {
                void useSessionStore
                  .getState()
                  .updateSession(
                    session.id,
                    { commit_author_mode: val },
                    spec003Client,
                  );
              }
            }}
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-200 focus:outline-none"
          >
            {ALL_COMMIT_AUTHOR_MODES.map((mode) => (
              <option key={mode} value={mode}>
                {COMMIT_AUTHOR_LABELS[mode]}
              </option>
            ))}
          </select>

          <button
            type="button"
            onClick={() => {
              if (onCopyToProject !== undefined) {
                onCopyToProject(session);
              } else {
                setDeliveryNotice(
                  `Prepared session copy for ${session.project_name}.`,
                );
              }
            }}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300 hover:border-zinc-700 hover:text-zinc-100"
          >
            <Copy className="h-3 w-3 text-zinc-400" />
            Copy to project...
          </button>

          <button
            type="button"
            onClick={handleTakeBackDelivery}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300 hover:border-zinc-700 hover:text-zinc-100"
          >
            <Undo2 className="h-3 w-3 text-zinc-400" />
            Take back the delivery of {session.project_name}
          </button>
        </div>

        {deliveryNotice !== null ? (
          <span className="text-[11px] text-emerald-300">{deliveryNotice}</span>
        ) : null}
      </div>

      {/* Interactive Personalized Turn Line */}
      <SessionTurnLine
        session={session}
        selectedTurnId={resolvedSelectedTurn?.id ?? null}
        onSelectTurn={(turnId) => {
          setSelectedTurnId(turnId);
        }}
        onOpenAddTurn={() => {
          setTurnDialogState({ open: true, mode: 'create', turn: null });
        }}
      />

      {/* 9-Tab Menu Bar (NEVER includes Retrospective) */}
      <nav
        aria-label="Session views"
        data-testid="session-menu-tabs"
        className="flex items-center gap-5 border-b border-zinc-800/80 bg-[#0b0b0d] px-6"
      >
        {SESSION_VIEW_TABS.map((tab) => {
          const isActive = activeTab === tab;
          return (
            <button
              key={tab}
              type="button"
              data-testid={`session-tab-${tab}`}
              aria-current={isActive ? 'page' : undefined}
              onClick={() => {
                onChangeTab(tab);
              }}
              className={
                isActive
                  ? 'border-b-2 border-zinc-100 py-2.5 text-xs font-medium text-zinc-100'
                  : 'border-b-2 border-transparent py-2.5 text-xs text-zinc-400 transition-colors hover:text-zinc-200'
              }
            >
              {formatTabLabel(tab)}
            </button>
          );
        })}
      </nav>

      {/* Active View Panel */}
      <main className="flex-1 overflow-y-auto bg-[#0b0b0d]">
        {activeTab === 'summary' ? (
          <SummaryView session={session} onRemoveCard={handleRemoveCard} />
        ) : activeTab === 'turn' ? (
          <TurnView
            session={session}
            turn={resolvedSelectedTurn}
            onEditTurn={(turn) => {
              setTurnDialogState({ open: true, mode: 'edit', turn });
            }}
            onUpdateTurn={handleUpdateTurn}
            onCompleteTurn={handleCompleteTurn}
          />
        ) : activeTab === 'board' ? (
          <BoardView
            session={session}
            agents={agents}
            onAddCard={handleAddCard}
            onUpdateCard={handleUpdateCard}
          />
        ) : activeTab === 'plan' ? (
          <PlanView session={session} onUpdateCard={handleUpdateCard} />
        ) : activeTab === 'graph' ? (
          <SessionGraphView
            session={session}
            selectedTurnId={resolvedSelectedTurn?.id ?? null}
            onSelectTurn={(turnId) => {
              setSelectedTurnId(turnId);
            }}
            onOpenTurnTab={(turnId) => {
              setSelectedTurnId(turnId);
              onChangeTab('turn');
            }}
            onOpenAddTurn={() => {
              setTurnDialogState({ open: true, mode: 'create', turn: null });
            }}
          />
        ) : activeTab === 'usage' ? (
          <UsageView
            session={session}
            onOpenGlobalDashboard={onOpenGlobalDashboard}
          />
        ) : activeTab === 'assets' ? (
          <AssetsView session={session} />
        ) : activeTab === 'timeline' ? (
          <TimelineView
            session={session}
            onSelectTurn={(turnId) => {
              setSelectedTurnId(turnId);
              onChangeTab('turn');
            }}
          />
        ) : activeTab === 'replay' ? (
          <ReplayView session={session} />
        ) : (
          (activeTab satisfies never)
        )}
      </main>

      <PersonalizedTurnDialog
        isOpen={turnDialogState.open}
        mode={turnDialogState.open ? turnDialogState.mode : 'create'}
        initialTurn={turnDialogState.open ? turnDialogState.turn : null}
        defaultRound={Math.max(1, session.current_round)}
        agents={agents}
        onClose={() => {
          setTurnDialogState({ open: false });
        }}
        onCreateTurn={handleCreateTurn}
        onUpdateTurn={handleUpdateTurn}
      />
    </div>
  );
}
