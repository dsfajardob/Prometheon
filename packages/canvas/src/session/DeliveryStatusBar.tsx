import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeliveryWaitInfo, FolderDeliveryStatus, LinkedFolder, Session } from '@prometheon/contracts';
import { createSpec002ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import { Button, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { linkedFolderToInput } from '../workspace/shared';
import { folderHasGit } from '../workspace/TargetBranchPicker';
import { formatDeliveryNotice } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The first paths by name, then how many more. */
function namePaths(files: readonly string[]): string {
  const shown = files.slice(0, 3).join(', ');
  return files.length > 3 ? tr('deliveryBar.andMore', { shown, n: files.length - 3 }) : shown;
}

/** Why the folder's Done cards or steps' changes wait, in plain words. */
export function describeDeliveryWait(wait: DeliveryWaitInfo): string {
  switch (wait.wait) {
    case 'conflict': return tr(wait.files.length === 1 ? 'deliveryBar.conflict.one' : 'deliveryBar.conflict.other', { n: wait.files.length });
    // Files in the way are uncommitted changes or untracked or ignored files: named, the reason is in the details.
    case 'refused': return wait.files.length > 0 ? tr('deliveryBar.inTheWay', { files: namePaths(wait.files) }) : wait.reason;
    case 'due': return tr('deliveryBar.due');
    // No flow has an Integration step yet: the daemon delivers these when the round ends.
    case 'round_integration': return tr('deliveryBar.roundEnd');
    case 'final_turn': return tr('deliveryBar.finalTurn');
    case 'you': return tr('deliveryBar.you');
    case 'review': return tr('deliveryBar.review');
    default: return wait satisfies never;
  }
}

export interface DeliveryStatusBarProps {
  readonly session: Session;
  /** The project's linked folders, for their labels. */
  readonly folders: readonly LinkedFolder[];
  readonly client?: Spec003ApiClient | undefined;
  /** Saves a folder's check command when the person takes the one its README offers. */
  readonly folderClient?: Spec002ApiClient | undefined;
}

/**
 * While a delivery waits, is held or failed: one calm line per delivered folder of the session,
 * delivered and waiting Done cards with the reason, opening on click to the files in the way and
 * Try again or Bring target into session. Read on open and again on the session's delivery events;
 * never polled.
 */
export function DeliveryStatusBar(props: DeliveryStatusBarProps): ReactElement | null {
  const { session, folders, client, folderClient } = props;
  useI18n();
  const delivery = useSessionStore((s) => s.deliveries[session.id]);
  const [openFolder, setOpenFolder] = useState<string | null>(null);
  // The folder whose offered check command is being saved, and why the last save failed.
  const [saving, setSaving] = useState<string | null>(null);
  const [offerError, setOfferError] = useState<string | null>(null);
  // Only a project with a writable Git folder has anything to deliver: no read for the others.
  const deliverable = folders.some((f) => f.access === 'ReadWrite' && folderHasGit(f));

  useEffect(() => {
    if (!deliverable) return undefined;
    void useSessionStore.getState().loadDeliveryStatus(session.id, client);
    return useSessionStore.getState().watchSession(session.id);
  }, [session.id, client, deliverable]);
  // A folder's check command set or cleared elsewhere (its settings, say) changes what is offered:
  // read the bar again then, not only on the session's delivery events.
  const checks = folders.map((f) => `${f.id}=${f.check_command ?? ''}`).join('\n');
  const readChecks = useRef(checks);
  useEffect(() => {
    if (checks === readChecks.current) return;
    readChecks.current = checks;
    if (deliverable) void useSessionStore.getState().loadDeliveryStatus(session.id, client);
  }, [checks, deliverable, session.id, client]);

  const statuses = delivery?.folders ?? [];
  // Drawn only while work waits or is held, a read or an action failed, or an action has news: what
  // was delivered stays in the header's Delivery menu.
  const waits = statuses.some((s) => s.undelivered.length + (s.undelivered_change_sets?.length ?? 0) > 0 || (s.unverified_by_integration && session.delivery_policy === 'AfterEachCard'));
  // A folder with no check command whose README names its tests: offered, never run before it is
  // taken, and gone as soon as the folder has a check command of its own.
  const hasCheck = (id: string): boolean => (folders.find((f) => f.id === id)?.check_command ?? '').trim().length > 0;
  const offers = statuses.filter((s) => (s.check_offer ?? null) !== null && !hasCheck(s.folder_id));
  if (delivery === undefined || (!waits && offers.length === 0 && delivery.error === null && delivery.notice === null)) return null;
  const busy = delivery.busy;
  const labelOf = (id: string): string => folders.find((f) => f.id === id)?.label ?? id;
  const codesOf = (ids: readonly string[]): string =>
    ids.map((id) => session.cards.find((c) => c.id === id)?.code ?? id).join(', ');
  // A step without a card waits as a change set, named by its count beside the cards' codes.
  const waitingOf = (status: FolderDeliveryStatus): string => {
    const changes = status.undelivered_change_sets?.length ?? 0;
    const cards = status.undelivered.length > 0 ? [codesOf(status.undelivered)] : [];
    const steps = changes > 0 ? [tr(changes === 1 ? 'deliveryBar.stepChanges.one' : 'deliveryBar.stepChanges.other', { n: changes })] : [];
    return [...cards, ...steps].join(tr('deliveryBar.and'));
  };

  const line = (status: FolderDeliveryStatus): ReactElement => {
    const id = status.folder_id;
    const waiting = status.undelivered.length + (status.undelivered_change_sets?.length ?? 0);
    const wait = waiting > 0 ? (status.waiting ?? null) : null;
    const blocked = wait !== null && (wait.wait === 'conflict' || wait.wait === 'refused');
    const files = wait !== null && blocked ? wait.files : [];
    const open = openFolder === id;
    return (
      <div key={id}>
        <button
          {...part('row')}
          type="button"
          data-testid={`delivery-folder-${id}`}
          aria-expanded={open}
          onClick={() => { setOpenFolder(open ? null : id); }}
          className="flex w-full min-w-0 items-center gap-2 rounded-sm px-1 py-0.5 text-left text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        >
          <Icon name="git-branch" className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="shrink-0 font-medium text-foreground">{labelOf(id)}</span>
          <span className="shrink-0 tabular-nums">{tr('deliveryBar.delivered', { n: status.delivered.length + (status.delivered_change_sets?.length ?? 0) })}</span>
          {waiting > 0 ? (
            <span className={`min-w-0 truncate ${blocked ? 'text-status-warning' : ''}`}>
              <span className="tabular-nums">{tr('deliveryBar.waiting', { n: waiting })}</span>
              {wait !== null ? `: ${describeDeliveryWait(wait)}` : ''}
            </span>
          ) : null}
          {status.unverified_by_integration && session.delivery_policy === 'AfterEachCard' ? (
            <span data-testid={`delivery-integration-warning-${id}`} className="min-w-0 truncate">
              {tr('deliveryBar.unverified')}
            </span>
          ) : null}
          <Icon name="chevron-down" className={`ml-auto size-3 shrink-0 opacity-70 transition-transform ${open ? 'rotate-180' : ''}`} aria-hidden="true" />
        </button>
        {open ? (
          <div data-testid={`delivery-folder-details-${id}`} className="ml-6 flex flex-col gap-1 py-1 text-muted-foreground">
            {waiting > 0 ? <p>{tr('deliveryBar.waitingFor', { what: waitingOf(status) })}</p> : <p>{tr('deliveryBar.allDelivered')}</p>}
            {wait !== null && wait.wait === 'refused' && files.length > 0 ? <p data-testid={`delivery-refused-reason-${id}`}>{wait.reason}</p> : null}
            {files.length > 0 ? (
              <ul className="font-mono text-2xs">
                {files.map((f) => <li key={f} className="truncate">{f}</li>)}
              </ul>
            ) : null}
            {blocked ? (
              <div className="flex items-center gap-1.5">
                <Button type="button" variant="secondary" size="xs" testId={`delivery-try-again-${id}`} disabled={busy} onClick={() => { void useSessionStore.getState().deliverSession(session.id, client); }}>
                  {tr('insideRun.tryAgain')}
                </Button>
                {wait.wait === 'conflict' ? (
                  <Button type="button" variant="ghost" size="xs" testId={`delivery-bring-target-${id}`} disabled={busy} onClick={() => { void useSessionStore.getState().bringTargetIn(session.id, id, client); }}>
                    {tr('deliveryBar.bringTarget')}
                  </Button>
                ) : null}
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  // The person's click is the approval: the command becomes the folder's check through the folder's
  // own route, and the next re-tests use it (cards already landed are not re-tested).
  const takeOffer = async (folder: LinkedFolder, command: string): Promise<void> => {
    const projectId = session.project_id;
    if (projectId == null) return;
    setSaving(folder.id);
    setOfferError(null);
    const saver = folderClient ?? createSpec002ApiClient(resolveApiBaseUrl());
    const saved = await useProjectStore.getState().updateLinkedFolder(saver, projectId, folder.id, { ...linkedFolderToInput(folder), check_command: command });
    setSaving(null);
    if (saved === null) {
      setOfferError(tr('deliveryBar.checkOfferFailed', { why: useProjectStore.getState().errorMessage ?? '' }));
      return;
    }
    void useSessionStore.getState().loadDeliveryStatus(session.id, client);
  };
  const offerLine = (status: FolderDeliveryStatus): ReactElement | null => {
    const command = status.check_offer ?? null;
    if (command === null) return null;
    const id = status.folder_id;
    const folder = folders.find((f) => f.id === id);
    // The command is shown whole, on its own and wrapped, never cut: what the person reads is all
    // that the click makes the folder's check.
    return (
      <div key={`offer-${id}`} data-testid={`delivery-check-offer-${id}`} className="flex min-w-0 flex-col gap-1 px-1 text-muted-foreground">
        <p className="flex min-w-0 items-center gap-2">
          <Icon name="flask-conical" className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 flex-1">{tr('deliveryBar.checkOffer')}</span>
          <Button type="button" variant="secondary" size="xs" testId={`delivery-check-offer-use-${id}`} disabled={folder === undefined || saving !== null} onClick={() => { if (folder !== undefined) void takeOffer(folder, command); }}>
            {tr('deliveryBar.checkOfferUse')}
          </Button>
        </p>
        <code {...part('code')} data-testid={`delivery-check-offer-command-${id}`} className="ml-5.5 block whitespace-pre-wrap break-all rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground">{command}</code>
      </div>
    );
  };

  return (
    <section data-testid="delivery-status-bar" aria-label={tr('deliveryBar.label')} className="flex shrink-0 flex-col gap-0.5 px-4 pb-1 text-xs">
      {/* Drawn for an offer alone, the bar holds only its line. */}
      {waits || delivery.error !== null || delivery.notice !== null ? statuses.map(line) : null}
      {offers.map(offerLine)}
      {offerError !== null ? <p role="alert" data-testid="delivery-check-offer-error" className="px-1 text-status-error">{offerError}</p> : null}
      {delivery.error !== null ? (
        <p data-testid="delivery-status-error" className="flex items-center gap-2 px-1 text-status-error">
          <span className="min-w-0 truncate">{delivery.error}</span>
          <Button type="button" variant="ghost" size="xs" testId="delivery-status-retry" disabled={busy} onClick={() => { void useSessionStore.getState().loadDeliveryStatus(session.id, client); }}>
            {tr('ui.common.retry')}
          </Button>
        </p>
      ) : null}
      {delivery.notice !== null ? (
        <p data-testid="delivery-status-notice" className="px-1 text-muted-foreground">{formatDeliveryNotice(delivery.notice)}</p>
      ) : null}
    </section>
  );
}
