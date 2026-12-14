import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  CardId,
  Session,
  SessionCard,
  UpdateSessionCardRequest,
} from '@prometheon/contracts';
import { computePlanWaves } from '@prometheon/domain';
import { AlertTriangle, CheckCircle2, GitBranch, Link2 } from 'lucide-react';
import { Button } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';

export interface PlanViewProps {
  readonly session: Session;
  readonly onUpdateCard: (
    cardId: CardId,
    req: UpdateSessionCardRequest,
  ) => Promise<void> | void;
}

interface GroupedCardsBucket {
  readonly groupName: string;
  readonly cards: readonly SessionCard[];
}

function groupCardsByFeature(
  cards: readonly SessionCard[],
): readonly GroupedCardsBucket[] {
  const order: string[] = [];
  const buckets = new Map<string, SessionCard[]>();
  for (const card of cards) {
    const key = card.group_name?.trim() || 'ungrouped';
    const existing = buckets.get(key);
    if (existing === undefined) {
      order.push(key);
      buckets.set(key, [card]);
    } else {
      existing.push(card);
    }
  }
  return order.map((groupName) => ({
    groupName,
    cards: buckets.get(groupName) ?? [],
  }));
}

const FIELD_CLASS =
  'h-8 rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25';

function getColumnPillClass(card: SessionCard): string {
  switch (card.column) {
    case 'Done':
      return 'bg-status-success/14 text-status-success';
    case 'Blocked':
      return 'bg-status-error/14 text-status-error';
    case 'HumanReview':
      return 'bg-status-warning/14 text-status-warning';
    case 'Backlog':
    case 'InProgress':
    case 'ToTest':
      return 'bg-secondary text-secondary-foreground';
    default:
      return card.column satisfies never;
  }
}

export function PlanView(props: PlanViewProps): ReactElement {
  const { session, onUpdateCard } = props;
  const plan = useMemo(() => computePlanWaves(session.cards), [session.cards]);

  const [targetCardId, setTargetCardId] = useState<string>(
    session.cards[0]?.id ?? '',
  );
  const [prereqCode, setPrereqCode] = useState<string>(
    session.cards[1]?.code ?? session.cards[0]?.code ?? '',
  );

  const handleAddDependency = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const targetCard = session.cards.find((c) => c.id === targetCardId);
    if (
      targetCard === undefined ||
      prereqCode.trim().length === 0 ||
      prereqCode === targetCard.code
    ) {
      return;
    }
    if (targetCard.depends_on_codes.includes(prereqCode)) {
      return;
    }
    void onUpdateCard(targetCard.id, {
      depends_on_codes: [...targetCard.depends_on_codes, prereqCode],
    });
  };

  const renderPlanCard = (card: SessionCard): ReactElement => (
    <div
      key={card.id}
      className="rounded-lg bg-card p-3 text-xs shadow-card"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="font-mono text-[11px] text-muted-foreground">
            {card.code}
          </span>
          <span
            className={`rounded-sm px-1.5 py-0.5 text-[11px] ${getColumnPillClass(card)}`}
          >
            {formatBoardColumnLabel(card.column)}
          </span>
        </div>
        {card.column === 'Done' ? (
          <CheckCircle2 className="size-3.5 text-status-success" />
        ) : card.column === 'Blocked' || card.column === 'HumanReview' ? (
          <AlertTriangle className="size-3.5 text-status-error" />
        ) : null}
      </div>

      <p className="mt-1.5 font-medium leading-snug text-card-foreground">
        {card.title}
      </p>

      <div className="mt-2 flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        <span className="truncate">
          Size {card.size} &middot; {card.assigned_agent_name ?? 'no owner'}
        </span>
        {card.depends_on_codes.length > 0 ? (
          <span className="shrink-0 font-mono text-muted-foreground">
            &larr; {card.depends_on_codes.join(', ')}
          </span>
        ) : null}
      </div>
    </div>
  );

  const renderBuckets = (cards: readonly SessionCard[]): ReactElement => {
    const buckets = groupCardsByFeature(cards);
    const showLabels = buckets.some(
      (bucket) => bucket.groupName !== 'ungrouped',
    );
    return (
      <div className="space-y-3">
        {buckets.map((bucket) => (
          <div key={bucket.groupName} className="space-y-1.5">
            {showLabels ? (
              <div className="px-1 text-[11px] text-muted-foreground">
                {bucket.groupName}
              </div>
            ) : null}
            {bucket.cards.map(renderPlanCard)}
          </div>
        ))}
      </div>
    );
  };

  return (
    <div
      data-testid="session-view-plan"
      className="space-y-4 px-4 pt-2 pb-6 text-foreground"
    >
      {/* One quiet bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs text-muted-foreground">
          <span className="inline-flex items-center gap-1.5 font-medium tabular-nums text-foreground">
            <GitBranch className="size-3.5 text-muted-foreground" />
            Longest chain: {String(plan.longestChainWaves)} wave
            {plan.longestChainWaves === 1 ? '' : 's'}
          </span>

          {plan.hasCycle ? (
            <span className="rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-[11px] text-status-warning">
              Dependency cycle detected
            </span>
          ) : null}

          <span aria-hidden="true">·</span>
          <span>
            Linked groups:{' '}
            {plan.linkedGroups.length === 0
              ? 'none'
              : plan.linkedGroups.map((group) => group.name).join(', ')}
          </span>
        </div>

        {session.cards.length >= 2 ? (
          <form
            onSubmit={handleAddDependency}
            className="flex flex-wrap items-center gap-2 text-xs"
          >
            <Link2 className="size-3.5 text-muted-foreground" />
            <select
              aria-label="Target card for dependency"
              value={targetCardId}
              onChange={(e) => {
                setTargetCardId(e.target.value);
              }}
              className={`${FIELD_CLASS} max-w-64`}
            >
              {session.cards.map((card) => (
                <option key={card.id} value={card.id}>
                  {card.code}: {card.title.slice(0, 28)}
                </option>
              ))}
            </select>
            <span className="text-xs text-muted-foreground">depends on</span>
            <select
              aria-label="Prerequisite card code"
              value={prereqCode}
              onChange={(e) => {
                setPrereqCode(e.target.value);
              }}
              className={FIELD_CLASS}
            >
              {session.cards.map((card) => (
                <option key={card.id} value={card.code}>
                  {card.code}
                </option>
              ))}
            </select>
            <Button
              type="submit"
              variant="secondary"
              testId="plan-add-dependency-btn"
            >
              Add dependency
            </Button>
          </form>
        ) : (
          <span className="text-xs text-muted-foreground">
            Add cards on the Board to schedule dependency waves.
          </span>
        )}
      </div>

      {/* Horizontal wave lanes */}
      <div className="flex gap-2.5 overflow-x-auto pb-4">
        {plan.doneCards.length > 0 ? (
          <div className="w-72 shrink-0 rounded-lg bg-muted/40 p-2">
            <div className="flex items-baseline gap-2 px-1 pt-0.5 pb-2">
              <span className="text-xs font-medium text-foreground">Done</span>
              <span className="text-xs tabular-nums text-muted-foreground">
                {String(plan.doneCards.length)}
              </span>
            </div>
            {renderBuckets(plan.doneCards)}
          </div>
        ) : null}

        {plan.waves.map((wave) => (
          <div
            key={wave.waveNumber}
            className="w-72 shrink-0 rounded-lg bg-muted/40 p-2"
          >
            <div className="flex items-baseline gap-2 px-1 pt-0.5 pb-2">
              <span className="text-xs font-medium text-foreground">
                {wave.label}
              </span>
              <span className="text-xs tabular-nums text-muted-foreground">
                {String(wave.cards.length)}
              </span>
            </div>
            {renderBuckets(wave.cards)}
          </div>
        ))}

        {plan.doneCards.length === 0 && plan.waves.length === 0 ? (
          <p className="text-[13px] text-muted-foreground">
            No dependency cards scheduled in this session yet.
          </p>
        ) : null}
      </div>
    </div>
  );
}
