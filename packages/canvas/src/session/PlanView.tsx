import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { CardId, SessionCard, SessionViewProps } from '@prometheon/contracts';
import {
  computePlanWaves,
  findPartialGroupSelections,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import { AlertTriangle, CheckCircle2, Folder, GitBranch, Link2 } from 'lucide-react';
import { Button, FIELD_CLASS } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';

interface GroupedCardsBucket { readonly key: string; readonly groupId: string | null; readonly groupName: string; readonly cards: readonly SessionCard[]; }

function groupCardsByFeature(cards: readonly SessionCard[]): readonly GroupedCardsBucket[] {
  const order: string[] = [];
  const buckets = new Map<string, { groupId: string | null; groupName: string; cards: SessionCard[] }>();
  for (const card of cards) {
    const groupId = card.group_id?.trim() || null;
    const groupName = card.group_name?.trim() || (groupId ?? 'ungrouped');
    const key = groupId !== null ? `gid:${groupId}` : `name:${groupName}`;
    const existing = buckets.get(key);
    if (existing === undefined) { order.push(key); buckets.set(key, { groupId, groupName, cards: [card] }); }
    else existing.cards.push(card);
  }
  return order.map((key) => {
    const b = buckets.get(key);
    return { key, groupId: b?.groupId ?? null, groupName: b?.groupName ?? 'ungrouped', cards: b?.cards ?? [] };
  });
}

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

export function PlanView(props: SessionViewProps): ReactElement {
  const { session } = props;
  const plan = useMemo(() => computePlanWaves(session.cards), [session.cards]);
  const projects = useProjectStore((state) => state.projects);
  const folderLabelById = useMemo(() => new Map((projects.find((p) => p.id === session.project_id)?.linked_folders ?? []).map((f) => [f.id, f.label])), [projects, session.project_id]);
  const [selectedCardIds, setSelectedCardIds] = useState<ReadonlySet<CardId>>(() => new Set<CardId>());
  const partialGroupWarnings = useMemo(() => findPartialGroupSelections(session.cards, selectedCardIds), [session.cards, selectedCardIds]);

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
    void useSessionStore.getState().updateCard(session.id, targetCard.id, {
      depends_on_codes: [...targetCard.depends_on_codes, prereqCode],
    });
  };

  const renderPlanCard = (card: SessionCard): ReactElement => (
    <div key={card.id} data-testid={`plan-card-${card.code}`} className="rounded-lg bg-card p-3 text-xs shadow-card">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <input type="checkbox" aria-label={`Select ${card.code}`} data-testid={`plan-card-select-${card.code}`} checked={selectedCardIds.has(card.id)} className="size-3.5 accent-primary" onChange={(e) => {
            const checked = e.target.checked;
            setSelectedCardIds((prev) => { const n = new Set(prev); if (checked) n.add(card.id); else n.delete(card.id); return n; });
          }} />
          <span className="font-mono text-[11px] text-muted-foreground">{card.code}</span>
          <span className={`rounded-sm px-1.5 py-0.5 text-[11px] ${getColumnPillClass(card)}`}>{formatBoardColumnLabel(card.column)}</span>
        </div>
        {card.column === 'Done' ? (
          <CheckCircle2 className="size-3.5 text-status-success" />
        ) : card.column === 'Blocked' || card.column === 'HumanReview' ? (
          <AlertTriangle className="size-3.5 text-status-error" />
        ) : null}
      </div>
      <p className="mt-1.5 font-medium leading-snug text-card-foreground">{card.title}</p>
      {card.folder_id ? (
        <div className="mt-1.5">
          <span data-testid={`plan-card-folder-${card.code}`} className="inline-flex items-center gap-1 rounded-sm bg-primary/14 px-1.5 py-0.5 text-[10px] font-medium text-foreground">
            <Folder className="size-2.5" aria-hidden="true" />{folderLabelById.get(card.folder_id) ?? card.folder_id}
          </span>
        </div>
      ) : null}
      <div className="mt-2 flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        <span className="truncate">Size {card.size} &middot; {card.assigned_agent_name ?? 'no owner'}</span>
        {card.depends_on_codes.length > 0 ? <span className="shrink-0 font-mono text-muted-foreground">&larr; {card.depends_on_codes.join(', ')}</span> : null}
      </div>
    </div>
  );

  const renderBuckets = (cards: readonly SessionCard[]): ReactElement => {
    const buckets = groupCardsByFeature(cards);
    const showLabels = buckets.some((b) => b.groupName !== 'ungrouped' || b.groupId !== null);
    return (
      <div className="space-y-3">
        {buckets.map((bucket) => (
          <div key={bucket.key} {...(bucket.groupId !== null ? { 'data-testid': `plan-group-frame-${bucket.groupId}` } : {})}
            className={bucket.groupId !== null ? 'space-y-1.5 rounded-lg border border-status-accent/40 bg-status-accent/5 p-2' : 'space-y-1.5'}>
            {showLabels ? (
              <div className="flex items-center justify-between gap-1.5 px-1 text-[11px] text-muted-foreground">
                <span className="truncate font-medium">{bucket.groupName}</span>
                {bucket.groupId !== null ? (
                  <span className="inline-flex shrink-0 items-center gap-1 rounded-sm bg-status-accent/14 px-1.5 py-0.5 text-[10px] font-medium text-status-accent">
                    <Link2 className="size-2.5" aria-hidden="true" />{bucket.groupId}
                  </span>
                ) : null}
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
      {partialGroupWarnings.length > 0 ? (
        <div data-testid="plan-partial-group-warnings" className="space-y-1 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-2 text-xs text-status-warning">
          {partialGroupWarnings.map((w) => (
            <div key={w.groupId} className="flex items-center gap-2"><AlertTriangle className="size-3.5 shrink-0" /><span>{w.message}</span></div>
          ))}
        </div>
      ) : null}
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

export default PlanView;
