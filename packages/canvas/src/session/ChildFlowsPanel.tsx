import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  Session,
  SessionCard,
  SessionId,
  SessionPipelineNodeSummary,
  SessionStatus,
  SessionTreeRow,
  SessionTurn,
} from '@prometheon/contracts';
import { childRunsByCard, foldNestedSummary, groupChildFlowRuns, nestedCardBoards, useSessionStore } from '@prometheon/domain';
import type { ChildFlowRun } from '@prometheon/domain';
import { Button, SectionHeading, ToggleGroup, ToggleGroupItem, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { HandoverDrawerHost, cardsInside, useSessionHandovers } from './ChildHandoversSection';
import { openTreeSession } from './SessionTreeBreadcrumb';
import { useLiveNestedPipeline } from './useLiveNestedPipeline';
import { formatBoardColumnLabel, formatDurationCompact, formatSessionStatusDotClass, formatSessionStatusLabel as statusWords, formatTokensCompact } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

// The sessions a session's flow steps started, in Summary and Turn (one list, by round, a retry
// under the attempt that counts now, of the same card), the Board's boards of the flows inside, and
// the sessions inside folded into the summary's Markdown. Sessions inside open as sessions of their own.

/** Tokens and working time of a session alone, or '' while it used none. */
function usageText(row: SessionTreeRow): string {
  const tokens = row.tokens.input_tokens + row.tokens.output_tokens;
  return [tokens > 0 ? tr('ui.tokens.total', { count: formatTokensCompact(tokens) }) : null, row.active_ms > 0 ? formatDurationCompact(row.active_ms) : null].filter((p) => p !== null).join(' · ');
}

function StatusDot(props: { readonly status: SessionStatus }): ReactElement {
  return <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${formatSessionStatusDotClass(props.status)}${props.status === 'Running' ? ' animate-pulse' : ''}`} />;
}

function EarlierAttempts(props: { readonly runs: readonly ChildFlowRun[]; readonly onOpen: (id: SessionId) => void; readonly ownerId: SessionId }): ReactElement {
  const { runs, onOpen } = props;
  return (
    <details data-testid={`child-flow-earlier-${props.ownerId}`} className="pl-4 text-2xs text-muted-foreground">
      <summary {...part('button', { variant: 'ghost', size: 'xs' })} className="cursor-pointer tabular-nums">{tr(runs.length === 1 ? 'handover.earlier.one' : 'handover.earlier.other', { n: runs.length })}</summary>
      <ul className="mt-1 space-y-1">
        {runs.map(({ row }) => (
          <li key={row.session_id} className="flex items-center gap-2">
            <StatusDot status={row.status} />
            <span className="tabular-nums">{`${tr('handover.attempt', { n: row.attempt ?? 1 })} · ${statusWords(row.status)}`}</span>
            <span className="tabular-nums">{usageText(row)}</span>
            <Button variant="ghost" size="xs" testId={`child-flow-open-${row.session_id}`} onClick={() => { onOpen(row.session_id); }}>{tr('palette.openSession')}</Button>
          </li>
        ))}
      </ul>
    </details>
  );
}

/** The sessions of a session's flow steps (of one turn's step and round when `turn` is given): status, handover, usage and the way in. */
export function ChildFlowsPanel(props: { readonly session: Session; readonly turn?: SessionTurn | undefined }): ReactElement | null {
  const { session, turn } = props;
  const { t } = useI18n();
  const client = useSessionStore((state) => state.client);
  const handovers = useSessionHandovers(session, true);
  const [openId, setOpenId] = useState<SessionId | null>(null);
  const steps = (session.launch_snapshot?.flow.subflow_nodes ?? []).filter((s) => turn === undefined || (turn.step_id != null && s.turn_id === turn.step_id));
  const rounds = groupChildFlowRuns(session, handovers.rows, handovers.byChild)
    .filter((r) => turn === undefined || r.round === turn.round)
    .map((r) => ({ round: r.round, work: r.work.filter((w) => steps.some((s) => s.node_id === w.nodeId)) }))
    .filter((r) => r.work.length > 0);
  const count = rounds.reduce((n, r) => n + r.work.length, 0);
  if (count === 0 && handovers.error === null) return null;
  const open = (id: SessionId): void => { openTreeSession(client, id); };
  return (
    <section data-testid="child-handovers" className="space-y-1">
      <SectionHeading title={t('handover.flowSteps')} count={count} />
      {handovers.error !== null ? <p role="alert" className="text-xs text-status-error">{handovers.error}</p> : null}
      {rounds.map(({ round, work }) => (
        <div key={round} data-testid={`child-flows-round-${String(round)}`}>
          {rounds.length > 1 ? <p className="pt-2 text-2xs font-medium tabular-nums text-muted-foreground">{t('session.round', { round })}</p> : null}
          <ul>
            {work.map(({ nodeId, cardCode, active, earlier }) => {
              const { row, handover } = active;
              const note = handover === undefined ? '' : (handover.note_text ?? '').trim() || handover.deterministic_note;
              const inside = cardsInside(handovers.rows, row.session_id);
              const usage = usageText(row);
              return (
                <li key={row.session_id} data-testid={`child-handover-${row.session_id}`} className="space-y-1 border-t border-border py-2.5 text-xs first:border-t-0">
                  <div className="flex items-center justify-between gap-4">
                    <div className="flex min-w-0 items-center gap-2">
                      <StatusDot status={row.status} />
                      <span className="truncate font-medium text-foreground" title={row.title}>{steps.find((s) => s.node_id === nodeId)?.label ?? row.title}</span>
                      {cardCode !== null ? <span data-testid={`child-flow-card-${row.session_id}`} className="shrink-0 font-mono tabular-nums text-muted-foreground">{cardCode}</span> : null}
                      <span data-testid={`child-handover-status-${row.session_id}`} className="shrink-0 text-muted-foreground">{statusWords(row.status)}</span>
                      {(row.attempt ?? 1) > 1 ? <span className="shrink-0 tabular-nums text-muted-foreground">{t('handover.attempt', { n: row.attempt ?? 1 })}</span> : null}
                    </div>
                    <div className="flex shrink-0 items-center gap-3 text-2xs text-muted-foreground">
                      {usage.length > 0 ? <span data-testid={`child-flow-usage-${row.session_id}`} className="tabular-nums">{usage}</span> : null}
                      <span data-testid={`child-handover-cards-${row.session_id}`} className="tabular-nums">{t(inside === 1 ? 'handover.cardsInside.one' : 'handover.cardsInside.other', { n: inside })}</span>
                      {handover !== undefined ? (
                        <Button variant="ghost" size="xs" testId={`child-handover-open-${row.session_id}`} onClick={() => { setOpenId(row.session_id); }}>{t('handover.title')}</Button>
                      ) : null}
                      <Button variant="ghost" size="xs" testId={`child-flow-open-${row.session_id}`} onClick={() => { open(row.session_id); }}>{t('palette.openSession')}</Button>
                    </div>
                  </div>
                  {note.length > 0 ? (
                    <p data-testid={`child-handover-note-${row.session_id}`} className="line-clamp-3 whitespace-pre-wrap break-words pl-4 text-muted-foreground">{note}</p>
                  ) : null}
                  {earlier.length > 0 ? <EarlierAttempts runs={earlier} onOpen={open} ownerId={row.session_id} /> : null}
                </li>
              );
            })}
          </ul>
        </div>
      ))}
      {openId !== null ? (
        <HandoverDrawerHost session={session} handovers={handovers} childId={openId} onClose={() => { setOpenId(null); }} />
      ) : null}
    </section>
  );
}

/** Folds the sessions inside into a summary's Markdown: their summary lines and handovers, each under its parent. */
export function useNestedSummaryFold(session: Session): (markdown: string) => string {
  const pipeline = useLiveNestedPipeline(session);
  return (markdown) => foldNestedSummary(markdown, pipeline, session.id);
}

export type BoardScope = 'this' | 'all';

export interface NestedBoards {
  /** The sessions inside with a board of their own. */
  readonly lanes: readonly SessionPipelineNodeSummary[];
  /** The sessions inside that worked each card of this board, the newest attempt first. */
  readonly runsByCard: ReadonlyMap<string, readonly SessionPipelineNodeSummary[]>;
  readonly scope: BoardScope;
  readonly setScope: (scope: BoardScope) => void;
}

const NO_RUNS: ReadonlyMap<string, readonly SessionPipelineNodeSummary[]> = new Map();

/** The boards of the sessions inside `session`; all of them show at first when it has no card of its own. */
export function useNestedBoards(session: Session, agents: readonly AgentProfile[]): NestedBoards {
  const pipeline = useLiveNestedPipeline(session);
  const lanes = useMemo(() => (pipeline === null ? [] : nestedCardBoards(pipeline, session.id, agents)), [pipeline, session.id, agents]);
  const runsByCard = useMemo(() => (pipeline === null ? NO_RUNS : childRunsByCard(pipeline, session.id)), [pipeline, session.id]);
  const [chosen, setScope] = useState<BoardScope | null>(null);
  const scope: BoardScope = lanes.length === 0 ? 'this' : (chosen ?? (session.cards.length === 0 ? 'all' : 'this'));
  return { lanes, runsByCard, scope, setScope };
}

/** `This session | All boards`, shown while a session inside has a board. */
export function BoardScopeToggle(props: { readonly nested: NestedBoards }): ReactElement | null {
  const { nested } = props;
  if (nested.lanes.length === 0) return null;
  return (
    <ToggleGroup value={nested.scope} onValueChange={(next) => { nested.setScope(next === 'all' ? 'all' : 'this'); }} ariaLabel={tr('handover.whichBoards')} testId="board-scope">
      <ToggleGroupItem value="this" testId="board-scope-this">{tr('assets.thisSession')}</ToggleGroupItem>
      <ToggleGroupItem value="all" testId="board-scope-all">{tr('handover.allBoards')}</ToggleGroupItem>
    </ToggleGroup>
  );
}

/** The cards of each session inside, read again when its card count or status changes. */
function useLaneCards(lanes: readonly SessionPipelineNodeSummary[]): ReadonlyMap<SessionId, readonly SessionCard[]> {
  const client = useSessionStore((state) => state.client);
  const [cards, setCards] = useState<ReadonlyMap<SessionId, readonly SessionCard[]>>(() => new Map());
  // Text keys, so a pipeline read that changed no lane reads nothing again.
  const ids = lanes.map((l) => l.session.session_id).join('|');
  const states = lanes.map((l) => `${String(l.session.cards_count)}:${l.session.status}`).join('|');
  useEffect(() => {
    if (client == null || states.length === 0) return undefined;
    let live = true;
    const reads = ids.split('|').map((id) => client.getSession(id).then(
      (s): readonly [SessionId, readonly SessionCard[]] => [id, s.cards],
      (): readonly [SessionId, readonly SessionCard[]] => [id, []],
    ));
    void Promise.all(reads).then((pairs) => { if (live) setCards(new Map(pairs)); });
    return (): void => { live = false; };
  }, [client, ids, states]);
  return cards;
}

/** One read-only lane per session inside with a board; a card opens its session's Board on that card. */
export function AllBoardsView(props: { readonly nested: NestedBoards }): ReactElement {
  const { nested } = props;
  const client = useSessionStore((state) => state.client);
  const cards = useLaneCards(nested.lanes);
  const openCard = (sessionId: SessionId, code: string): void => {
    useSessionStore.getState().focusBoardCard(sessionId, code);
    openTreeSession(client, sessionId, 'board');
  };
  return (
    <div data-testid="session-view-board" className="space-y-4 px-4 pt-2 pb-6 text-foreground">
      <BoardScopeToggle nested={nested} />
      {nested.lanes.map(({ session: row }) => {
        const laneCards = cards.get(row.session_id) ?? [];
        return (
          <section key={row.session_id} data-testid={`board-lane-${row.session_id}`} className="space-y-1.5">
            <div className="flex min-w-0 items-center gap-2 text-xs">
              <StatusDot status={row.status} />
              <span className="truncate font-medium text-foreground">{row.title}</span>
              <span className="shrink-0 tabular-nums text-muted-foreground">{tr(row.cards_count === 1 ? 'graph.cards.one' : 'plan.chainCards', { n: row.cards_count })}</span>
              <Button variant="ghost" size="xs" testId={`board-lane-open-${row.session_id}`} onClick={() => { openTreeSession(client, row.session_id, 'board'); }}>{tr('palette.openSession')}</Button>
            </div>
            {laneCards.length === 0 ? <p className="text-xs text-muted-foreground">{tr('handover.noCards')}</p> : (
              <ul {...part('well')} className="flex gap-2 overflow-x-auto rounded-lg bg-muted/40 p-2">
                {laneCards.map((card) => (
                  <li key={card.id} className="shrink-0">
                    <button
                      {...part('card')}
                      type="button"
                      data-testid={`board-lane-card-${row.session_id}-${card.code}`}
                      onClick={() => { openCard(row.session_id, card.code); }}
                      className="block w-44 cursor-pointer rounded-lg bg-card p-2.5 text-left text-xs shadow-card transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                    >
                      <span className="flex items-center justify-between gap-2 text-2xs text-muted-foreground">
                        <span className="font-mono tabular-nums">{card.code}</span>
                        <span>{formatBoardColumnLabel(card.column)}</span>
                      </span>
                      <span className="mt-1 line-clamp-2 font-medium text-card-foreground">{card.title}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        );
      })}
    </div>
  );
}

/** The sessions inside that worked a card, opened on the card the Board or a graph frame picked. */
export function CardChildHistory(props: { readonly code: string; readonly runs: readonly SessionPipelineNodeSummary[] | undefined; readonly open: boolean }): ReactElement | null {
  const { code, runs, open } = props;
  const client = useSessionStore((state) => state.client);
  if (runs === undefined || runs.length === 0) return null;
  return (
    <details data-testid={`board-card-inside-${code}`} open={open} className="mt-1.5 text-2xs leading-snug text-muted-foreground">
      <summary {...part('button', { variant: 'ghost', size: 'xs' })} className="cursor-pointer tabular-nums">{tr(runs.length === 1 ? 'handover.workedInside.one' : 'handover.workedInside.other', { n: runs.length })}</summary>
      <ul className="mt-1 space-y-1">
        {runs.map(({ session: row, summary }) => (
          <li key={row.session_id} data-testid={`board-card-inside-run-${row.session_id}`} className="flex items-center gap-1.5">
            <StatusDot status={row.status} />
            <span className="min-w-0 flex-1 truncate tabular-nums" title={summary}>{`${row.round != null ? `${tr('session.round', { round: row.round })} · ` : ''}${tr('handover.attempt', { n: row.attempt ?? 1 })} · ${summary}`}</span>
            <Button variant="ghost" size="xs" testId={`board-card-inside-open-${row.session_id}`} onClick={() => { openTreeSession(client, row.session_id); }}>{tr('flows.open')}</Button>
          </li>
        ))}
      </ul>
    </details>
  );
}
