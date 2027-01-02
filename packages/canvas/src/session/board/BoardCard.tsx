import { memo, useState } from 'react';
import type { DragEvent, MouseEvent, NamedExoticComponent, ReactElement } from 'react';
import type { AgentProfile, BoardColumn, CardId, SessionId } from '@prometheon/contracts';
import type { CardMove } from '@prometheon/domain';
import {
  Badge,
  Button,
  FIELD_CLASS,
  FailureReasonLine,
  Icon,
  Popover,
  PopoverContent,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import { OfflineGuard } from '../../ConnectionStatusStrip';
import { motionDuration } from '../../settings/applySettings';
import { CardChildRuns } from '../ChildFlowsPanel';
import { LiveActivityLine } from '../LiveActivityLine';
import { ToneGlyph } from '../ToneGlyph';
import { AgentFace } from '../talk/AgentFace';
import { tonePresentation } from '../timelineTone';
import type { CardChip, CardChipLook } from './cardChips';
import type { CardFace } from './cardFace';
import type { CardSignal } from './cardSignal';
import { CardMenu } from './CardMenu';
import { StageGlyph } from './StageGlyph';
import { BOARD_CARD_ID_ATTR } from './useBoardKeys';
import type { CardActionId } from './types';

/** What a card asks of its Board; one stable object for every card, so a card re-renders only when its face changes. */
export interface BoardCardHandlers {
  /** `null` where no panel can open a card (a Board mounted alone). */
  readonly open: ((cardId: CardId) => void) | null;
  /** The card was clicked or took the focus: it becomes the Board's cursor. */
  readonly focus: (code: string) => void;
  readonly action: (id: CardActionId, cardId: CardId) => void;
  /** The card's menu opens on its `…` button or closes. */
  readonly menu: (cardId: CardId, open: boolean) => void;
  /** A right-click opens the card's menu at the pointer. */
  readonly contextMenu: (event: MouseEvent<HTMLDivElement>, cardId: CardId) => void;
  readonly tick: (cardId: CardId) => void;
  readonly dragStart: (event: DragEvent<HTMLDivElement>, cardId: CardId) => void;
  readonly dragEnd: () => void;
  readonly sendBackNote: (cardId: CardId, note: string) => void;
  readonly sendBackSubmit: (cardId: CardId) => void;
  /** The pointer or the focus is on a card's "waits on" chip (`null`: it left). */
  readonly relations: (code: string | null) => void;
}

export interface BoardCardProps {
  readonly face: CardFace;
  /** `faceKey(face)`: the card renders again only when it changes. */
  readonly faceKey: string;
  readonly sessionId: SessionId;
  readonly agents: readonly AgentProfile[];
  readonly handlers: BoardCardHandlers;
}

/** A move this recent slides in; older ones (the log read again on connect) do not. */
const FRESH_MOVE_MS = 5_000;
const MOVE_MS = 180;
/** The move each card element last slid in for, so that a render never slides it twice. */
const slidFor = new WeakMap<HTMLElement, CardMove>();

/** A fresh move into the card's column slides it in; a move that starts and ends in one column does not. */
function slideIn(el: HTMLElement | null, move: CardMove | null, column: BoardColumn): void {
  if (el === null || move === null || move.to !== column || slidFor.get(el) === move) return;
  slidFor.set(el, move);
  const duration = motionDuration(MOVE_MS);
  if (move.from === move.to || Date.now() - move.atUtcMs > FRESH_MOVE_MS || typeof el.animate !== 'function' || duration === 0) return;
  el.animate([{ opacity: 0, transform: 'translateY(-6px)' }, { opacity: 1, transform: 'none' }], { duration, easing: 'ease-out' });
}

/** The card's own menu and popovers, drawn in portals: their events bubble to the card in React. */
const OWN_LAYER = '[role="menu"], [data-part="popover"], [data-part="menu"]';

let renderProbe: ((code: string) => void) | null = null;
/** Tests count card renders with this; `null` stops counting. */
export function setBoardCardRenderProbe(probe: ((code: string) => void) | null): void {
  renderProbe = probe;
}

// Chips give way when a wide type fills the row: each shrinks to its ellipsis (its words in the
// title), the "+N" keeps its width.
const CHIP_BASE = 'inline-flex h-5 min-w-0 items-center gap-1 rounded-sm px-1.5 text-2xs leading-4 tabular-nums';
const CHIP_LOOK: Readonly<Record<CardChipLook, string>> = {
  warning: 'bg-status-warning/14 font-medium text-status-warning',
  secondary: 'bg-secondary text-secondary-foreground',
  secondary_warning: 'bg-status-warning/14 text-status-warning',
  secondary_success: 'bg-secondary text-status-success',
  folder: 'bg-primary/14 font-medium text-foreground',
  group: 'bg-status-accent/14 font-medium text-status-accent',
  badge_danger: '',
  badge_warning: '',
  badge_neutral: '',
  badge_warning_outline: '',
};

function ChipIcon(props: { readonly chip: CardChip }): ReactElement | null {
  return props.chip.icon === null ? null : <Icon name={props.chip.icon} className="size-3 shrink-0" aria-hidden="true" />;
}

function InsideChip(props: { readonly chip: CardChip; readonly face: CardFace }): ReactElement {
  const { chip, face } = props;
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen} className="flex min-w-0">
      <button
        {...part('chip')}
        type="button"
        data-testid={chip.testId ?? undefined}
        aria-expanded={open}
        title={chip.title ?? chip.text}
        onClick={() => { setOpen(!open); }}
        className={cn(CHIP_BASE, CHIP_LOOK[chip.look], 'cursor-pointer transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50')}
      >
        <ChipIcon chip={chip} />
        <span className="truncate">{chip.text}</span>
      </button>
      <PopoverContent align="start" testId={`board-card-inside-runs-${face.code}`} className="w-72 p-2">
        <CardChildRuns runs={face.insideRuns} />
      </PopoverContent>
    </Popover>
  );
}

function Chip(props: { readonly chip: CardChip; readonly face: CardFace; readonly handlers: BoardCardHandlers; readonly keep?: boolean }): ReactElement {
  const { chip, face, handlers } = props;
  const title = chip.title ?? chip.text;
  const testId = chip.testId ?? undefined;
  const words = <span className="truncate">{chip.text}</span>;
  // A count chip (three characters or fewer) never gives way; only worded chips truncate.
  const give = props.keep === true || chip.text.length <= 3 ? 'shrink-0' : 'min-w-0';
  switch (chip.look) {
    case 'badge_danger':
    case 'badge_warning':
    case 'badge_neutral':
      return <Badge tone={chip.look === 'badge_danger' ? 'danger' : chip.look === 'badge_warning' ? 'warning' : 'neutral'} testId={testId} title={title} className={cn('h-5', give)}>{words}</Badge>;
    case 'badge_warning_outline':
      return <Badge tone="warning" variant="outline" testId={testId} title={title} className={cn('h-5 gap-1', give)}><ChipIcon chip={chip} />{words}</Badge>;
    case 'warning':
    case 'secondary':
    case 'secondary_warning':
    case 'secondary_success':
    case 'folder':
    case 'group':
      break;
    default:
      return chip.look satisfies never;
  }
  if (chip.id === 'inside') return <InsideChip chip={chip} face={face} />;
  // What the card waits on lights up, with what waits on it, while the chip is pointed at or focused.
  const relations = chip.id === 'waits_on'
    ? {
        tabIndex: 0,
        onPointerEnter: () => { handlers.relations(face.code); },
        onPointerLeave: () => { handlers.relations(null); },
        onFocus: () => { handlers.relations(face.code); },
        onBlur: () => { handlers.relations(null); },
      }
    : {};
  return (
    <span data-testid={testId} title={title} className={cn(CHIP_BASE, give, CHIP_LOOK[chip.look], chip.id === 'waits_on' && 'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50')} {...relations}>
      <ChipIcon chip={chip} />
      {words}
    </span>
  );
}

function SignalWords(props: { readonly signal: CardSignal; readonly face: CardFace; readonly sessionId: SessionId }): ReactElement {
  const { signal, face, sessionId } = props;
  if (signal.kind === 'failure' && face.failure !== null) {
    return <FailureReasonLine failure={face.failure} testId={signal.testId ?? undefined} className="min-w-0 flex-1" />;
  }
  if (signal.kind === 'live') {
    return (
      <span className="flex min-w-0 flex-1 text-muted-foreground">
        <LiveActivityLine sessionId={sessionId} invocationId={face.invocationId} widthClassName="" withAction>
          <span className="min-w-0 truncate">{signal.text}</span>
        </LiveActivityLine>
      </span>
    );
  }
  const text = signal.tone === 'success' ? 'text-status-success' : (tonePresentation(signal.tone).text ?? 'text-muted-foreground');
  return (
    <span
      data-testid={signal.testId ?? undefined}
      {...(signal.kind === 'retest' && signal.state !== null ? { 'data-retest': signal.state } : {})}
      {...(signal.kind === 'landing' && signal.state !== null ? { 'data-landing': signal.state } : {})}
      title={signal.text}
      className={cn('min-w-0 flex-1 truncate tabular-nums', text)}
    >
      {signal.text}
    </span>
  );
}

function SignalAction(props: { readonly signal: CardSignal; readonly face: CardFace; readonly handlers: BoardCardHandlers }): ReactElement | null {
  const { signal, face, handlers } = props;
  const action = signal.action;
  if (action === null) return null;
  const run = (): void => { handlers.action(action.id, face.id); };
  if (action.approve === true) {
    return (
      <OfflineGuard control="card-approve">{(offline) => (
        <Button
          variant="secondary"
          size="xs"
          testId={action.testId}
          disabled={face.actionBusy || offline}
          onClick={run}
          title={action.label}
          className="min-w-0 max-w-[50%] shrink-0 bg-status-success/14 text-status-success hover:bg-status-success/22 hover:text-status-success"
        >
          <span className="truncate">{action.label}</span>
        </Button>
      )}</OfflineGuard>
    );
  }
  return <Button variant="secondary" size="xs" testId={action.testId} disabled={face.actionBusy} onClick={run} title={action.label} className="min-w-0 max-w-[50%] shrink-0"><span className="truncate">{action.label}</span></Button>;
}

function SignalLine(props: { readonly face: CardFace; readonly sessionId: SessionId; readonly handlers: BoardCardHandlers }): ReactElement | null {
  const { face, sessionId, handlers } = props;
  const signal = face.signal;
  if (signal === null) return null;
  return (
    <div data-testid={`board-card-signal-${face.code}`} data-kind={signal.kind} data-tone={signal.tone} className="mt-1.5 flex min-w-0 items-center gap-1.5 text-2xs leading-4">
      {signal.tone === 'success'
        ? <Icon name="check" className="size-3 shrink-0 text-status-success-glyph" aria-hidden="true" />
        : <ToneGlyph tone={signal.tone} className="size-3" />}
      <SignalWords signal={signal} face={face} sessionId={sessionId} />
      <SignalAction signal={signal} face={face} handlers={handlers} />
    </div>
  );
}

function BoardCardView(props: BoardCardProps): ReactElement {
  const { face, sessionId, agents, handlers } = props;
  const { t } = useI18n();
  renderProbe?.(face.code);
  const code = face.code;
  const mark = face.hoverMark;
  return (
    <div
      {...part('board-card', { state: { focus: face.cursor, selected: face.selected, dragging: face.dragState !== null } })}
      ref={(el) => { slideIn(el, face.move, face.column); }}
      role="listitem"
      aria-label={face.ariaLabel}
      {...(face.selected ? { 'aria-current': 'true' as const } : {})}
      {...{ [BOARD_CARD_ID_ATTR]: face.id }}
      tabIndex={face.tabStop ? 0 : -1}
      data-testid={`board-card-${code}`}
      data-hover={mark ?? undefined}
      data-focused={face.cursor ? 'true' : undefined}
      draggable={face.draggable}
      onDragStart={(e) => { handlers.dragStart(e, face.id); }}
      onDragEnd={handlers.dragEnd}
      onFocus={() => { if (!face.cursor) handlers.focus(code); }}
      onContextMenu={(e) => {
        // Events reach the card through the portals of its own menu and popovers: those keep them.
        if (e.target instanceof Element && e.target.closest(OWN_LAYER) !== null) return;
        handlers.contextMenu(e, face.id);
      }}
      onClick={(e) => {
        if (e.target instanceof Element && e.target.closest(OWN_LAYER) !== null) return;
        handlers.focus(code);
        // A click on one of the card's own controls stays with that control.
        const control = e.target instanceof Element ? e.target.closest('button,input,a,summary,textarea,select,label,details') : null;
        if (control === null || control === e.currentTarget) handlers.open?.(face.id);
      }}
      // The card owns the ink (a theme may set the part's `color`): its texts inherit it, the
      // quiet ones as a softer share of it, so a recoloured card keeps them.
      // The cursor and the focus draw an outline and the related mark a border: a ring is a
      // box-shadow, which a look whose card elevation is `none` would drop with the card's shadow.
      className={cn(
        'group/card relative rounded-lg border bg-card px-3 py-2.5 text-xs text-card-foreground shadow-card',
        'transition-[border-color,outline-color,opacity] duration-100',
        '[contain-intrinsic-size:auto_6rem] [content-visibility:auto]',
        face.cursor
          ? 'outline-2 -outline-offset-1 outline-ring/60'
          : 'outline-none focus-visible:outline-2 focus-visible:-outline-offset-1 focus-visible:outline-ring/60',
        mark === 'related' ? 'border-edge-active' : face.selected ? 'border-primary/60' : 'border-border hover:border-border-strong',
        mark === 'dimmed' && 'opacity-50',
      )}
    >
      {face.selected ? <span aria-hidden="true" className="pointer-events-none absolute inset-0 rounded-lg bg-primary/5" /> : null}
      <div className="flex h-5 items-center gap-1.5">
        {face.tick !== null ? (
          <span className="flex size-4 shrink-0 items-center justify-center">
            <input
              {...part('checkbox', { state: { checked: face.tick.checked } })}
              type="checkbox"
              aria-label={t('board.choose', { code })}
              data-testid={`board-choose-${code}`}
              checked={face.tick.checked}
              onChange={() => { handlers.tick(face.id); }}
              className="size-3.5 accent-primary"
            />
          </span>
        ) : (
          <StageGlyph
            column={face.column}
            chosenForRound={face.chosenForRound}
            tone={face.light.tone}
            live={face.live}
            label={face.lightLabel}
            testId={`board-card-light-${code}`}
          />
        )}
        {face.showKey ? <span className="font-mono text-2xs tabular-nums text-current/72">{code}</span> : null}
        <div data-testid={`board-card-facts-${code}`} className="ml-auto flex min-w-0 items-center gap-1.5">
          <span className="relative flex h-5 min-w-5 items-center justify-end">
            {face.age !== null ? (
              <span
                data-testid={`board-card-line-${code}`}
                title={face.age.title}
                className={cn('text-2xs tabular-nums text-muted-foreground transition-opacity duration-100 group-hover/card:opacity-0 group-focus-within/card:opacity-0', (face.cursor || face.menuOpen) && 'opacity-0')}
              >
                <span aria-hidden="true">{face.age.text}</span>
                <span className="sr-only">{face.age.sentence}</span>
              </span>
            ) : null}
            {face.menu.length > 0 ? (
              // The `…` fades in over the time on hover, on focus and on the cursor card.
              <span className={cn('absolute top-1/2 right-0 flex -translate-y-1/2 opacity-0 transition-opacity duration-100 group-hover/card:opacity-100 group-focus-within/card:opacity-100 has-[[aria-expanded=true]]:opacity-100 pointer-coarse:opacity-100', (face.cursor || face.menuOpen) && 'opacity-100')}>
                <CardMenu
                  code={code}
                  items={face.menu}
                  onAction={(id) => { handlers.action(id, face.id); }}
                  point={face.menuPoint}
                  open={face.menuOpen}
                  onOpenChange={(open) => { handlers.menu(face.id, open); }}
                />
              </span>
            ) : null}
          </span>
          {face.agent !== null ? (
            <span data-testid={`board-card-agent-${code}`} title={face.agent.name} className="inline-flex shrink-0">
              <AgentFace agentId={face.agent.id ?? undefined} name={face.agent.name} agents={agents} size={16} />
            </span>
          ) : null}
        </div>
      </div>

      <h4 title={face.title} className="mt-1.5 text-mid leading-[1.125rem] font-medium">
        {handlers.open === null ? <span className="line-clamp-3">{face.title}</span> : (
          <button
            {...part('link')}
            type="button"
            tabIndex={-1}
            data-testid={`board-card-open-${code}`}
            onClick={() => { handlers.open?.(face.id); }}
            className="line-clamp-3 cursor-pointer text-left hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            {face.title}
          </button>
        )}
      </h4>

      <SignalLine face={face} sessionId={sessionId} handlers={handlers} />

      {face.sendBack !== null ? (
        <form
          className="mt-2 flex gap-1.5"
          onSubmit={(event) => {
            event.preventDefault();
            handlers.sendBackSubmit(face.id);
          }}
        >
          <input
            {...part('field')}
            aria-label={t('board.whatChangesIn', { code })}
            data-testid={`board-send-back-note-${code}`}
            value={face.sendBack.note}
            autoFocus
            onChange={(e) => { handlers.sendBackNote(face.id, e.target.value); }}
            placeholder={t('board.whatChanges')}
            className={`${FIELD_CLASS} h-7 min-w-0 flex-1 text-xs`}
          />
          <Button type="submit" variant="secondary" size="xs" testId={`board-send-back-submit-${code}`} disabled={face.sendBack.busy}>{t('turn.send')}</Button>
        </form>
      ) : null}

      {face.errors.map((error) => (
        <p key={error.testId} role="alert" data-testid={error.testId} className="mt-1.5 text-2xs text-status-error">
          {error.text}
          {error.detail !== null ? <span className="block text-muted-foreground">{error.detail}</span> : null}
        </p>
      ))}

      {face.chips.length > 0 || face.more !== null ? (
        <div data-testid={`board-card-chips-${code}`} className="mt-2 flex items-center gap-1 overflow-hidden">
          {face.chips.map((chip) => <Chip key={chip.key} chip={chip} face={face} handlers={handlers} />)}
          {face.more !== null ? <Chip chip={face.more} face={face} handlers={handlers} keep /> : null}
        </div>
      ) : null}
    </div>
  );
}

/** One Board card (W8-BOARD §5.4): key, title, one signal line, one row of chips. */
export const BoardCard: NamedExoticComponent<BoardCardProps> = memo(
  BoardCardView,
  (prev, next) => prev.faceKey === next.faceKey && prev.handlers === next.handlers && prev.sessionId === next.sessionId && prev.agents === next.agents,
);
