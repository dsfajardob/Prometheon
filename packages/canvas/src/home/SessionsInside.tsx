import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { Session, SessionId } from '@prometheon/contracts';
import { useAttentionStore } from '@prometheon/domain';
import { Icon, part, useI18n } from '@prometheon/ui';
import { formatSessionStatusDotClass } from '../session/sessionFormatters';

/** The sessions inside one top session, every child right after its parent, and how many of them wait. */
export interface SessionsInsideOf {
  readonly rows: readonly Session[];
  readonly waiting: number;
}

/** A session no flow step started: lists show these, with their sessions inside under them. */
export function isTopSession(session: Session): boolean {
  return session.child_of == null;
}

/**
 * The sessions inside each top session of `sessions`, oldest first and every child right after
 * its parent. A session inside waits when its status says so or "Needs you" holds an item of it.
 */
export function collectSessionsInside(
  sessions: readonly Session[],
  waitingIds: ReadonlySet<string>,
): ReadonlyMap<SessionId, SessionsInsideOf> {
  const byParent = new Map<string, Session[]>();
  for (const session of [...sessions].sort((a, b) => a.created_at_utc_ms - b.created_at_utc_ms)) {
    const parent = session.child_of?.parent_session_id;
    if (parent != null) byParent.set(parent, [...(byParent.get(parent) ?? []), session]);
  }
  const result = new Map<SessionId, SessionsInsideOf>();
  for (const top of sessions) {
    if (!isTopSession(top)) continue;
    const rows: Session[] = [];
    const seen = new Set<string>([top.id]);
    const visit = (id: string): void => {
      for (const child of byParent.get(id) ?? []) {
        if (seen.has(child.id)) continue;
        seen.add(child.id);
        rows.push(child);
        visit(child.id);
      }
    };
    visit(top.id);
    const waiting = rows.filter((s) => s.status === 'NeedsYou' || s.status === 'BlockedNeedsYou' || waitingIds.has(s.id)).length;
    if (rows.length > 0) result.set(top.id, { rows, waiting });
  }
  return result;
}

/** `collectSessionsInside` over the list, with what "Needs you" holds now. */
export function useSessionsInside(sessions: readonly Session[]): ReadonlyMap<SessionId, SessionsInsideOf> {
  const items = useAttentionStore((state) => state.items);
  return useMemo(() => collectSessionsInside(sessions, new Set(items.map((item) => item.session_id))), [sessions, items]);
}

/** The top sessions whose sessions inside are shown, and the press that shows or hides them. */
export function useOpenTrees(): readonly [ReadonlySet<SessionId>, (id: SessionId) => void] {
  const [open, setOpen] = useState<ReadonlySet<SessionId>>(new Set());
  const toggle = (id: SessionId): void => {
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  };
  return [open, toggle];
}

/** A top session followed by its sessions inside when they are shown. */
export function withRowsInside(
  tops: readonly Session[],
  inside: ReadonlyMap<SessionId, SessionsInsideOf>,
  open: ReadonlySet<SessionId>,
): Session[] {
  return tops.flatMap((top) => [top, ...(open.has(top.id) ? (inside.get(top.id)?.rows ?? []) : [])]);
}

/** The left inset of a row, by how deep inside its top session it is. */
export function insideIndent(session: Session): string {
  const depth = session.child_of?.depth ?? 0;
  if (depth === 0) return 'pl-4';
  return depth === 1 ? 'pl-10' : depth === 2 ? 'pl-16' : 'pl-22';
}

/** "N inside · N waiting" after a top session: plain text, or a disclosure of the rows inside when `onToggle` is given. */
export function SessionsInsideCount(props: {
  readonly inside: SessionsInsideOf | undefined;
  readonly testId: string;
  readonly open?: boolean | undefined;
  readonly onToggle?: (() => void) | undefined;
}): ReactElement | null {
  const { inside, testId, open = false, onToggle } = props;
  const { t } = useI18n();
  if (inside === undefined) return null;
  const count = t('home.inside.count', { count: inside.rows.length });
  const waiting = inside.waiting > 0 ? <span className="text-status-warning">{` · ${t('home.inside.waiting', { count: inside.waiting })}`}</span> : null;
  if (onToggle === undefined) {
    return <span data-testid={testId} className="shrink-0 text-xs tabular-nums text-muted-foreground">{count}{waiting}</span>;
  }
  return (
    <button
      {...part('button', { variant: 'ghost', size: 'xs' })}
      type="button"
      data-testid={testId}
      aria-expanded={open}
      onClick={onToggle}
      className="inline-flex shrink-0 cursor-pointer items-center gap-0.5 rounded-sm text-2xs tabular-nums text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
    >
      <Icon name="chevron-right" aria-hidden="true" className={`size-3 transition-transform ${open ? 'rotate-90' : ''}`} />
      <span>{count}</span>
      {waiting}
    </button>
  );
}

/**
 * One segment per flow step of a top session on its Continue strip: a light for each session the
 * step started (its own, not theirs inside) and how many of them are done.
 */
export function FlowStepSegments(props: { readonly top: Session; readonly inside: SessionsInsideOf | undefined }): ReactElement | null {
  const { top, inside } = props;
  const steps = (top.launch_snapshot?.flow.subflow_nodes ?? []).filter((step) => step.enabled !== false);
  const { t } = useI18n();
  if (steps.length === 0) return null;
  return (
    <div role="group" aria-label={t('home.inside.runs', { title: top.title })} className="hidden shrink-0 items-center gap-1 sm:flex">
      {steps.map((step) => {
        const runs = (inside?.rows ?? []).filter((s) => s.child_of?.parent_session_id === top.id && s.child_of.parent_node_id === step.node_id);
        const done = runs.filter((s) => s.status === 'Completed').length;
        const label = step.label.trim().length > 0 ? step.label.trim() : step.node_id;
        const words = runs.length === 0 ? t('home.inside.notStarted', { label }) : t('home.inside.done', { label, done, total: runs.length });
        return (
          <span
            {...part('pill')}
            key={step.node_id}
            role="img"
            data-testid={`home-continue-flow-${top.id}-${step.node_id}`}
            aria-label={words}
            title={words}
            className="inline-flex h-4 items-center gap-0.5 rounded-full bg-muted px-1.5 text-3xs tabular-nums text-muted-foreground"
          >
            {runs.length === 0 ? <span aria-hidden="true" className="size-1.5 rounded-full ring-1 ring-inset ring-border-strong" /> : null}
            {runs.slice(0, 4).map((s) => (
              <span key={s.id} aria-hidden="true" data-status={s.status} className={`size-1.5 rounded-full ${formatSessionStatusDotClass(s.status)}`} />
            ))}
            {runs.length > 0 ? <span className="ml-0.5">{`${String(done)}/${String(runs.length)}`}</span> : null}
          </span>
        );
      })}
    </div>
  );
}
