import { useState } from 'react';
import type { ReactElement } from 'react';
import type { CardId, GateKind, SessionCard, YoloConfig } from '@prometheon/contracts';
import { Badge, Button, DrawerShell, Popover, PopoverContent, PopoverTrigger } from '@prometheon/ui';
import { AlertTriangle, Eye, Zap } from 'lucide-react';

/** The four stops YOLO can decide on its own, each its own switch. */
export const YOLO_SWITCHES: readonly { readonly kind: GateKind; readonly label: string; readonly hint: string }[] = [
  { kind: 'approve_output', label: 'Approve step results', hint: 'Each step goes on without your approval.' },
  { kind: 'select_items', label: 'Choose the cards to build', hint: 'Every card waiting in the backlog is taken.' },
  { kind: 'approve_card', label: 'Approve finished cards', hint: 'Only cards that passed QA; the others wait for you.' },
  { kind: 'approve_fix', label: 'Approve proposed fixes', hint: 'Fixes after a failed check go in without asking.' },
];

/** `value` with one switch turned on or off; the other switches and settings stay. */
export function withYoloSwitch(value: YoloConfig, kind: GateKind, on: boolean): YoloConfig {
  const rest = (value.auto_resolve_gates ?? []).filter((k) => k !== kind);
  return { ...value, auto_resolve_gates: on ? [...rest, kind] : rest };
}

/** YOLO is on exactly while one of its switches is. */
export function isYoloOn(value: YoloConfig): boolean {
  return (value.auto_resolve_gates ?? []).length > 0 || value.auto_answer_questions === true;
}

export interface YoloSwitchesPopoverProps {
  readonly enabled: boolean;
  readonly value: YoloConfig;
  readonly onChange: (next: YoloConfig) => void;
  readonly testId: string;
  /** Opens above the trigger (at the foot of a dialog) and from its left edge. */
  readonly openUp?: boolean | undefined;
}

export function YoloSwitchesPopover(props: YoloSwitchesPopoverProps): ReactElement {
  const { enabled, onChange, testId, openUp = false } = props;
  // While YOLO is off no switch is in force, whatever was set before.
  const value: YoloConfig = enabled ? props.value : {};
  const gates = value.auto_resolve_gates ?? [];
  return (
    <Popover>
      <PopoverTrigger
        variant="ghost"
        testId={testId}
        ariaLabel={enabled ? 'YOLO on: choose what goes on by itself' : 'YOLO off: choose what goes on by itself'}
        className={enabled ? 'bg-status-warning/14 text-status-warning hover:bg-status-warning/20 hover:text-status-warning' : undefined}
      >
        <Zap className="size-3.5" />
        {enabled ? 'YOLO on' : 'YOLO off'}
      </PopoverTrigger>
      <PopoverContent align={openUp ? 'start' : 'end'} testId={`${testId}-popover`} className={openUp ? 'top-auto! bottom-full! mt-0! mb-1.5 w-[20rem] p-3' : 'w-[20rem] p-3'}>
        <div className="flex flex-col gap-2.5">
          <p className="text-xs text-muted-foreground">
            Turn on what may go on without you. A switch turned on while that stop is open may decide it at once. Delivery and limits always wait for you.
          </p>
          {YOLO_SWITCHES.map((s) => (
            <label key={s.kind} className="flex cursor-pointer items-start justify-between gap-3">
              <span className="flex min-w-0 flex-col">
                <span className="text-xs font-medium text-popover-foreground">{s.label}</span>
                <span className="text-[11px] text-muted-foreground">{s.hint}</span>
              </span>
              <input
                type="checkbox"
                role="switch"
                data-testid={`${testId}-switch-${s.kind}`}
                checked={gates.includes(s.kind)}
                onChange={(e) => { onChange(withYoloSwitch(value, s.kind, e.target.checked)); }}
                className="mt-0.5 size-3.5 shrink-0 accent-primary"
              />
            </label>
          ))}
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

/** Says the session stopped and names the cards that hold it, each a link to the Board. */
export function BlockedBanner(props: {
  readonly cards: readonly SessionCard[];
  readonly blockedBy: readonly CardId[];
  readonly onOpenBoard: () => void;
}): ReactElement {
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
              <button
                type="button"
                data-testid={`session-blocked-card-${c.code}`}
                onClick={props.onOpenBoard}
                className="inline-flex items-center gap-1.5 rounded-sm bg-card px-2 py-0.5 text-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
              >
                <span className="font-mono text-muted-foreground">{c.code}</span>
                <span className="max-w-60 truncate">{c.title}</span>
                {c.qa_not_passed_flag === true ? <span className="text-status-error">QA not passed</span> : null}
              </button>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
