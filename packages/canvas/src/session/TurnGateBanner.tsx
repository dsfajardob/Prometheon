import { useState } from 'react';
import type { ReactElement } from 'react';
import { gateCanSendBack, gateGoOnLabel } from '@prometheon/contracts';
import type { GateDecision, OpenGate } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  DropdownMenuItem,
  FIELD_CLASS,
  Icon,
  Protected,
  part,
  useI18n,
} from '@prometheon/ui';

export interface TurnGateBannerProps {
  readonly gate: OpenGate;
  /** Opens the Board, where the cards of a select-cards gate are chosen. */
  readonly onOpenBoard: () => void;
  /** The step's draft review comments: Send back takes them, so its note may stay empty. */
  readonly drafts?: number | undefined;
}

/** The open gate of a turn: one line with its question, the way on, and a small menu. */
export function TurnGateBanner(props: TurnGateBannerProps): ReactElement {
  const { gate, onOpenBoard } = props;
  const drafts = props.drafts ?? 0;
  const { t } = useI18n();
  const goOn = t(gateGoOnLabel(gate.kind) === 'Continue' ? 'gateBanner.continue' : 'board.approve');
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [confirmStop, setConfirmStop] = useState<boolean>(false);
  // The daemon's sentence when approval meets open review comments; confirming approves anyway.
  const [openComments, setOpenComments] = useState<string | null>(null);
  const choosesCards = gate.kind === 'select_items';
  const canSendBack = note !== null && (note.trim().length > 0 || drafts > 0);
  const decide = (decision: GateDecision, confirmOpenComments = false): void => {
    setBusy(true);
    setRefusal(null);
    const options = confirmOpenComments ? { confirmOpenComments: true } : undefined;
    void useSessionStore.getState().decideGate(gate, decision, undefined, options).then((ok) => {
      if (ok) return;
      // A stale or closed gate explains itself; open comments ask; anything else is refused here, in one line.
      const after = useSessionStore.getState();
      if (after.lastGateConflictReason === 'open_comments') setOpenComments(after.lastGateError ?? '');
      else setRefusal(after.errorMessage);
    }).finally(() => {
      setBusy(false);
    });
  };
  return (
    <Protected level="guarded">
    <div role="region" aria-label={t('gateBanner.region')} data-testid="turn-gate-banner" className="space-y-2 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2.5 text-xs">
      <div className="flex items-center gap-3">
        <Icon name="hand" className="size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
        <p className="min-w-0 flex-1 text-foreground">{gate.prompt}</p>
        {choosesCards ? (
          <Button variant="primary" size="sm" testId="turn-gate-choose-cards" onClick={onOpenBoard}>
            {t('gateBanner.chooseCards')}
          </Button>
        ) : (
          <Button variant="primary" size="sm" testId="turn-gate-go-on" disabled={busy} onClick={() => { decide({ decision: 'approve' }); }}>
            {goOn}
          </Button>
        )}
        <ActionMenu ariaLabel={t('gateBanner.more')} testId="turn-gate-menu">
          {gateCanSendBack(gate) ? (
            <DropdownMenuItem testId="turn-gate-send-back" disabled={busy} onSelect={() => { setNote(''); }}>{t('board.sendBack')}</DropdownMenuItem>
          ) : null}
          <DropdownMenuItem destructive testId="turn-gate-stop" disabled={busy} onSelect={() => { setConfirmStop(true); }}>{t('gateBanner.stopHere')}</DropdownMenuItem>
        </ActionMenu>
      </div>
      {note !== null ? (
        <form
          className="flex flex-wrap items-center gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (canSendBack) decide({ decision: 'send_back', note: note.trim() });
          }}
        >
          <input
            {...part('field')}
            aria-label={t('board.whatChanges')}
            data-testid="turn-gate-send-back-note"
            value={note}
            autoFocus
            onChange={(e) => { setNote(e.target.value); }}
            placeholder={drafts > 0 ? t('gateBanner.whatChangesOptional') : t('board.whatChanges')}
            className={`${FIELD_CLASS} flex-1`}
          />
          <Button type="submit" variant="secondary" size="sm" disabled={busy || !canSendBack}>{t('board.sendBack')}</Button>
          {drafts > 0 ? (
            <p data-testid="turn-gate-send-back-drafts" className="w-full tabular-nums text-muted-foreground">
              {t(drafts === 1 ? 'gateBanner.drafts.one' : 'gateBanner.drafts.other', { n: drafts })}
            </p>
          ) : null}
        </form>
      ) : null}
      {refusal !== null ? (
        <p role="alert" data-testid="turn-gate-refused" className="text-status-error">{refusal}</p>
      ) : null}
      <AlertDialog open={openComments !== null} onOpenChange={(open) => { if (!open) setOpenComments(null); }}>
        <AlertDialogContent testId="turn-gate-open-comments">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('gateBanner.openCommentsTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{openComments}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="turn-gate-open-comments-cancel" onClick={() => { setOpenComments(null); }}>{t('ui.common.cancel')}</Button>
            <Button
              variant="primary"
              size="sm"
              testId="turn-gate-open-comments-accept"
              disabled={busy}
              onClick={() => {
                setOpenComments(null);
                decide({ decision: 'approve' }, true);
              }}
            >
              {t('gateBanner.anyway', { action: goOn })}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog open={confirmStop} onOpenChange={(open) => { if (!open) setConfirmStop(false); }}>
        <AlertDialogContent testId="turn-gate-stop-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('gateBanner.stopTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('gateBanner.stopBody')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="turn-gate-stop-cancel" onClick={() => { setConfirmStop(false); }}>{t('ui.common.cancel')}</Button>
            <Button
              variant="danger"
              size="sm"
              testId="turn-gate-stop-accept"
              disabled={busy}
              onClick={() => {
                setConfirmStop(false);
                decide({ decision: 'stop' });
              }}
            >
              {t('gateBanner.stopHere')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
    </Protected>
  );
}
