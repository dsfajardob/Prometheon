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

function cardBorderClass(card: SessionCard): string {
  if (card.column === 'Done') {
    return 'border-status-success/35 bg-status-success/8';
  }
  if (card.column === 'Blocked') {
    return 'border-status-error/45 bg-status-error/8';
  }
  if (card.column === 'HumanReview') {
    return 'border-status-warning/40 bg-status-warning/8';
  }
  return 'border-border bg-card shadow-2xs';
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
      className={`rounded-xl border p-3 text-xs ${cardBorderClass(card)}`}
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="font-mono text-[11px] text-muted-foreground">
            {card.code}
          </span>
          <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-secondary-foreground">
            {card.column}
          </span>
        </div>
        {card.column === 'Done' ? (
          <CheckCircle2 className="h-3.5 w-3.5 text-status-success" />
        ) : card.column === 'Blocked' || card.column === 'HumanReview' ? (
          <AlertTriangle className="h-3.5 w-3.5 text-status-error" />
        ) : null}
      </div>

      <p className="mt-1.5 font-medium leading-snug text-card-foreground">
        {card.title}
      </p>

      <div className="mt-2 flex flex-wrap gap-1">
        <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
          {session.project_name}
        </span>
        {card.group_name !== null && card.group_name !== undefined ? (
          <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
            group: {card.group_name}
          </span>
        ) : null}
      </div>

      <div className="mt-2 flex items-center justify-between text-[10px] text-muted-foreground">
        <span>
          Size {card.size} &middot; {card.assigned_agent_name ?? 'no owner'}
        </span>
        {card.depends_on_codes.length > 0 ? (
          <span className="font-mono text-muted-foreground">
            &larr; {card.depends_on_codes.join(', ')}
          </span>
        ) : null}
      </div>
    </div>
  );

  return (
    <div
      data-testid="session-view-plan"
      className="space-y-4 px-5 py-4 text-foreground"
    >
      {/* Top bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-2.5 shadow-2xs">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-muted px-2.5 py-1 font-medium tabular-nums text-foreground">
            <GitBranch className="h-3.5 w-3.5 text-muted-foreground" />
            Longest chain ({String(plan.longestChainWaves)} wave
            {plan.longestChainWaves === 1 ? '' : 's'})
          </span>

          {plan.hasCycle ? (
            <span className="rounded-md border border-status-warning/40 bg-status-warning/10 px-2 py-0.5 text-[11px] text-status-warning">
              Dependency cycle detected
            </span>
          ) : null}

          <span className="ml-2 text-muted-foreground">Linked groups:</span>
          {plan.linkedGroups.length === 0 ? (
            <span className="text-muted-foreground">none</span>
          ) : (
            plan.linkedGroups.map((group) => (
              <span
                key={group.name}
                className="rounded-md border border-border bg-muted px-2 py-0.5 text-[11px] text-secondary-foreground"
              >
                {group.name}
              </span>
            ))
          )}
        </div>

        {session.cards.length >= 2 ? (
          <form
            onSubmit={handleAddDependency}
            className="flex flex-wrap items-center gap-2 text-xs"
          >
            <Link2 className="h-3.5 w-3.5 text-muted-foreground" />
            <select
              aria-label="Target card for dependency"
              value={targetCardId}
              onChange={(e) => {
                setTargetCardId(e.target.value);
              }}
              className="rounded-lg border border-input bg-background px-2 py-1 text-[11px] text-foreground"
            >
              {session.cards.map((card) => (
                <option key={card.id} value={card.id}>
                  {card.code}: {card.title.slice(0, 28)}
                </option>
              ))}
            </select>
            <span className="text-[11px] text-muted-foreground">depends on</span>
            <select
              aria-label="Prerequisite card code"
              value={prereqCode}
              onChange={(e) => {
                setPrereqCode(e.target.value);
              }}
              className="rounded-lg border border-input bg-background px-2 py-1 text-[11px] text-foreground"
            >
              {session.cards.map((card) => (
                <option key={card.id} value={card.code}>
                  {card.code}
                </option>
              ))}
            </select>
            <button
              type="submit"
              data-testid="plan-add-dependency-btn"
              className="rounded-lg border border-border-strong bg-secondary px-2.5 py-1 text-[11px] font-medium text-secondary-foreground hover:bg-accent hover:text-accent-foreground"
            >
              Add dependency
            </button>
          </form>
        ) : (
          <span className="text-[11px] text-muted-foreground">
            Add cards on the Board to schedule dependency waves.
          </span>
        )}
      </div>

      {/* Horizontal wave columns */}
      <div className="flex gap-4 overflow-x-auto pb-4">
        {plan.doneCards.length > 0 ? (
          <div className="w-72 shrink-0 rounded-xl border border-border bg-muted/60 p-3">
            <div className="mb-3 border-b border-border pb-2 text-xs font-semibold tabular-nums text-foreground">
              Done ({String(plan.doneCards.length)})
            </div>
            <div className="space-y-3">
              {groupCardsByFeature(plan.doneCards).map((bucket) => (
                <div
                  key={bucket.groupName}
                  className="relative space-y-2 rounded-xl border border-dashed border-border-strong p-2.5 pt-3.5"
                >
                  <span className="absolute -top-2 left-2.5 rounded bg-background px-1.5 text-[10px] text-muted-foreground">
                    {bucket.groupName}
                  </span>
                  {bucket.cards.map(renderPlanCard)}
                </div>
              ))}
            </div>
          </div>
        ) : null}

        {plan.waves.map((wave) => (
          <div
            key={wave.waveNumber}
            className="w-72 shrink-0 rounded-xl border border-border bg-muted/60 p-3"
          >
            <div className="mb-3 border-b border-border pb-2 text-xs font-semibold tabular-nums text-foreground">
              {wave.label}: {String(wave.cards.length)} card
              {wave.cards.length === 1 ? '' : 's'}
            </div>
            <div className="space-y-3">
              {groupCardsByFeature(wave.cards).map((bucket) => (
                <div
                  key={bucket.groupName}
                  className="relative space-y-2 rounded-xl border border-dashed border-border-strong p-2.5 pt-3.5"
                >
                  <span className="absolute -top-2 left-2.5 rounded bg-background px-1.5 text-[10px] text-muted-foreground">
                    {bucket.groupName}
                  </span>
                  {bucket.cards.map(renderPlanCard)}
                </div>
              ))}
            </div>
          </div>
        ))}

        {plan.doneCards.length === 0 && plan.waves.length === 0 ? (
          <div className="w-full rounded-xl border border-dashed border-border bg-card px-6 py-10 text-center text-xs text-muted-foreground">
            No dependency cards scheduled in this session yet.
          </div>
        ) : null}
      </div>
    </div>
  );
}
