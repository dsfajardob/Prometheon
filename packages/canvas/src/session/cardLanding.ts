import type { FolderDeliveryStatus, FolderLastDelivery, Session, SessionCard, SessionId } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatBoardColumnLabel, isSessionEnded } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A commit as people read it: its first seven characters. */
export function shortSha(sha: string): string {
  return sha.trim().slice(0, 7);
}

/**
 * Where a Done card's work stands against its target branch: `on` once a delivery brought it,
 * `waits` while it lands later (the round's Integration, the last step, you), `held` while a
 * conflict or a refused delivery keeps it off, `nothing` when it changed nothing to land.
 */
export interface CardLanding {
  readonly state: 'on' | 'waits' | 'held' | 'nothing';
  /** The phrase after the column, as "Done · lands on main after Integration" reads it. */
  readonly text: string;
}

/** The branch the session's work in `folderId` goes to, as its binding recorded it at launch. */
function targetOf(session: Session, folderId: string): string | null {
  const bindings = session.folder_bindings ?? [];
  const named = (b: { readonly target_branch?: string | null }): boolean => (b.target_branch ?? '').trim().length > 0;
  const binding = bindings.find((b) => b.folder_id === folderId && named(b)) ?? bindings.find(named);
  return binding?.target_branch?.trim() ?? null;
}

/**
 * The delivery status of the card's folder: one where it still waits or is held (a card merged in
 * two folders shows what is not landed yet), else one that delivered it, else the one it names,
 * else the only one.
 */
function folderOf(card: SessionCard, folders: readonly FolderDeliveryStatus[]): FolderDeliveryStatus | undefined {
  return folders.find((f) => f.undelivered.includes(card.id))
    ?? folders.find((f) => f.delivered.includes(card.id))
    ?? folders.find((f) => f.folder_id === card.folder_id)
    ?? (folders.length === 1 ? folders[0] : undefined);
}

/** The card's re-test on the combined code, as its Board line reads it (nothing once it passed). */
export interface CardRetestLine {
  readonly state: 'running' | 'failed';
  readonly text: string;
}

/**
 * The Board line of a card being re-tested with what landed while it was built, or whose re-test
 * failed (until its next run starts); `null` when there is none.
 */
export function cardRetestLine(card: SessionCard): CardRetestLine | null {
  const retest = card.retest ?? null;
  if (retest === null) return null;
  const cards = retest.with_cards.length > 0 ? retest.with_cards.join(', ') : tr('retest.latestChanges');
  if (retest.state === 'Running') return { state: 'running', text: tr('retest.running', { cards }) };
  const why = retest.summary ?? tr('retest.failedTogether', { cards });
  return { state: 'failed', text: tr('retest.failed', { why }) };
}

/** Whether a merge of the card recorded a head in some folder: it has work of its own to land. */
function mergedSomewhere(card: SessionCard): boolean {
  return (card.folder_commits ?? []).some((c) => c.merged_head_sha != null);
}

/**
 * Where the Done `card` stands against its target branch, from the delivery status the daemon
 * read (`null` until it is read, for a card that is not Done or was taken back, and for a session
 * inside another: its step delivers it).
 */
export function cardLanding(session: Session, card: SessionCard, folders: readonly FolderDeliveryStatus[] | null | undefined): CardLanding | null {
  if (card.column !== 'Done' || card.taken_back_delivery_id != null || session.child_of != null || folders == null) return null;
  const status = folderOf(card, folders);
  if (status === undefined) return null;
  if (status.delivered.includes(card.id)) {
    const last = status.last_delivery ?? null;
    const branch = last?.target_branch ?? targetOf(session, status.folder_id) ?? tr('landing.target');
    // The commit its own landing left; the folder's latest when the daemon did not name it.
    const head = status.card_heads?.find((h) => h.card_id === card.id)?.delivered_head ?? last?.delivered_head ?? null;
    return { state: 'on', text: head === null ? tr('landing.on', { branch }) : tr('landing.delivered', { branch, sha: shortSha(head) }) };
  }
  const branch = targetOf(session, status.folder_id) ?? tr('landing.target');
  if (!status.undelivered.includes(card.id)) {
    // Done with no change of its own (no merge recorded a head): nothing lands for it. One that
    // has work the status does not list yet (read before the card merged) says nothing until it does.
    return mergedSomewhere(card) ? null : { state: 'nothing', text: tr('landing.nothing') };
  }
  const wait = status.waiting ?? null;
  const held = wait !== null && (wait.wait === 'conflict' || wait.wait === 'refused');
  // An ended session lands nothing on its own any more: only a delivery asked for does.
  if (isSessionEnded(session.status) && !held) return { state: 'waits', text: tr('landing.whenYouDeliver', { branch }) };
  if (wait === null) return { state: 'waits', text: tr('landing.notYet', { branch }) };
  switch (wait.wait) {
    case 'round_integration': return { state: 'waits', text: tr('landing.afterIntegration', { branch }) };
    case 'due': return { state: 'waits', text: tr('landing.due', { branch }) };
    case 'final_turn': return { state: 'waits', text: tr('landing.afterLastStep', { branch }) };
    case 'you': return { state: 'waits', text: tr('landing.whenYouDeliver', { branch }) };
    case 'review': return { state: 'waits', text: tr('landing.afterReview', { branch }) };
    case 'conflict': return { state: 'held', text: tr('landing.conflict', { branch }) };
    case 'refused': return { state: 'held', text: tr('landing.refused', { branch }) };
    default: return wait satisfies never;
  }
}

/** The card's status in words: its column, then where its work stands when it is Done. */
export function cardStatusWords(session: Session, card: SessionCard, folders: readonly FolderDeliveryStatus[] | null | undefined): string {
  const column = formatBoardColumnLabel(card.column);
  const landing = cardLanding(session, card, folders);
  return landing === null ? column : tr('landing.line', { column, landing: landing.text });
}

/** The session's delivery status per folder, as the store last read it; null until read. */
export function useDeliveryFolders(sessionId: SessionId): readonly FolderDeliveryStatus[] | null {
  return useSessionStore((s) => s.deliveries[sessionId]?.folders ?? null);
}

/**
 * The header's delivery words: "Delivered to main · 8c22819" once a delivery not taken back went
 * to one folder's target, "Delivered to 2 folders" for more; null before any.
 */
export function deliveredToWords(folders: readonly FolderDeliveryStatus[] | null | undefined): string | null {
  const last: FolderLastDelivery[] = (folders ?? []).flatMap((f) => (f.last_delivery == null ? [] : [f.last_delivery]));
  const [only] = last;
  if (only === undefined) return null;
  if (last.length > 1) return tr('session.deliveredToFolders', { count: last.length });
  return tr('session.deliveredTo', { branch: only.target_branch, sha: shortSha(only.delivered_head) });
}
