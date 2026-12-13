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
    return 'border-emerald-500/35 bg-emerald-500/[0.06]';
  }
  if (card.column === 'Blocked') {
    return 'border-rose-500/45 bg-rose-500/[0.07]';
  }
  if (card.column === 'HumanReview') {
    return 'border-amber-500/40 bg-amber-500/[0.06]';
  }
  return 'border-zinc-800 bg-[#121215]';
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
          <span className="font-mono text-[11px] text-zinc-400">
            {card.code}
          </span>
          <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-300">
            {card.column}
          </span>
        </div>
        {card.column === 'Done' ? (
          <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />
        ) : card.column === 'Blocked' || card.column === 'HumanReview' ? (
          <AlertTriangle className="h-3.5 w-3.5 text-rose-400" />
        ) : null}
      </div>

      <p className="mt-1.5 font-medium leading-snug text-zinc-100">
        {card.title}
      </p>

      <div className="mt-2 flex flex-wrap gap-1">
        <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400">
          {session.project_name}
        </span>
        {card.group_name !== null && card.group_name !== undefined ? (
          <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400">
            group: {card.group_name}
          </span>
        ) : null}
      </div>

      <div className="mt-2 flex items-center justify-between text-[10px] text-zinc-400">
        <span>
          Size {card.size} &middot; {card.assigned_agent_name ?? 'no owner'}
        </span>
        {card.depends_on_codes.length > 0 ? (
          <span className="font-mono text-zinc-500">
            &larr; {card.depends_on_codes.join(', ')}
          </span>
        ) : null}
      </div>
    </div>
  );

  return (
    <div data-testid="session-view-plan" className="space-y-4 px-5 py-4">
      {/* Top bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800/80 bg-[#121215] px-4 py-2.5">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-[#0b0b0d] px-2.5 py-1 font-medium text-zinc-200">
            <GitBranch className="h-3.5 w-3.5 text-zinc-400" />
            Longest chain ({String(plan.longestChainWaves)} wave
            {plan.longestChainWaves === 1 ? '' : 's'})
          </span>

          {plan.hasCycle ? (
            <span className="rounded-md border border-amber-500/40 bg-amber-500/10 px-2 py-0.5 text-[11px] text-amber-300">
              Dependency cycle detected
            </span>
          ) : null}

          <span className="ml-2 text-zinc-500">Linked groups:</span>
          {plan.linkedGroups.length === 0 ? (
            <span className="text-zinc-500">none</span>
          ) : (
            plan.linkedGroups.map((group) => (
              <span
                key={group.name}
                className="rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 text-[11px] text-zinc-300"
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
            <Link2 className="h-3.5 w-3.5 text-zinc-500" />
            <select
              aria-label="Target card for dependency"
              value={targetCardId}
              onChange={(e) => {
                setTargetCardId(e.target.value);
              }}
              className="rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1 text-[11px] text-zinc-200"
            >
              {session.cards.map((card) => (
                <option key={card.id} value={card.id}>
                  {card.code}: {card.title.slice(0, 28)}
                </option>
              ))}
            </select>
            <span className="text-[11px] text-zinc-500">depends on</span>
            <select
              aria-label="Prerequisite card code"
              value={prereqCode}
              onChange={(e) => {
                setPrereqCode(e.target.value);
              }}
              className="rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1 text-[11px] text-zinc-200"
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
              className="rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-[11px] font-medium text-zinc-200 hover:bg-zinc-800"
            >
              Add dependency
            </button>
          </form>
        ) : (
          <span className="text-[11px] text-zinc-500">
            Add cards on the Board to schedule dependency waves.
          </span>
        )}
      </div>

      {/* Horizontal wave columns */}
      <div className="flex gap-4 overflow-x-auto pb-4">
        {plan.doneCards.length > 0 ? (
          <div className="w-72 shrink-0 rounded-xl border border-zinc-800 bg-[#0e0e11] p-3">
            <div className="mb-3 border-b border-zinc-800 pb-2 text-xs font-semibold text-zinc-200">
              Done ({String(plan.doneCards.length)})
            </div>
            <div className="space-y-3">
              {groupCardsByFeature(plan.doneCards).map((bucket) => (
                <div
                  key={bucket.groupName}
                  className="relative space-y-2 rounded-xl border border-dashed border-zinc-800 p-2.5 pt-3.5"
                >
                  <span className="absolute -top-2 left-2.5 bg-[#0e0e11] px-1.5 text-[10px] text-zinc-500">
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
            className="w-72 shrink-0 rounded-xl border border-zinc-800 bg-[#0e0e11] p-3"
          >
            <div className="mb-3 border-b border-zinc-800 pb-2 text-xs font-semibold text-zinc-200">
              {wave.label}: {String(wave.cards.length)} card
              {wave.cards.length === 1 ? '' : 's'}
            </div>
            <div className="space-y-3">
              {groupCardsByFeature(wave.cards).map((bucket) => (
                <div
                  key={bucket.groupName}
                  className="relative space-y-2 rounded-xl border border-dashed border-zinc-800 p-2.5 pt-3.5"
                >
                  <span className="absolute -top-2 left-2.5 bg-[#0e0e11] px-1.5 text-[10px] text-zinc-500">
                    {bucket.groupName}
                  </span>
                  {bucket.cards.map(renderPlanCard)}
                </div>
              ))}
            </div>
          </div>
        ))}

        {plan.doneCards.length === 0 && plan.waves.length === 0 ? (
          <div className="w-full rounded-xl border border-dashed border-zinc-800 bg-[#121215] px-6 py-10 text-center text-xs text-zinc-500">
            No dependency cards scheduled in this session yet.
          </div>
        ) : null}
      </div>
    </div>
  );
}
