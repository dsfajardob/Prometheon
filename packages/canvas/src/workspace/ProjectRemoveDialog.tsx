import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { ChosenBranch, Project, Session, WatchActiveResponse } from '@prometheon/contracts';
import { createRetentionApiClient, createSpec002ApiClient, createSpec003ApiClient, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { RetentionApiClient } from '@prometheon/domain';
import { getLocale, toast, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { DeleteImpactDialog, DeleteRefusal } from '../settings/DeleteImpactDialog';

/** The run the daemon names when it refuses to remove a project that still has one going; `null` for any other refusal. */
export function activeRunOf(message: string): string | null {
  return /\bactive run \('([^'\s]+)'\)/.exec(message)?.[1] ?? null;
}

/** A session the app can name: its id and its title. */
export type NamedSession = Pick<Session, 'id' | 'title'>;

/**
 * A removal refused because a run is still going, in plain words: the session running it by name
 * with "Open the session" when the app knows which one, the sessions at work in the project when
 * several are, the daemon's own words (with the run's id) only under Details. Any other refusal
 * is said as the daemon said it. Pure.
 */
export function removalRefusal(message: string, running: readonly NamedSession[], openSession: (sessionId: string) => void): Error {
  if (activeRunOf(message) === null) return new Error(message);
  const say = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
  const named = running.filter((s) => s.title.trim().length > 0);
  const only = running.length === 1 ? running[0] : undefined;
  if (only !== undefined) {
    return new DeleteRefusal(
      named.length === 1 ? say('project.removeBlocked.session', { session: only.title.trim() }) : say('project.removeBlocked.run'),
      say('project.removeBlocked.sessionNext'),
      { label: say('project.removeBlocked.open'), run: (): void => { openSession(only.id); } }, message,
    );
  }
  if (named.length >= 2) {
    const shown = named.slice(0, 3).map((s) => `'${s.title.trim()}'`).join(', ');
    const sessions = named.length > 3 ? say('project.removeBlocked.andMore', { shown, n: named.length - 3 }) : shown;
    return new DeleteRefusal(say('project.removeBlocked.sessions', { n: named.length, sessions }), say('project.removeBlocked.sessionsNext'), null, message);
  }
  return new DeleteRefusal(say('project.removeBlocked.run'), say('project.removeBlocked.runNext'), null, message);
}

/**
 * The sessions running the run a removal was refused for: the one linked to it, else those with
 * an agent at work in this project now (`GET /api/watch/active`); none when the app cannot tell.
 */
async function sessionsRunning(runId: string, project: Pick<Project, 'id' | 'name'>, readAtWork: AtWorkReader | null): Promise<readonly NamedSession[]> {
  const known = useSessionStore.getState().sessions;
  const linked = known.find((s) => s.linked_run_id === runId);
  if (linked !== undefined) return [linked];
  if (readAtWork === null) return [];
  try {
    const active = await readAtWork();
    const inProject = active.invocations.filter((inv) => {
      const session = known.find((s) => s.id === inv.session_id);
      return session === undefined ? inv.project_name === project.name : session.project_id === project.id;
    });
    return [...new Map(inProject.map((inv): [string, NamedSession] => [inv.session_id, { id: inv.session_id, title: inv.session_title }])).values()];
  } catch {
    return [];
  }
}

/** Reads the agents at work now across the workspaces (`GET /api/watch/active`). */
export type AtWorkReader = () => Promise<WatchActiveResponse>;

export interface ProjectRemoveDialogProps {
  /** The project asked about; closed while `null`. */
  readonly project: Pick<Project, 'id' | 'name' | 'root_path'> | null;
  /** Reads the preview and puts a removed project back; the daemon's own when left out. */
  readonly retention?: RetentionApiClient | null | undefined;
  /** Cancel, or the removal went through. */
  readonly onClose: () => void;
  /** Removes it with the undelivered branches ticked; `false` when refused (the reason is in the project store). */
  readonly onRemove: (branches: readonly ChosenBranch[]) => Promise<boolean | void>;
  /** Names the sessions at work when a removal is refused for a run going (the daemon's list when left out). */
  readonly readAtWork?: AtWorkReader | null | undefined;
  /** After Undo put it back: reads the project list again (the daemon's list when left out). */
  readonly onRestored?: (() => Promise<unknown>) | undefined;
}

/**
 * The one way a project leaves Prometheon, from every menu that offers it: a centered
 * confirmation that says what goes and what stays, keeps a refusal inside itself in plain words
 * (the daemon's under Details), and once done offers Undo (the project waits in Recently Deleted).
 */
export function ProjectRemoveDialog(props: ProjectRemoveDialogProps): ReactElement {
  const { project, onClose, onRemove, onRestored } = props;
  const retention = useMemo<RetentionApiClient | null>(
    () => (props.retention === undefined ? createRetentionApiClient(resolveApiBaseUrl()) : props.retention),
    [props.retention],
  );
  const readAtWork = useMemo<AtWorkReader | null>(
    () => {
      if (props.readAtWork !== undefined) return props.readAtWork;
      const client = createSpec003ApiClient(resolveApiBaseUrl());
      return client.getWatchActive?.bind(client) ?? null;
    },
    [props.readAtWork],
  );

  const offerUndo = (removed: Pick<Project, 'id' | 'name'>): void => {
    const say = (key: MessageKey): string => translate(getLocale(), key, { name: removed.name });
    const restore = async (): Promise<void> => {
      if (retention === null) return;
      try {
        await retention.restore('project', removed.id);
        await (onRestored ?? ((): Promise<unknown> => useProjectStore.getState().loadProjects(createSpec002ApiClient(resolveApiBaseUrl()))))();
        toast.success(say('project.restoredToast'));
      } catch (err: unknown) {
        toast.error(say('project.restoreFailed'), { description: err instanceof Error ? err.message : String(err) });
      }
    };
    toast.success(say('project.removedToast'), {
      description: say('project.removedToastHint'),
      durationMs: 10_000,
      ...(retention === null ? {} : { action: { label: say('project.undoRemove'), onClick: (): void => { void restore(); } } }),
    });
  };

  return (
    <DeleteImpactDialog
      target={project === null ? null : { kind: 'project', id: project.id, name: project.name, folder: project.root_path }}
      client={retention}
      onCancel={onClose}
      onConfirm={async (branches): Promise<void> => {
        if (project === null) return;
        const removed = await onRemove(branches.map(({ folder, branch }) => ({ folder, branch })));
        if (removed === false) {
          // Shown in the dialog, next to the action, not in a banner far above it.
          const store = useProjectStore.getState();
          const reason = store.errorMessage ?? translate(getLocale(), 'project.deleteFailed');
          store.clearErrors();
          const runId = activeRunOf(reason);
          const running = runId === null ? [] : await sessionsRunning(runId, project, readAtWork);
          throw removalRefusal(reason, running, (id): void => { useNavigationStore.getState().openSession(id); });
        }
        onClose();
        offerUndo(project);
      }}
    />
  );
}
