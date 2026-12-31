import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { ChosenBranch, Project, Session } from '@prometheon/contracts';
import { createRetentionApiClient, createSpec002ApiClient, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { RetentionApiClient } from '@prometheon/domain';
import { getLocale, toast, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { DeleteImpactDialog, DeleteRefusal } from '../settings/DeleteImpactDialog';

/** The run the daemon names when it refuses to remove a project that still has one going; `null` for any other refusal. */
export function activeRunOf(message: string): string | null {
  return /\bactive run \('([^'\s]+)'\)/.exec(message)?.[1] ?? null;
}

/**
 * A removal refused because a run is still going, in plain words: the session running it by name
 * with "Open the session" when the app knows it, the daemon's own words (with the run's id) only
 * under Details. Any other refusal is said as the daemon said it.
 */
export function removalRefusal(message: string, sessions: readonly Pick<Session, 'id' | 'title' | 'linked_run_id'>[], openSession: (sessionId: string) => void): Error {
  const runId = activeRunOf(message);
  if (runId === null) return new Error(message);
  const say = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
  const session = sessions.find((s) => s.linked_run_id === runId);
  if (session === undefined) return new DeleteRefusal(say('project.removeBlocked.run'), say('project.removeBlocked.runNext'), null, message);
  const name = session.title.trim();
  return new DeleteRefusal(
    name.length > 0 ? say('project.removeBlocked.session', { session: name }) : say('project.removeBlocked.run'), say('project.removeBlocked.sessionNext'),
    { label: say('project.removeBlocked.open'), run: (): void => { openSession(session.id); } }, message,
  );
}

export interface ProjectRemoveDialogProps {
  /** The project asked about; closed while `null`. */
  readonly project: Pick<Project, 'id' | 'name' | 'root_path'> | null;
  /** Reads the preview and puts a removed project back; the daemon's own when left out. */
  readonly retention?: RetentionApiClient | null | undefined;
  /** Cancel, or the removal went through. */
  readonly onClose: () => void;
  /** Removes it with the undelivered branches ticked; `false` when refused (the reason is in the project store). */
  readonly onRemove: (branches: readonly ChosenBranch[]) => Promise<boolean | void>;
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
          throw removalRefusal(reason, useSessionStore.getState().sessions, (id): void => { useNavigationStore.getState().openSession(id); });
        }
        onClose();
        offerUndo(project);
      }}
    />
  );
}
