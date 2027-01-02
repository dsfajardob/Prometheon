import { Fragment, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { Session, SessionId, SessionTreeResponse, SessionTreeRow, SessionViewTab } from '@prometheon/contracts';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { getLocale, part, translate } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { formatSessionStop } from './sessionFormatters';

const tr = (key: MessageKey): string => translate(getLocale(), key);

/**
 * The tree `sessionId` belongs to (`GET /api/sessions/{id}/tree`), read when `enabled` and again
 * when `refreshKey` changes; the last answer stays shown while the next one is read.
 */
export function useSessionTree(
  client: Spec003ApiClient | null | undefined,
  sessionId: SessionId,
  enabled: boolean,
  refreshKey: number = 0,
): SessionTreeResponse | null {
  const [read, setRead] = useState<{ readonly sessionId: SessionId; readonly refreshKey: number; readonly tree: SessionTreeResponse } | null>(null);
  useEffect(() => {
    if (!enabled || client == null) return undefined;
    let live = true;
    client.getSessionTree(sessionId).then((tree) => { if (live) setRead({ sessionId, refreshKey, tree }); }, () => undefined);
    return (): void => { live = false; };
  }, [client, sessionId, enabled, refreshKey]);
  return read?.sessionId === sessionId ? read.tree : null;
}

/** The sessions below `sessionId` in a tree, each once, in the tree's order (every child after its parent). */
export function rowsInside(rows: readonly SessionTreeRow[], sessionId: SessionId): SessionTreeRow[] {
  const below = new Set<string>([sessionId]);
  return rows.filter((row) => {
    if (row.parent_session_id == null || !below.has(row.parent_session_id) || below.has(row.session_id)) return false;
    below.add(row.session_id);
    return true;
  });
}

/** Keeps `session` in the session list, so the workspace can open it. */
export function rememberSession(session: Session): void {
  const known = useSessionStore.getState().sessions;
  useSessionStore.getState().setSessions([...known.filter((s) => s.id !== session.id), session]);
}

/** Opens a session of the tree, reading it first when the session list does not hold it. */
export function openTreeSession(client: Spec003ApiClient | null | undefined, sessionId: SessionId, tab?: SessionViewTab): void {
  const open = (): void => { useNavigationStore.getState().openSession(sessionId, tab); };
  if (client == null || useSessionStore.getState().sessions.some((s) => s.id === sessionId)) {
    open();
    return;
  }
  client.getSession(sessionId).then((found) => { rememberSession(found); open(); }, () => undefined);
}

/** How a flow step's session inside stands, in the step's words, and what the person can do. */
export interface ChildSessionState {
  readonly text: string;
  readonly tone: string;
  readonly action: 'open' | 'failed' | null;
}

export function childSessionState(row: SessionTreeRow, child: Session | undefined): ChildSessionState {
  const waits: ChildSessionState = { text: tr('childState.waits'), tone: 'text-status-warning', action: 'open' };
  if (row.waiting_count > 0) return waits;
  switch (row.status) {
    case 'Running':
    case 'Pausing':
    case 'BetweenRounds':
      return { text: tr('childState.running'), tone: 'text-status-running', action: null };
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return waits;
    case 'Paused':
      return { text: tr('childState.paused'), tone: 'text-muted-foreground', action: null };
    case 'Stopped':
    case 'StoppedAtLimit': {
      const stop = child === undefined ? null : formatSessionStop(child);
      const fallback = tr(row.status === 'StoppedAtLimit' ? 'childState.stoppedAtLimit' : 'childState.stopped');
      return { text: stop ?? fallback, tone: 'text-status-warning', action: null };
    }
    case 'Failed':
    case 'Cancelled':
      return { text: tr('status.failed'), tone: 'text-status-error', action: 'failed' };
    case 'Completed':
      return { text: tr('childState.finished'), tone: 'text-status-success', action: null };
    default:
      return row.status satisfies never;
  }
}

/** `Top › Parent › Child` above a session a flow step started; nothing for a top session. */
export function SessionTreeBreadcrumb(props: {
  readonly session: Session;
  readonly client: Spec003ApiClient | null | undefined;
}): ReactElement | null {
  const { session, client } = props;
  const path = session.child_of?.session_path ?? null;
  const tree = useSessionTree(client, session.id, path !== null);
  if (path === null) return null;
  const titleOf = (id: SessionId): string => tree?.rows.find((row) => row.session_id === id)?.title ?? id;
  return (
    <nav aria-label="Sessions above this one" data-testid="session-tree-breadcrumb" className="flex min-w-0 items-center gap-1 px-4 pt-2 text-xs text-muted-foreground">
      {path.map((id) => (
        <Fragment key={id}>
          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'xs' })}
            data-testid={`session-tree-crumb-${id}`}
            onClick={() => { openTreeSession(client, id); }}
            className="max-w-56 cursor-pointer truncate rounded-sm px-1 py-0.5 transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            {titleOf(id)}
          </button>
          <span aria-hidden="true">›</span>
        </Fragment>
      ))}
      <span aria-current="page" className="truncate px-1 text-foreground">{session.title}</span>
    </nav>
  );
}
