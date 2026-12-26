import { useId, useState } from 'react';
import type { ReactElement } from 'react';
import { createPortal } from 'react-dom';
import type { AgentProfile, LinkedFolder } from '@prometheon/contracts';
import { canAgentRunShell, useDisclaimerStore } from '@prometheon/domain';
import { Button, Dialog, DialogContent } from '@prometheon/ui';
import { Terminal } from 'lucide-react';

export interface ExecutionDisclaimerPanelProps {
  /** The dialog variant: the confirm button is the one filled action and the box takes focus. */
  readonly primary?: boolean | undefined;
  readonly className?: string | undefined;
  readonly onAccepted?: (() => void) | undefined;
  /** Also shown once accepted, to read again (Help); without the box and the button then. */
  readonly showAccepted?: boolean | undefined;
}

/**
 * The local execution disclaimer on one screen: its text, an "I understand" box and the confirm
 * button. Renders nothing until the text is read or once the current version is accepted.
 */
export function ExecutionDisclaimerPanel(props: ExecutionDisclaimerPanelProps): ReactElement | null {
  const { primary = false, className = '', onAccepted, showAccepted = false } = props;
  const view = useDisclaimerStore((s) => s.view);
  const [understood, setUnderstood] = useState<boolean>(false);
  const [busy, setBusy] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const titleId = useId();
  if (view === null || (view.status.status === 'accepted' && !showAccepted)) return null;
  const accepted = view.status.status === 'accepted';
  const { disclaimer } = view;
  const confirm = (): void => {
    setBusy(true);
    setError(null);
    void useDisclaimerStore.getState().accept().then((failed): void => {
      setBusy(false);
      if (failed === null) {
        onAccepted?.();
        return;
      }
      setError(failed);
      setUnderstood(false);
    });
  };
  return (
    <section data-testid="execution-disclaimer-panel" aria-labelledby={titleId} className={`flex flex-col gap-3 text-xs ${className}`}>
      <div className="flex flex-col gap-1">
        <h3 id={titleId} className="text-sm font-semibold tracking-tight text-foreground">{disclaimer.title}</h3>
        <p className="text-muted-foreground">
          {disclaimer.summary}
          {view.status.status === 'outdated_version' ? ' The text changed since you last accepted it.' : ''}
        </p>
      </div>
      <dl className="grid grid-cols-2 gap-x-6 gap-y-2">
        {disclaimer.sections.map((s) => (
          <div key={s.topic}>
            <dt className="font-medium text-foreground">{s.heading}</dt>
            <dd className="leading-snug text-muted-foreground">{s.body}</dd>
          </div>
        ))}
      </dl>
      {accepted ? <p data-testid="execution-disclaimer-accepted" className="text-muted-foreground">You accepted this text.</p> : (
      <div className="flex items-center justify-between gap-3">
        <label className="flex items-center gap-2 text-foreground">
          <input
            type="checkbox"
            data-testid="execution-disclaimer-understood"
            className="accent-primary"
            autoFocus={primary}
            checked={understood}
            disabled={busy}
            onChange={(e): void => { setUnderstood(e.currentTarget.checked); }}
          />
          I understand
        </label>
        <Button
          type="button"
          variant={primary ? 'primary' : 'secondary'}
          size="sm"
          testId="execution-disclaimer-confirm"
          disabled={!understood || busy}
          onClick={confirm}
        >
          {disclaimer.accept_label}
        </Button>
      </div>
      )}
      {error !== null ? <p role="alert" className="text-status-error">{error}</p> : null}
    </section>
  );
}

/**
 * The disclaimer in a small dialog, opened only when a launch the person made was refused for it.
 * After accepting, they repeat the action themselves. It sits above other dialogs (a trial form
 * may still be open) and gives focus back to where it was when it closes.
 */
export function ExecutionDisclaimerDialog(): ReactElement | null {
  const open = useDisclaimerStore((s) => s.promptOpen);
  const view = useDisclaimerStore((s) => s.view);
  const loadError = useDisclaimerStore((s) => s.loadError);
  const [seenOpen, setSeenOpen] = useState<boolean>(false);
  const [returnTo, setReturnTo] = useState<HTMLElement | null>(null);
  if (open !== seenOpen) {
    setSeenOpen(open);
    setReturnTo(open && document.activeElement instanceof HTMLElement ? document.activeElement : null);
  }
  const close = (): void => {
    useDisclaimerStore.getState().closePrompt();
    returnTo?.focus();
  };
  if (!open) return null;
  return createPortal(
    <div className="relative z-[60]">
    <Dialog open={open} onOpenChange={(next): void => { if (!next) close(); }}>
      <DialogContent testId="execution-disclaimer-dialog" ariaLabel="Local execution disclaimer" className="max-w-2xl">
        <div className="px-5 py-5">
          {view !== null && view.status.status === 'accepted' ? (
            <ExecutionDisclaimerPanel showAccepted />
          ) : view === null && loadError !== null ? (
            <div className="flex items-center justify-between gap-3 text-xs">
              <p role="alert" data-testid="execution-disclaimer-load-error" className="text-status-error">
                The disclaimer could not be read: {loadError}
              </p>
              <Button type="button" variant="secondary" size="sm" testId="execution-disclaimer-retry" onClick={(): void => { void useDisclaimerStore.getState().load(); }}>
                Try again
              </Button>
            </div>
          ) : view === null ? (
            <p className="text-xs text-muted-foreground">Reading the disclaimer…</p>
          ) : (
            <ExecutionDisclaimerPanel primary onAccepted={close} />
          )}
        </div>
      </DialogContent>
    </Dialog>
    </div>,
    document.body,
  );
}

export interface ShellFolderWarningProps {
  readonly folders: readonly LinkedFolder[];
  readonly agents: readonly AgentProfile[];
  readonly testId: string;
}

/** How many agents the warning names before it counts the rest. */
const NAMED_AGENTS = 3;

/**
 * One quiet, non-blocking note: agents that can run shell commands work in the linked folders
 * as the user, and a folder's access setting does not stop a command.
 */
export function ShellFolderWarning(props: ShellFolderWarningProps): ReactElement | null {
  const { folders, agents, testId } = props;
  const shell = agents.filter(canAgentRunShell);
  if (folders.length === 0 || shell.length === 0) return null;
  const more = shell.length - NAMED_AGENTS;
  const names = shell.slice(0, NAMED_AGENTS).map((a) => a.name).join(', ');
  return (
    <p role="note" data-testid={testId} className="flex items-start gap-2 rounded-lg bg-status-warning/14 px-3.5 py-2.5 text-xs text-foreground">
      <Terminal className="mt-0.5 size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
      <span>
        {names}
        {more > 0 ? <> and <span className="tabular-nums">{more}</span> more</> : null}
        {' can run shell commands in these folders as you. A folder’s access setting guides agents but does not stop a command.'}
      </span>
    </p>
  );
}
