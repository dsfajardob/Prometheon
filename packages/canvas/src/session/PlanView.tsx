import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { CardDependencyEdge, CardId, RoundTeamRole, RouteTarget, SessionCard, SessionViewProps } from '@prometheon/contracts';
import { findPartialGroupSelections, ownerRoutesKey, useProjectStore, useSessionStore } from '@prometheon/domain';
import { Button, Icon, cn, part, useDragLook, useI18n } from '@prometheon/ui';
import { formatBoardColumnLabel, ownerLabel } from './sessionFormatters';
import { PlanCardDrawer } from './PlanCardDrawer';
import { cardStatusWords, useDeliveryFolders } from './cardLanding';
import { HOVER_CLASS, PlanDependencyOverlay, hoverMarks, walkEdges } from './PlanDependencyOverlay';
import { CardEstimateLine, cardNumbers, useSessionEstimateRead } from './EstimateRanges';
import { partialLabel, appetiteLabel, appetiteMinutes, formatAppetiteMinutes, heldSize, isPartial, selectedTotal } from './estimateFormat';

interface Bucket { readonly key: string; readonly groupId: string | null; readonly name: string; readonly cards: SessionCard[] }
interface Ticks { readonly gateId: string | null; readonly ids: ReadonlySet<CardId>; readonly touched: boolean; readonly seededFrom: string | null }
interface Lane { readonly key: string; readonly label: string; readonly cards: readonly SessionCard[]; readonly cap: number | null }
/** A member of the round's team as the Plan shows it, with how many cards it works on. */
interface TeamRow { readonly node_id: string; readonly agent_name: string; readonly role: RoundTeamRole; readonly count: number }

/** The owner picker's value for Any owner (no name: the card goes where its tags lead). */
const ANY_OWNER = 'any';

/** A token-based hatch for cards that wait on a blocked card. */
const HATCH = 'bg-[image:repeating-linear-gradient(135deg,color-mix(in_oklch,var(--status-error)_16%,transparent)_0_5px,transparent_5px_10px)]';

/** Cards by linked group (the default), or by target folder. */
function bucketCards(cards: readonly SessionCard[], byFolder: boolean, folderLabel: (id: string) => string, words: { readonly noFolder: string; readonly ungrouped: string }): Bucket[] {
  const buckets = new Map<string, Bucket>();
  for (const card of cards) {
    const groupId = byFolder ? null : card.group_id?.trim() || null;
    const name = byFolder ? (card.folder_id ? folderLabel(card.folder_id) : words.noFolder) : card.group_name?.trim() || (groupId ?? words.ungrouped);
    const key = byFolder ? `fld:${card.folder_id ?? ''}` : groupId !== null ? `gid:${groupId}` : `name:${name}`;
    const found = buckets.get(key);
    if (found === undefined) buckets.set(key, { key, groupId, name, cards: [card] });
    else found.cards.push(card);
  }
  return [...buckets.values()];
}

function columnPillClass(card: SessionCard): string {
  switch (card.column) {
    case 'Done': return 'bg-status-success/14 text-status-success';
    case 'Blocked': return 'bg-status-error/14 text-status-error';
    case 'HumanReview': return 'bg-status-warning/14 text-status-warning';
    case 'Backlog':
    case 'InProgress':
    case 'ToTest': return 'bg-secondary text-secondary-foreground';
    default: return card.column satisfies never;
  }
}

export function PlanView(props: SessionViewProps): ReactElement {
  const { session, agents } = props;
  const { t } = useI18n();
  const plan = useSessionStore((state) => state.plans[session.id]) ?? null;
  const deliveryFolders = useDeliveryFolders(session.id);
  const gates = useSessionStore((state) => state.gates);
  const ownerRoutes = useSessionStore((state) => state.ownerRoutes);
  // Unknown until the routes are read; not checked: a card may go to any agent of the session.
  const ownersChecked = useSessionStore((state) => state.ownersChecked[session.id]);
  const projects = useProjectStore((state) => state.projects);
  const folderLabelById = useMemo(() => new Map((projects.find((p) => p.id === session.project_id)?.linked_folders ?? []).map((f) => [f.id, f.label])), [projects, session.project_id]);
  const folderLabel = (id: string): string => folderLabelById.get(id) ?? id;
  const [planError, setPlanError] = useState<string | null>(null);
  // The ticks belong to one select gate and stay here until Implement selected sends them. They
  // start from the plan's preselection, taken again while the user has not touched them.
  const [ticks, setTicks] = useState<Ticks>({ gateId: null, ids: new Set(), touched: false, seededFrom: null });
  /** Cards whose dependency edit is on its way: another click or drop on them is ignored. */
  const pendingEdits = useRef(new Set<CardId>());
  const [hovered, setHovered] = useState<string | null>(null);
  const [dragCode, setDragCode] = useState<string | null>(null);
  const dragLook = useDragLook<HTMLDivElement>();
  const [cardError, setCardError] = useState<{ readonly code: string; readonly message: string } | null>(null);
  const [openCardId, setOpenCardId] = useState<CardId | null>(null);
  const [byFolder, setByFolder] = useState(false);
  const [showChain, setShowChain] = useState(false);
  const [busy, setBusy] = useState(false);
  const boxRef = useRef<HTMLDivElement>(null);
  // One read gives the cards' actuals and the minutes each appetite allows this session.
  const { actuals, appetitePolicy } = useSessionEstimateRead(session);
  const forecast = session.current_estimate ?? null;
  // A card says it has no estimate only when the forecast estimates some card.
  const estimatesSome = forecast !== null && Object.keys(forecast.cards).length > 0;

  // One read per change of the session (a dependency edit answers with the session), never polled.
  useEffect(() => { void useSessionStore.getState().loadPlan(session.id).then(setPlanError); }, [session]);
  useEffect(() => { void useSessionStore.getState().loadGates(); }, []);
  // The owners each folder of the session's cards may give, read again only when what they
  // depend on changes: the cards' folders, the folder bindings and the launched flow.
  const folderKey = [...new Set(session.cards.map((c) => c.folder_id ?? ''))].sort().join('\n');
  const bindingsKey = JSON.stringify(session.folder_bindings ?? null);
  const flowId = session.launch_snapshot?.flow.flow_id ?? null;
  const ownerRoutesRequest = useMemo(
    () => ({
      sessionId: session.id,
      folders: folderKey.split('\n').map((folder) => (folder === '' ? null : folder)),
      scopeKey: `${bindingsKey}\0${flowId ?? ''}`,
    }),
    [session.id, folderKey, bindingsKey, flowId],
  );
  useEffect(() => {
    const { sessionId, folders } = ownerRoutesRequest;
    for (const folder of folders) void useSessionStore.getState().loadOwnerRoutes(sessionId, folder);
  }, [ownerRoutesRequest]);
  const routesOf = (card: SessionCard): readonly RouteTarget[] => ownerRoutes[ownerRoutesKey(session.id, card.folder_id ?? null)] ?? [];
  // A card with no owner name has Any owner, never the first route that takes any tag.
  const routeIndex = (card: SessionCard): number => card.assigned_agent_name == null ? -1
    : routesOf(card).findIndex((r) => (r.tag ?? null) === (card.owner_tag ?? null) && r.agent_name === card.assigned_agent_name);

  const edges: readonly CardDependencyEdge[] = useMemo(() => plan?.edges ?? [], [plan]);
  const byCode = useMemo(() => new Map(session.cards.map((c) => [c.code, c])), [session.cards]);
  const later = new Set(plan?.later_codes ?? []);
  const waiting = new Set(plan?.waiting_on_blocked_codes ?? []);
  // Cards that wait, directly or through cards still to do, on a code no card has: never implemented.
  const waitsOnMissing = useMemo(() => {
    const found = new Set<string>();
    for (const card of session.cards) {
      const seen = new Set<string>([card.code]);
      const todo = [card];
      for (let at = todo.pop(); at !== undefined; at = todo.pop()) {
        if (at.depends_on_codes.some((code) => !byCode.has(code))) { found.add(card.code); break; }
        for (const code of at.depends_on_codes) {
          const next = byCode.get(code);
          if (next !== undefined && next.column !== 'Done' && !seen.has(next.code)) { seen.add(next.code); todo.push(next); }
        }
      }
    }
    return found;
  }, [session.cards, byCode]);
  const chain = plan?.critical_path_codes ?? [];
  const chainEdges = new Set(chain.slice(1).map((code, i) => `${chain[i] ?? ''}-${code}`));
  const hoverOf = useMemo(() => hoverMarks(edges, hovered), [edges, hovered]);
  const selectGate = (gates ?? []).find((g) => g.session_id === session.id && g.kind === 'select_items') ?? null;
  const gateId = selectGate?.gate_id ?? null;
  const selected = useMemo<ReadonlySet<CardId>>(() => (ticks.gateId === gateId ? ticks.ids : new Set()), [ticks, gateId]);
  const partialGroupWarnings = useMemo(() => findPartialGroupSelections(session.cards, selected), [session.cards, selected]);
  const pick = (codes: readonly string[]): SessionCard[] => codes.flatMap((code) => byCode.get(code) ?? []);
  // A card put off for later, waiting as an unaccepted chat draft, or waiting on a missing card
  // cannot be implemented (one waiting on a Blocked card can, once that card is unblocked).
  const selectable = (card: SessionCard): boolean =>
    card.chat_draft !== true && !later.has(card.code) && !waitsOnMissing.has(card.code);
  const preselectedIds = pick(plan?.preselected_codes ?? []).filter(selectable).map((c) => c.id);
  const byId = new Map(session.cards.map((c) => [c.id, c]));
  const chosen = [...selected].filter((id) => { const c = byId.get(id); return c !== undefined && selectable(c); });
  // Cards are chosen only while a select gate is open, so a tick never outlives the gate it was
  // made for and a gate's seed never replaces a choice the user made.
  const setSelected = (change: (prev: ReadonlySet<CardId>) => ReadonlySet<CardId>): void => {
    if (gateId === null) return;
    setTicks((prev) => ({ gateId, ids: change(prev.gateId === gateId ? prev.ids : new Set()), touched: true, seededFrom: prev.seededFrom }));
  };
  // Seeded when a select gate is first seen with a plan, and again while untouched when the
  // plan's preselection changes (state adjusted during render, not in an effect).
  const seedKey = preselectedIds.join(',');
  if (gateId !== null && plan !== null && (ticks.gateId !== gateId || (!ticks.touched && ticks.seededFrom !== seedKey))) {
    setTicks({ gateId, ids: new Set(preselectedIds), touched: false, seededFrom: seedKey });
  }

  // The chosen cards' total: tokens and USD summed. Their time is said once, as the summed range beside the appetite.
  const chosenTodo = chosen.filter((id) => byId.get(id)?.column !== 'Done');
  const total = forecast === null ? null
    : selectedTotal(chosenTodo.map((id) => forecast.cards[id]), null, isPartial(forecast));
  // The chosen cards' work beside the appetite: their ranges summed, a card with none named, never a silent 0.
  const chosenEstimates = chosenTodo.flatMap((id) => forecast?.cards[id] ?? []);
  const notEstimated = chosenTodo.length - chosenEstimates.length;
  const work = chosenEstimates.length === 0 ? null
    : chosenEstimates.reduce((a, e) => ({ min: a.min + e.duration_secs.min, max: a.max + e.duration_secs.max }), { min: 0, max: 0 });
  // The size the session is held to, as the daemon reads it: the resolved one, else the chosen
  // one unless it is Auto. Until the team has sized the work the daemon counts Medium.
  const held = heldSize(session.resolved_appetite) ?? heldSize(session.appetite);
  const counted = held ?? 'medium';
  const appetiteMins = appetitePolicy !== null ? appetiteMinutes(appetitePolicy, counted) : null;
  // Only a tone, where the daemon's fit check refuses: the cards' midpoints past the appetite
  // times the flow's overflow ratio, in half-seconds as it sums them. It refuses only when it has
  // to put a card off, and never the first, so one estimated card alone never warns. The daemon
  // decides what a plan may hold, so the button stays as it is.
  const limitHalfSecs = appetitePolicy !== null && appetiteMins !== null ? Math.round(appetitePolicy.overflow_ratio * appetiteMins * 120) : null;
  const aboveAppetite = work !== null && chosenEstimates.length > 1 && limitHalfSecs !== null && work.min + work.max > limitHalfSecs;
  const sizeText = appetiteMins !== null ? t('plan.appetiteOf', { size: appetiteLabel(counted), minutes: formatAppetiteMinutes(appetiteMins) }) : t('plan.appetite', { size: appetiteLabel(counted) });
  const appetiteText = aboveAppetite ? t(held === null ? 'plan.tooBigNotSized' : 'plan.tooBig', { size: sizeText })
    : held === null ? t('plan.notSized', { size: sizeText }) : sizeText;
  // The work in the appetite's own format, as the daemon's sentences say both.
  const workText = (r: { readonly min: number; readonly max: number }): string => {
    if (r.max < 60) return t('plan.underMinute');
    const [lo, hi] = [formatAppetiteMinutes(r.min / 60), formatAppetiteMinutes(r.max / 60)];
    return lo === hi ? lo : t('plan.range', { lo, hi });
  };
  const appetiteLine = [...(work !== null ? [workText(work)] : []), ...(notEstimated > 0 ? [t('plan.notEstimated', { n: notEstimated })] : []), appetiteText].join(' · ');

  const lanes: Lane[] = plan === null ? [] : [
    { key: 'done', label: t('session.done'), cards: session.cards.filter((c) => c.column === 'Done'), cap: null },
    ...plan.waves.map((w) => ({ key: `wave-${String(w.number)}`, label: t('board.wave', { n: w.number }), cards: pick(w.card_codes), cap: plan.max_parallel_cards ?? null })),
    { key: 'later', label: t('plan.later'), cards: pick(plan.later_codes), cap: null },
  ].filter((lane) => lane.cards.length > 0);

  const laterReason = (card: SessionCard): string | null => {
    if (card.chat_draft === true) return t('plan.later.draft');
    if (!later.has(card.code)) return null;
    // The person, the planner or the size limit put it off: the card does not record which.
    if (card.later === true) return t('plan.later.putOff');
    const waitsOn = card.depends_on_codes.filter((code) => later.has(code));
    if (waitsOn.length === 0) return t('plan.later.putOff');
    return t('plan.later.waitsFor', { codes: waitsOn.join(', ') });
  };

  // The round's team. While a select gate is open it is worked out here from the ticked cards,
  // as ticks change and with no daemon call: the owners their routes lead to, and the roster's
  // agents that check one of those owners, each counting only the cards whose owner it checks.
  // Otherwise each member counts the cards the daemon gave it.
  const team = session.round_team ?? null;
  // Approximate until dispatch: on the daemon a route that holds whatever the tag (no condition,
  // or one on the folder only) also owns tagged cards, so its live count can differ.
  const ownerNodesOf = (card: SessionCard): ReadonlySet<string> =>
    new Set(routesOf(card).filter((r) => (r.tag ?? null) === (card.owner_tag ?? null)).map((r) => r.node_id));
  const teamShown: readonly TeamRow[] = (() => {
    if (team === null) return [];
    if (gateId === null) return team.members.map((m) => ({ node_id: m.node_id, agent_name: m.agent_name, role: m.role, count: m.card_ids?.length ?? 0 }));
    const ticked = chosen.flatMap((id) => byId.get(id) ?? []).map(ownerNodesOf);
    // Only the agents of a step that routes cards (every such step, as the daemon checks them);
    // an agent of another step is never on the team, even when it checks an owner's work.
    const routedSteps = new Set(chosen.flatMap((id) => byId.get(id) ?? []).flatMap(routesOf).flatMap((r) => r.step_id ?? []));
    const roster = (team.roster ?? []).filter((n) => n.step_id == null || routedSteps.size === 0 || routedSteps.has(n.step_id));
    return roster.flatMap((n): TeamRow[] => {
      const owned = ticked.filter((owners) => owners.has(n.node_id)).length;
      if (owned > 0) return [{ node_id: n.node_id, agent_name: n.agent_name, role: 'owner', count: owned }];
      const checked = ticked.filter((owners) => (n.checks ?? []).some((id) => owners.has(id))).length;
      return checked > 0 ? [{ node_id: n.node_id, agent_name: n.agent_name, role: 'verifier', count: checked }] : [];
    });
  })();

  // Gives the card an owner by name ('' for Any owner) and the tags that lead there.
  const setOwner = (card: SessionCard, name: string, tags: readonly string[] = card.tags): void => {
    void useSessionStore.getState().updateCard(session.id, card.id, { assigned_agent_name: name, tags: [...tags] }).then((saved) => {
      const { ownerRouteRefusal, errorMessage } = useSessionStore.getState();
      setCardError(saved !== null ? null : { code: card.code, message: ownerRouteRefusal ?? errorMessage ?? t('plan.ownerNotChanged') });
    });
  };
  const setRoute = (card: SessionCard, value: string): void => {
    if (value === ANY_OWNER) { setOwner(card, ''); return; }
    const route = routesOf(card)[Number(value)];
    if (route === undefined) return;
    setOwner(card, route.agent_name, route.tag != null && !card.tags.includes(route.tag) ? [...card.tags, route.tag] : card.tags);
  };
  const agentNames = [...new Set(agents.map((a) => a.name))];
  const ownerPicker = (card: SessionCard): ReactElement | string => {
    const name = card.assigned_agent_name ?? null;
    const pickerClass = 'min-w-0 truncate rounded-sm bg-muted px-1 py-0.5 text-2xs text-foreground';
    if (card.column !== 'Backlog' || ownersChecked === undefined) return name ?? t('plan.noOwner');
    if (ownersChecked) {
      const routes = routesOf(card);
      if (routes.length === 0) return <span data-testid={`plan-card-no-owner-${card.code}`}>{t('plan.noAgentInFolder')}</span>;
      const index = routeIndex(card);
      return (
        <select {...part('field')} aria-label={t('plan.ownerOf', { code: card.code })} data-testid={`plan-card-owner-${card.code}`} value={name === null ? ANY_OWNER : String(index)}
          onChange={(e) => { setRoute(card, e.target.value); }} className={pickerClass}>
          <option value={ANY_OWNER}>{t('plan.anyOwner')}</option>
          {name !== null && index < 0 ? <option value="-1">{name}</option> : null}
          {routes.map((r, i) => <option key={`${r.node_id}-${r.tag ?? ''}`} value={String(i)}>{ownerLabel(r)}</option>)}
        </select>
      );
    }
    if (agentNames.length === 0) return name ?? t('plan.noOwner');
    return (
      <select {...part('field')} aria-label={t('plan.ownerOf', { code: card.code })} data-testid={`plan-card-owner-${card.code}`} value={name ?? ''}
        onChange={(e) => { setOwner(card, e.target.value); }} className={pickerClass}>
        <option value="">{t('plan.anyOwner')}</option>
        {name !== null && !agentNames.includes(name) ? <option value={name}>{name}</option> : null}
        {agentNames.map((n) => <option key={n} value={n}>{n}</option>)}
      </select>
    );
  };

  const editDependency = (card: SessionCard, code: string, remove: boolean): void => {
    const pending = pendingEdits.current;
    if (pending.has(card.id)) return;
    pending.add(card.id);
    void useSessionStore.getState().editCardDependency(session.id, card.id, code, remove).then((refusal) => {
      setCardError(refusal === null ? null : { code: card.code, message: refusal });
    }).finally(() => { pending.delete(card.id); });
  };

  // Ticking a card also ticks every card it waits for that is still to do and may be implemented.
  const toggle = (card: SessionCard, checked: boolean): void => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (!checked) { next.delete(card.id); return next; }
      if (!selectable(card)) return prev;
      next.add(card.id);
      for (const c of pick([...walkEdges(edges, card.code, 'prerequisites')])) if (c.column !== 'Done' && selectable(c)) next.add(c.id);
      return next;
    });
  };

  const renderCard = (card: SessionCard): ReactElement => {
    const missing = waitsOnMissing.has(card.code);
    const state = card.column === 'Blocked' ? 'blocked' : waiting.has(card.code) || missing ? 'waiting' : card.column === 'InProgress' ? 'running' : undefined;
    const hover = hoverOf(card.code);
    const reason = laterReason(card);
    const dropTarget = dragCode !== null && dragCode !== card.code && card.column === 'Backlog';
    return (
      <div {...part('card')} key={card.id} data-testid={`plan-card-${card.code}`} data-plan-code={card.code} data-state={dragCode === card.code ? dragLook.dragState : state} data-hover={hover} draggable
        onDragStart={(e) => { e.dataTransfer.setData('text/plain', card.code); setDragCode(card.code); dragLook.onDragStart(e); }}
        onDragEnd={() => { setDragCode(null); dragLook.onDragEnd(); }}
        onDragOver={(e) => { if (dropTarget) e.preventDefault(); }}
        onDrop={(e) => { e.preventDefault(); if (dropTarget) editDependency(card, dragCode, false); setDragCode(null); }}
        onMouseEnter={() => { setHovered(card.code); }} onMouseLeave={() => { setHovered(null); }}
        onClick={(e) => { if (!(e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement)) setOpenCardId(card.id); }}
        className={cn('cursor-pointer rounded-lg bg-card p-3 text-xs shadow-card transition-[opacity,box-shadow]',
          state === 'blocked' && 'ring-1 ring-status-error', state === 'waiting' && HATCH,
          showChain && chain.includes(card.code) && 'ring-1 ring-primary', HOVER_CLASS[hover ?? 'none'])}>
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <input {...part('checkbox', { state: { checked: selected.has(card.id) && selectable(card), disabled: gateId === null || !selectable(card) } })} type="checkbox" aria-label={t('plan.select', { code: card.code })} data-testid={`plan-card-select-${card.code}`} checked={selected.has(card.id) && selectable(card)} disabled={gateId === null || !selectable(card)}
              className="size-3.5 accent-primary" onChange={(e) => { toggle(card, e.target.checked); }} />
            <span className="font-mono text-2xs text-muted-foreground">{card.code}</span>
            <span className={`rounded-sm px-1.5 py-0.5 text-2xs ${columnPillClass(card)}`} title={cardStatusWords(session, card, deliveryFolders)}>{formatBoardColumnLabel(card.column)}</span>
          </div>
          {state === 'running' ? <span data-testid={`plan-card-running-${card.code}`} className="size-2 animate-pulse rounded-full bg-status-running" />
            : card.column === 'Done' ? <Icon name="check-circle-2" className="size-3.5 text-status-success" />
            : state === 'blocked' ? <Icon name="alert-triangle" className="size-3.5 text-status-error" /> : null}
        </div>
        <p className="mt-1.5 font-medium leading-snug text-card-foreground">{card.title}</p>
        <CardEstimateLine card={card} numbers={cardNumbers(session, card.id, actuals)} hasForecast={estimatesSome} priceInTitle className="mt-1.5" />
        {card.folder_id ? (
          <span {...part('badge', { tone: 'neutral' })} data-testid={`plan-card-folder-${card.code}`} className="mt-1.5 inline-flex items-center gap-1 rounded-sm bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground">
            <Icon name="folder" className="size-2.5" aria-hidden="true" />{folderLabel(card.folder_id)}
          </span>
        ) : null}
        <div className="mt-2 flex items-center justify-between gap-2 text-2xs text-muted-foreground">
          <span className="flex min-w-0 items-center gap-1 truncate">{t('plan.size', { size: card.size })} &middot; {ownerPicker(card)}</span>
          {card.depends_on_codes.length > 0 ? <span className="shrink-0">{t('plan.waitsFor', { codes: card.depends_on_codes.join(', ') })}</span> : null}
        </div>
        {state === 'waiting' ? (
          <p data-testid={`plan-card-waiting-${card.code}`} className="mt-1.5 text-2xs text-status-error">{t(missing ? 'plan.waitsMissing' : 'plan.waitsBlocked')}</p>
        ) : null}
        {reason !== null ? <p data-testid={`plan-card-later-${card.code}`} className="mt-1.5 text-2xs text-muted-foreground">{reason}</p> : null}
        {cardError?.code === card.code ? <p role="alert" data-testid={`plan-card-error-${card.code}`} className="mt-1.5 text-2xs text-status-error">{cardError.message}</p> : null}
      </div>
    );
  };

  const renderBuckets = (cards: readonly SessionCard[]): ReactElement => {
    const ungrouped = t('plan.ungrouped');
    const buckets = bucketCards(cards, byFolder, folderLabel, { noFolder: t('plan.noFolder'), ungrouped });
    const showLabels = byFolder || buckets.some((b) => b.name !== ungrouped || b.groupId !== null);
    return (
      <div className="space-y-3">
        {buckets.map((bucket) => (
          <div key={bucket.key} {...(bucket.groupId !== null ? { 'data-testid': `plan-group-frame-${bucket.groupId}` } : {})}
            className={bucket.groupId !== null ? 'space-y-1.5 rounded-lg border border-status-accent/40 bg-status-accent/5 p-2' : 'space-y-1.5'}>
            {showLabels ? (
              <div className="flex items-center justify-between gap-1.5 px-1 text-2xs text-muted-foreground">
                <span className="truncate font-medium">{bucket.name}</span>
                {bucket.groupId !== null ? (
                  <span className="inline-flex shrink-0 items-center gap-1 rounded-sm bg-status-accent/14 px-1.5 py-0.5 text-3xs font-medium text-status-accent">
                    <Icon name="link-2" className="size-2.5" aria-hidden="true" />{bucket.groupId}
                  </span>
                ) : null}
              </div>
            ) : null}
            {bucket.cards.map(renderCard)}
          </div>
        ))}
      </div>
    );
  };

  const openCard = session.cards.find((c) => c.id === openCardId) ?? null;
  return (
    <div data-testid="session-view-plan" className="space-y-4 px-4 pt-2 pb-6 text-foreground">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-muted-foreground">
        <label className="inline-flex items-center gap-1.5">
          <input {...part('checkbox', { state: { checked: showChain } })} type="checkbox" data-testid="plan-show-chain" checked={showChain} onChange={(e) => { setShowChain(e.target.checked); }} className="size-3.5 accent-primary" />
          {t('plan.longestChain')} <span className="tabular-nums">{t('plan.chainCards', { n: chain.length })}</span>
        </label>
        <label className="inline-flex items-center gap-1.5">
          <input {...part('checkbox', { state: { checked: byFolder } })} type="checkbox" data-testid="plan-group-by-folder" checked={byFolder} onChange={(e) => { setByFolder(e.target.checked); }} className="size-3.5 accent-primary" />
          {t('plan.groupByFolder')}
        </label>
        <span>{t('plan.dragHint')}</span>
        {selectGate === null ? <span data-testid="plan-appetite" className="tabular-nums">{appetiteLine}</span> : null}
      </div>

      {selectGate !== null ? (
        <div data-testid="plan-select-gate" className="flex items-center gap-3 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2 text-xs">
          <p className="min-w-0 flex-1 text-foreground">{selectGate.prompt} <span className="tabular-nums text-muted-foreground">{`${t('board.chosen', { count: chosen.length })}${later.size > 0 ? ` · ${t('plan.putOffCount', { n: later.size })}` : ''}`}</span>
            {total !== null ? (
              <span data-testid="plan-selected-total" className="tabular-nums text-muted-foreground">{` · ${total.text}${total.partial && notEstimated === 0 ? ` · ${partialLabel()}` : ''}`}</span>
            ) : null}
            <span data-testid="plan-appetite" className={cn('tabular-nums', aboveAppetite ? 'text-status-warning' : 'text-muted-foreground')}>{` · ${appetiteLine}`}</span>
          </p>
          <Button variant="secondary" size="sm" testId="plan-select-wave-1" disabled={preselectedIds.length === 0} onClick={() => { setSelected(() => new Set(preselectedIds)); }}>{t('plan.selectWave1')}</Button>
          <Button variant="primary" size="sm" testId="plan-implement-selected" disabled={chosen.length === 0 || busy}
            onClick={() => {
              setBusy(true);
              void useSessionStore.getState().decideGate(selectGate, { decision: 'select', item_ids: chosen }).finally(() => { setBusy(false); });
            }}>
            {t('plan.implementSelected')}
          </Button>
        </div>
      ) : null}

      {team !== null && teamShown.length > 0 ? (
        <div data-testid="plan-round-team" className="flex flex-wrap items-center gap-2 text-xs">
          <span className="font-medium tabular-nums text-foreground">{t('plan.roundTeam', { round: team.round })}</span>
          {teamShown.map((m) => (
            <span {...part('chip')} key={m.node_id} data-testid={`plan-round-member-${m.node_id}`} className="inline-flex items-center gap-1.5 rounded-sm bg-muted px-1.5 py-0.5 text-muted-foreground">
              <span className="text-foreground">{m.agent_name}</span>{t(m.role === 'owner' ? 'plan.owner' : 'plan.checks')}
              <span className="tabular-nums text-foreground">{String(m.count)}</span>
            </span>
          ))}
        </div>
      ) : null}

      {partialGroupWarnings.length > 0 ? (
        <div data-testid="plan-partial-group-warnings" className="space-y-1 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-2 text-xs text-status-warning">
          {partialGroupWarnings.map((w) => (
            <div key={w.groupId} className="flex items-center gap-2"><Icon name="alert-triangle" className="size-3.5 shrink-0" /><span>{t('plan.partialGroup', { group: w.groupId, selected: w.selectedCardCodes.join(', '), missing: w.missingCardCodes.join(', ') })}</span></div>
          ))}
        </div>
      ) : null}

      {planError !== null && plan === null ? <p className="text-mid text-muted-foreground">{planError}</p> : null}
      {plan !== null && lanes.length === 0 ? <p className="text-mid text-muted-foreground">{t('plan.noCards')}</p> : null}
      <div className="overflow-x-auto pb-4">
        <div ref={boxRef} className="relative flex w-max items-start gap-6">
          {lanes.map((lane) => (
            <div {...part('board-column')} key={lane.key} data-testid={`plan-lane-${lane.key}`} className="w-72 shrink-0 rounded-lg bg-muted/40 p-2">
              <div className="flex items-baseline gap-2 px-1 pt-0.5 pb-2 text-xs">
                <span {...part('board-column-title')} className="font-medium text-foreground">{lane.label}</span>
                <span className="tabular-nums text-muted-foreground">{String(lane.cards.length)}</span>
                {lane.cap !== null ? <span className="ml-auto tabular-nums text-muted-foreground">{t('plan.canRun', { n: lane.cap })}</span> : null}
              </div>
              {renderBuckets(lane.cards)}
            </div>
          ))}
          <PlanDependencyOverlay containerRef={boxRef} edges={edges} layoutKey={byFolder ? 'folder' : 'group'}
            isHighlighted={(e) => (showChain && chainEdges.has(`${e.prerequisite_code}-${e.card_code}`)) || (hovered !== null && hoverOf(e.prerequisite_code) === 'related' && hoverOf(e.card_code) === 'related')}
            isRemovable={(e) => byCode.get(e.card_code)?.column === 'Backlog'}
            onRemove={(e) => { const card = byCode.get(e.card_code); if (card !== undefined) editDependency(card, e.prerequisite_code, true); }} />
        </div>
      </div>

      {openCard !== null ? (
        <PlanCardDrawer card={openCard} folderLabel={openCard.folder_id ? folderLabel(openCard.folder_id) : null} laterReason={laterReason(openCard)}
          waitsFor={openCard.depends_on_codes} missingCodes={openCard.depends_on_codes.filter((code) => !byCode.has(code))}
          numbers={cardNumbers(session, openCard.id, actuals)} hasForecast={estimatesSome} statusWords={cardStatusWords(session, openCard, deliveryFolders)}
          onRemoveMissing={(code) => { editDependency(openCard, code, true); }} neededBy={edges.filter((e) => e.prerequisite_code === openCard.code).map((e) => e.card_code)}
          onSetLater={(value) => {
            // A card put off for later is no longer chosen.
            if (value) setSelected((prev) => { const next = new Set(prev); next.delete(openCard.id); return next; });
            void useSessionStore.getState().updateCard(session.id, openCard.id, { later: value });
          }}
          onClose={() => { setOpenCardId(null); }} />
      ) : null}
    </div>
  );
}

export default PlanView;
