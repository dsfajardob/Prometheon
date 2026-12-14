import { useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { SESSION_VIEW_TABS } from '@prometheon/contracts';
import type { SessionViewTab } from '@prometheon/contracts';
import {
  defaultDefinitionRegistry,
  isKanbanBoardAvailable,
  useFlowGraphStore,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import type {
  AgentProfile,
  CardId,
  CommitAuthorMode,
  CreateSessionCardRequest,
  CreateSessionTurnInput,
  DeliveryPolicy,
  FlowGraph,
  Session,
  SessionStatus,
  SessionTurn,
  SyncTurnCardsRequest,
  TurnId,
  TurnOutputRecord,
  UpdateSessionCardRequest,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  Button,
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@prometheon/ui';
import {
  ArrowLeft,
  Check,
  ChevronDown,
  Copy,
  GitBranch,
  Pause,
  Pencil,
  Play,
  Plus,
  Undo2,
  Zap,
} from 'lucide-react';
import { AssetsView } from './AssetsView';
import { BoardView } from './BoardView';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { PlanView } from './PlanView';
import { ReplayView } from './ReplayView';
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
  readonly flows?: readonly FlowGraph[] | undefined;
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

function getSessionStatusDotClass(status: SessionStatus): string {
  switch (status) {
    case 'Completed':
    case 'Running':
      return 'bg-status-success';
    case 'NeedsYou':
      return 'bg-status-warning';
    case 'Paused':
      return 'bg-status-idle';
    case 'Failed':
      return 'bg-status-error';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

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
    flows,
    spec003Client,
    onChangeTab,
    onBackToHome,
    onOpenGlobalDashboard,
    onCopyToProject,
  } = props;

  const activeFlowId = useFlowGraphStore((state) => state.flowId);
  const activeFlowName = useFlowGraphStore((state) => state.name);
  const activeFlowDescription = useFlowGraphStore((state) => state.description);
  const activeFlowNodes = useFlowGraphStore((state) => state.nodes);
  const activeFlowEdges = useFlowGraphStore((state) => state.edges);
  const activeFlowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);

  const activeStoreFlow = useMemo<FlowGraph>(
    () => ({
      id: activeFlowId,
      name: activeFlowName,
      description: activeFlowDescription,
      nodes: [...activeFlowNodes],
      edges: [...activeFlowEdges],
      ...(activeFlowUiMeta !== null ? { ui_meta: activeFlowUiMeta } : {}),
    }),
    [
      activeFlowId,
      activeFlowName,
      activeFlowDescription,
      activeFlowNodes,
      activeFlowEdges,
      activeFlowUiMeta,
    ],
  );

  const resolvedFlows = useMemo<readonly FlowGraph[]>(() => {
    if (flows !== undefined) {
      return flows;
    }
    return [
      activeStoreFlow,
      ...defaultDefinitionRegistry.listCreatedFlows(),
      ...defaultDefinitionRegistry.listFlowTemplates(),
    ];
  }, [flows, activeStoreFlow]);

  const kanbanAvailable = useMemo<boolean>(
    () => isKanbanBoardAvailable({ session, agents, flows: resolvedFlows }),
    [session, agents, resolvedFlows],
  );

  const visibleTabs = useMemo<readonly SessionViewTab[]>(
    () =>
      kanbanAvailable
        ? SESSION_VIEW_TABS
        : SESSION_VIEW_TABS.filter((tab) => tab !== 'board'),
    [kanbanAvailable],
  );

  useEffect(() => {
    if (!kanbanAvailable && activeTab === 'board') {
      onChangeTab('summary');
    }
  }, [kanbanAvailable, activeTab, onChangeTab]);

  const effectiveTab: SessionViewTab =
    !kanbanAvailable && activeTab === 'board' ? 'summary' : activeTab;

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

  const handleSyncTurnCards = async (
    turnId: TurnId,
    req: SyncTurnCardsRequest,
  ): Promise<Session | null> => {
    return useSessionStore
      .getState()
      .syncTurnCards(session.id, turnId, req, spec003Client);
  };

  const handleTogglePauseResume = (): void => {
    const nextStatus = session.status === 'Paused' ? 'Running' : 'Paused';
    void useSessionStore
      .getState()
      .updateSession(session.id, { status: nextStatus }, spec003Client);
  };

  const deliveryStateLabel =
    session.delivered_round > 0
      ? `Delivered · round ${String(session.delivered_round)}`
      : 'Not delivered';

  const quietFieldClass =
    'h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25';

  return (
    <div
      data-testid="session-workspace"
      className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-background text-foreground"
    >
      {/* Row 1: Session header */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 pt-3 pb-1">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Button
            variant="ghost"
            size="sm"
            testId="session-back-home"
            onClick={onBackToHome}
            className="-ml-1"
          >
            <ArrowLeft />
            Home
          </Button>

          <span
            className={`size-2 shrink-0 rounded-full ${getSessionStatusDotClass(session.status)}`}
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
                className="h-8 w-72 rounded-md border border-input bg-field px-2.5 text-sm font-semibold text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />
              <Button
                type="submit"
                variant="ghost"
                size="icon"
                ariaLabel="Save session title"
                className="text-status-success"
              >
                <Check />
              </Button>
            </form>
          ) : (
            <div className="flex min-w-0 items-center gap-0.5">
              <h1
                data-testid="session-title"
                title={session.title}
                className="truncate text-sm font-semibold tracking-tight text-foreground"
              >
                {session.title}
              </h1>
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel="Rename session"
                testId="session-rename-button"
                onClick={() => {
                  setTitleDraft(session.title);
                  setEditingTitle(true);
                }}
                className="[&_svg]:size-3"
              >
                <Pencil />
              </Button>
            </div>
          )}

          <span className="flex min-w-0 shrink items-center gap-1.5 truncate text-xs text-muted-foreground">
            <span className="tabular-nums">{progressSummaryText}</span>
            {waitingItemsCount > 0 ? (
              <>
                <span aria-hidden="true">·</span>
                <span
                  className="tabular-nums text-status-warning"
                  title="Turns and cards waiting for your review"
                >
                  Review later: {String(waitingItemsCount)}
                </span>
              </>
            ) : null}
            <span aria-hidden="true">·</span>
            <span className="truncate" title={session.project_name}>
              {session.project_name}
            </span>
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            variant="ghost"
            size="sm"
            testId="session-yolo-toggle"
            ariaPressed={session.yolo_enabled}
            title="YOLO: run turns without stopping for approval"
            onClick={handleToggleYolo}
            className={
              session.yolo_enabled
                ? 'bg-status-warning/14 text-status-warning hover:bg-status-warning/20 hover:text-status-warning'
                : undefined
            }
          >
            <Zap />
            {session.yolo_enabled ? 'YOLO on' : 'YOLO off'}
          </Button>

          <Popover>
            <PopoverTrigger
              testId="session-delivery-trigger"
              ariaLabel={`Delivery: ${deliveryStateLabel}`}
              variant="ghost"
            >
              <GitBranch className="size-3.5" />
              <span className="tabular-nums">{deliveryStateLabel}</span>
              <ChevronDown className="size-3 opacity-70" />
            </PopoverTrigger>
            <PopoverContent
              align="end"
              testId="session-delivery-popover"
              className="w-[22rem] p-3"
            >
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-semibold tracking-tight text-foreground tabular-nums">
                    {session.delivered_round > 0
                      ? `Delivered, round ${String(session.delivered_round)}`
                      : 'Nothing delivered yet'}
                  </span>
                  <Button
                    variant="secondary"
                    size="sm"
                    testId="session-deliver-now"
                    onClick={handleDeliverNow}
                  >
                    Deliver now
                  </Button>
                </div>

                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    When to deliver
                  </span>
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
                    className={quietFieldClass}
                  >
                    {ALL_DELIVERY_POLICIES.map((policy) => (
                      <option key={policy} value={policy}>
                        {DELIVERY_POLICY_LABELS[policy]}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    Commit author
                  </span>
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
                    className={quietFieldClass}
                  >
                    {ALL_COMMIT_AUTHOR_MODES.map((mode) => (
                      <option key={mode} value={mode}>
                        {COMMIT_AUTHOR_LABELS[mode]}
                      </option>
                    ))}
                  </select>
                </label>

                <div className="flex flex-col gap-0.5 border-t border-border pt-2">
                  <button
                    type="button"
                    data-testid="session-copy-to-project"
                    onClick={() => {
                      if (onCopyToProject !== undefined) {
                        onCopyToProject(session);
                      } else {
                        setDeliveryNotice(
                          `Prepared session copy for ${session.project_name}.`,
                        );
                      }
                    }}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  >
                    <Copy className="size-3.5 text-muted-foreground" />
                    Copy to project...
                  </button>
                  <button
                    type="button"
                    data-testid="session-take-back-delivery"
                    onClick={handleTakeBackDelivery}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  >
                    <Undo2 className="size-3.5 text-muted-foreground" />
                    <span className="truncate">
                      Take back the delivery of {session.project_name}
                    </span>
                  </button>
                </div>

                {deliveryNotice !== null ? (
                  <span className="text-[11px] tabular-nums text-status-success">
                    {deliveryNotice}
                  </span>
                ) : null}
              </div>
            </PopoverContent>
          </Popover>

          <Button
            variant="secondary"
            size="sm"
            testId="session-add-turn-button"
            onClick={() => {
              setTurnDialogState({ open: true, mode: 'create', turn: null });
            }}
          >
            <Plus />
            Add turn
          </Button>

          {session.status === 'Running' || session.status === 'Paused' ? (
            <Button
              variant="primary"
              size="sm"
              testId="session-pause-resume-toggle"
              onClick={handleTogglePauseResume}
            >
              {session.status === 'Paused' ? (
                <>
                  <Play />
                  Resume
                </>
              ) : (
                <>
                  <Pause />
                  Pause
                </>
              )}
            </Button>
          ) : null}
        </div>
      </header>

      {/* Row 2: Turn line */}
      <SessionTurnLine
        session={session}
        selectedTurnId={resolvedSelectedTurn?.id ?? null}
        onSelectTurn={(turnId) => {
          setSelectedTurnId(turnId);
        }}
      />

      {/* Row 3: Contract-driven view tabs (NEVER includes Retrospective) */}
      <nav
        aria-label="Session views"
        data-testid="session-menu-tabs"
        className="flex shrink-0 items-center gap-0.5 overflow-x-auto px-4 pb-2"
      >
        {visibleTabs.map((tab) => {
          const isActive = effectiveTab === tab;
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
                  ? 'inline-flex h-7 shrink-0 items-center rounded-md bg-primary/14 px-2.5 text-xs font-medium text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                  : 'inline-flex h-7 shrink-0 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
              }
            >
              {formatTabLabel(tab)}
            </button>
          );
        })}
      </nav>

      {/* Active View Panel */}
      <main className="flex-1 bg-background">
        {effectiveTab === 'summary' ? (
          <SummaryView session={session} onRemoveCard={handleRemoveCard} />
        ) : effectiveTab === 'turn' ? (
          <TurnView
            session={session}
            turn={resolvedSelectedTurn}
            agents={agents}
            kanbanAvailable={kanbanAvailable}
            onOpenBoard={() => {
              onChangeTab('board');
            }}
            onSyncTurnCards={handleSyncTurnCards}
            onEditTurn={(turn) => {
              setTurnDialogState({ open: true, mode: 'edit', turn });
            }}
            onUpdateTurn={handleUpdateTurn}
            onCompleteTurn={handleCompleteTurn}
          />
        ) : effectiveTab === 'board' ? (
          <BoardView
            session={session}
            agents={agents}
            onAddCard={handleAddCard}
            onUpdateCard={handleUpdateCard}
            onSelectTurn={(turnId) => {
              setSelectedTurnId(turnId);
              onChangeTab('turn');
            }}
          />
        ) : effectiveTab === 'plan' ? (
          <PlanView session={session} onUpdateCard={handleUpdateCard} />
        ) : effectiveTab === 'graph' ? (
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
        ) : effectiveTab === 'usage' ? (
          <UsageView
            session={session}
            onOpenGlobalDashboard={onOpenGlobalDashboard}
          />
        ) : effectiveTab === 'assets' ? (
          <AssetsView session={session} />
        ) : effectiveTab === 'timeline' ? (
          <TimelineView
            session={session}
            onSelectTurn={(turnId) => {
              setSelectedTurnId(turnId);
              onChangeTab('turn');
            }}
          />
        ) : effectiveTab === 'replay' ? (
          <ReplayView session={session} />
        ) : (
          (effectiveTab satisfies never)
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
