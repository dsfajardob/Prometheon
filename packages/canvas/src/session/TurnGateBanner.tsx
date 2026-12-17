import { useState } from 'react';
import type { ReactElement } from 'react';
import { gateCanSendBack, gateGoOnLabel } from '@prometheon/contracts';
import type { GateDecision, OpenGate } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { Hand } from 'lucide-react';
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
} from '@prometheon/ui';

export interface TurnGateBannerProps {
  readonly gate: OpenGate;
  /** Opens the Board, where the cards of a select-cards gate are chosen. */
  readonly onOpenBoard: () => void;
}

/** The open gate of a turn: one line with its question, the way on, and a small menu. */
export function TurnGateBanner(props: TurnGateBannerProps): ReactElement {
  const { gate, onOpenBoard } = props;
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [confirmStop, setConfirmStop] = useState<boolean>(false);
  const choosesCards = gate.kind === 'select_items';
  const decide = (decision: GateDecision): void => {
    setBusy(true);
    setRefusal(null);
    void useSessionStore.getState().decideGate(gate, decision).then((ok) => {
      // A stale or closed gate explains itself; anything else is refused here, in one line.
      if (!ok) setRefusal(useSessionStore.getState().errorMessage);
    }).finally(() => {
      setBusy(false);
    });
  };
  return (
    <div role="region" aria-label="Decision needed" data-testid="turn-gate-banner" className="space-y-2 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2.5 text-xs">
      <div className="flex items-center gap-3">
        <Hand className="size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
        <p className="min-w-0 flex-1 text-foreground">{gate.prompt}</p>
        {choosesCards ? (
          <Button variant="primary" size="sm" testId="turn-gate-choose-cards" onClick={onOpenBoard}>
            Choose cards
          </Button>
        ) : (
          <Button variant="primary" size="sm" testId="turn-gate-go-on" disabled={busy} onClick={() => { decide({ decision: 'approve' }); }}>
            {gateGoOnLabel(gate.kind)}
          </Button>
        )}
        <ActionMenu ariaLabel="More gate actions" testId="turn-gate-menu">
          {gateCanSendBack(gate.kind) ? (
            <DropdownMenuItem testId="turn-gate-send-back" disabled={busy} onSelect={() => { setNote(''); }}>Send back</DropdownMenuItem>
          ) : null}
          <DropdownMenuItem destructive testId="turn-gate-stop" disabled={busy} onSelect={() => { setConfirmStop(true); }}>Stop here</DropdownMenuItem>
        </ActionMenu>
      </div>
      {note !== null ? (
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (note.trim().length > 0) decide({ decision: 'send_back', note: note.trim() });
          }}
        >
          <input
            aria-label="What should change"
            data-testid="turn-gate-send-back-note"
            value={note}
            autoFocus
            onChange={(e) => { setNote(e.target.value); }}
            placeholder="What should change?"
            className={`${FIELD_CLASS} flex-1`}
          />
          <Button type="submit" variant="secondary" size="sm" disabled={busy || note.trim().length === 0}>Send back</Button>
        </form>
      ) : null}
      {refusal !== null ? (
        <p role="alert" data-testid="turn-gate-refused" className="text-status-error">{refusal}</p>
      ) : null}
      <AlertDialog open={confirmStop} onOpenChange={(open) => { if (!open) setConfirmStop(false); }}>
        <AlertDialogContent testId="turn-gate-stop-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>Stop the session here?</AlertDialogTitle>
            <AlertDialogDescription>It will not go on after this turn.</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="turn-gate-stop-cancel" onClick={() => { setConfirmStop(false); }}>Cancel</Button>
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
              Stop here
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
