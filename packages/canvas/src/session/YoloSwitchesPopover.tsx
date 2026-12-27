import { useState } from 'react';
import type { ReactElement } from 'react';
import type { CardId, SessionCard, YoloConfig } from '@prometheon/contracts';
import { Badge, Button, DrawerShell, Popover, PopoverContent, PopoverTrigger, TermHint } from '@prometheon/ui';
import { isYoloOn } from '@prometheon/domain';
import type { YoloSwitchKind } from '@prometheon/domain';
import { AlertTriangle, Eye, Zap } from 'lucide-react';

const STRINGS = {
  ariaOn: 'YOLO on: choose what goes on by itself',
  ariaOff: 'YOLO off: choose what goes on by itself',
  onFlowDefaults: 'YOLO on · flow defaults',
  on: 'YOLO on',
  off: 'YOLO off',
  intro:
    'Turn on what may go on without you. A switch turned on while that stop is open may decide it at once. Delivery and limits always wait for you.',
  approveOutputLabel: 'Approve step results',
  approveOutputHint: 'Each step goes on without your approval.',
  selectItemsLabel: 'Choose the cards to build',
  selectItemsHint: 'Every card waiting in the backlog is taken.',
  approveCardLabel: 'Approve finished cards',
  approveCardHint: 'Only cards that passed QA; the others wait for you.',
  approveFixLabel: 'Approve proposed fixes',
  approveFixHint: 'Fixes after a failed check go in on their own.',
  autoAnswerLabel: "Answer the agents' questions",
  autoAnswerHint: 'Answered for you, with the reason posted in chat.',
} as const;

/** The five stops YOLO can decide on its own, each its own switch. */
export const YOLO_SWITCHES: readonly { readonly kind: YoloSwitchKind; readonly label: string; readonly hint: string }[] = [
  { kind: 'approve_output', label: STRINGS.approveOutputLabel, hint: STRINGS.approveOutputHint },
  { kind: 'select_items', label: STRINGS.selectItemsLabel, hint: STRINGS.selectItemsHint },
  { kind: 'approve_card', label: STRINGS.approveCardLabel, hint: STRINGS.approveCardHint },
  { kind: 'approve_fix', label: STRINGS.approveFixLabel, hint: STRINGS.approveFixHint },
  { kind: 'auto_answer_questions', label: STRINGS.autoAnswerLabel, hint: STRINGS.autoAnswerHint },
];

function isYoloSwitchChecked(value: YoloConfig, kind: YoloSwitchKind): boolean {
  return kind === 'auto_answer_questions'
    ? value.auto_answer_questions === true
    : (value.auto_resolve_gates ?? []).includes(kind);
}

export interface YoloSwitchesPopoverProps {
  /** The switches shown; YOLO reads as on exactly while one of them is. */
  readonly value: YoloConfig;
  readonly onToggle: (kind: YoloSwitchKind, on: boolean) => void;
  /** Why the last change failed, in plain words. */
  readonly error?: string | undefined;
  readonly testId: string;
  /** Opens above the trigger (at the foot of a dialog) and from its left edge. */
  readonly openUp?: boolean | undefined;
  /** YOLO is on with the flow's default switches, not known here yet. */
  readonly flowDefaults?: boolean | undefined;
  /** Says how these switches differ from the agent that answers the session's chat. */
  readonly explainChat?: boolean | undefined;
}

const CHAT_HELP = 'Each switch is a fixed rule: it decides only its own stop, the same way every time. The agent that answers the chat uses its own judgment, and it never approves, merges, chooses cards or cancels for you.';

export function YoloSwitchesPopover(props: YoloSwitchesPopoverProps): ReactElement {
  const { value, onToggle, error, testId, openUp = false, flowDefaults = false, explainChat = false } = props;
  const enabled = flowDefaults || isYoloOn(value);
  return (
    <Popover>
      <PopoverTrigger
        variant="ghost"
        testId={testId}
        ariaLabel={enabled ? STRINGS.ariaOn : STRINGS.ariaOff}
        className={enabled ? 'bg-status-warning/14 text-status-warning hover:bg-status-warning/20 hover:text-status-warning' : undefined}
      >
        <Zap className="size-3.5" />
        {flowDefaults ? STRINGS.onFlowDefaults : enabled ? STRINGS.on : STRINGS.off}
      </PopoverTrigger>
      <PopoverContent align={openUp ? 'start' : 'end'} testId={`${testId}-popover`} className={openUp ? 'top-auto! bottom-full! mt-0! mb-1.5 w-[20rem] p-3' : 'w-[20rem] p-3'}>
        <div className="flex flex-col gap-2.5">
          <p className="text-xs text-muted-foreground">
            <span className="font-medium text-popover-foreground"><TermHint term="yolo" side="start" /></span>{' · '}{STRINGS.intro}
          </p>
          {YOLO_SWITCHES.map((s) => {
            const checked = isYoloSwitchChecked(value, s.kind);
            return (
              <label key={s.kind} className="flex cursor-pointer items-start justify-between gap-3">
                <span className="flex min-w-0 flex-col">
                  <span className="text-xs font-medium text-popover-foreground">{s.label}</span>
                  <span className="text-xs text-muted-foreground">{s.hint}</span>
                </span>
                <input
                  type="checkbox"
                  role="switch"
                  aria-checked={checked}
                  data-testid={`${testId}-switch-${s.kind}`}
                  checked={checked}
                  onChange={(e) => { onToggle(s.kind, e.target.checked); }}
                  className="mt-0.5 size-3.5 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                />
              </label>
            );
          })}
          {explainChat ? <p data-testid={`${testId}-chat-help`} className="text-xs text-muted-foreground">{CHAT_HELP}</p> : null}
          {error !== undefined ? (
            <p role="alert" data-testid={`${testId}-error`} className="text-xs text-destructive">{error}</p>
          ) : null}
        </div>
      </PopoverContent>
    </Popover>
  );
}

function CardDetailDrawer(props: { readonly card: SessionCard; readonly onClose: () => void }): ReactElement {
  const { card, onClose } = props;
  return (
    <DrawerShell title={`${card.code} · ${card.title}`} subtitle={card.column} onClose={onClose} testId="session-card-detail-drawer" resizable={false}>
      <div className="space-y-3 text-xs text-foreground">
        <div className="flex flex-wrap items-center gap-1.5">
          {card.auto_approved === true ? <Badge tone="warning" variant="outline">Approved by YOLO</Badge> : null}
          {card.qa_passed === true ? <Badge tone="success" variant="outline">QA passed</Badge> : null}
          {card.qa_not_passed_flag === true ? <Badge tone="danger" variant="outline">QA not passed</Badge> : null}
          <span className="tabular-nums text-muted-foreground">{`Round ${String(card.round)} · ${String(card.commits_count)} commits`}</span>
        </div>
        {card.brief.length > 0 ? <p className="whitespace-pre-wrap">{card.brief}</p> : null}
        {card.acceptance_criteria != null && card.acceptance_criteria.length > 0 ? (
          <div className="space-y-1">
            <p className="font-medium text-muted-foreground">Acceptance criteria</p>
            <p className="whitespace-pre-wrap">{card.acceptance_criteria}</p>
          </div>
        ) : null}
      </div>
    </DrawerShell>
  );
}

/** Header button and drawer listing the cards YOLO approved, so the person can look at them later. */
export function ReviewLater(props: { readonly cards: readonly SessionCard[] }): ReactElement | null {
  const [open, setOpen] = useState<boolean>(false);
  const [detailId, setDetailId] = useState<CardId | null>(null);
  const approved = props.cards.filter((c) => c.auto_approved === true);
  if (approved.length === 0) return null;
  const detail = approved.find((c) => c.id === detailId);
  return (
    <>
      <Button variant="ghost" size="sm" testId="session-review-later" onClick={() => { setOpen(true); }}>
        <Eye />
        <span className="tabular-nums">{`Review later · ${String(approved.length)}`}</span>
      </Button>
      {open ? (
        <div className="fixed inset-y-0 right-0 z-40 flex">
          {detail !== undefined ? <CardDetailDrawer card={detail} onClose={() => { setDetailId(null); }} /> : null}
          <DrawerShell title="Review later" subtitle="Cards YOLO approved for you" onClose={() => { setOpen(false); setDetailId(null); }} testId="session-review-later-drawer" resizable={false} defaultWidth={340}>
            <ul className="space-y-1">
              {approved.map((c) => (
                <li key={c.id}>
                  <button
                    type="button"
                    data-testid={`session-review-later-card-${c.code}`}
                    onClick={() => { setDetailId(c.id); }}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  >
                    <span className="shrink-0 font-mono text-muted-foreground">{c.code}</span>
                    <span className="truncate">{c.title}</span>
                  </button>
                </li>
              ))}
            </ul>
          </DrawerShell>
        </div>
      ) : null}
    </>
  );
}

function BlockedCardLabel(props: { readonly card: SessionCard }): ReactElement {
  const c = props.card;
  return (
    <>
      <span className="font-mono text-muted-foreground">{c.code}</span>
      <span className="max-w-60 truncate">{c.title}</span>
      {c.qa_not_passed_flag === true ? <span className="text-status-error">QA not passed</span> : null}
    </>
  );
}

/** Says the session stopped and names the cards that hold it, each a link to the Board. */
export function BlockedBanner(props: {
  readonly cards: readonly SessionCard[];
  readonly blockedBy: readonly CardId[];
  /** Missing while the Board is hidden: the chips then only name the cards. */
  readonly onOpenBoard?: (() => void) | undefined;
}): ReactElement {
  const { onOpenBoard } = props;
  const held = props.cards.filter((c) => props.blockedBy.includes(c.id));
  return (
    <div role="alert" data-testid="session-blocked-banner" className="mx-4 mt-1 flex flex-col gap-1.5 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-2 text-xs text-status-warning">
      <div className="flex items-center gap-2 font-medium">
        <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
        <span>Blocked: needs you. YOLO stopped here; decide on these cards to go on.</span>
      </div>
      {held.length > 0 ? (
        <ul className="flex flex-wrap gap-1.5">
          {held.map((c) => (
            <li key={c.id}>
              {onOpenBoard !== undefined ? (
                <button
                  type="button"
                  data-testid={`session-blocked-card-${c.code}`}
                  onClick={onOpenBoard}
                  className="inline-flex items-center gap-1.5 rounded-sm bg-card px-2 py-0.5 text-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                >
                  <BlockedCardLabel card={c} />
                </button>
              ) : (
                <span data-testid={`session-blocked-card-${c.code}`} className="inline-flex items-center gap-1.5 rounded-sm bg-card px-2 py-0.5 text-foreground">
                  <BlockedCardLabel card={c} />
                </span>
              )}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
