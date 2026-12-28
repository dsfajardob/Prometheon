import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { FolderIdentity, GitIdentitySource, IdentityOverview, LinkedFolder, ProjectId, SessionId } from '@prometheon/contracts';
import {
  describeIdentitySource, differingFolders, folderIdentityState, formatGitIdentity, identityState, useSessionStore,
} from '@prometheon/domain';
import type { GitDeliveryApiClient, GitIdentityBlocker } from '@prometheon/domain';
import { Badge, Button, Icon, Popover, PopoverContent, PopoverTrigger, Tooltip, TooltipContent, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/** Commands shown as selectable text with a Copy button; the app never runs them. */
export function CopyCommands(props: { readonly commands: readonly string[]; readonly testId: string }): ReactElement {
  const { t } = useI18n();
  return (
    <ul data-testid={props.testId} className="space-y-1">
      {props.commands.map((cmd) => (
        <li key={cmd} className="flex items-center gap-1.5">
          <code {...part('code')} className="min-w-0 flex-1 select-all truncate rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground" title={cmd}>{cmd}</code>
          <Button variant="ghost" size="xs" ariaLabel={t('settings.storage.copyLabel', { label: cmd })} onClick={(): void => { void navigator.clipboard?.writeText(cmd).catch((): void => undefined); }}>{t('settings.storage.copy')}</Button>
        </li>
      ))}
    </ul>
  );
}

/** Each launch refusal about the Git identity, with its commands to copy. */
export function IdentityBlockerList(props: { readonly blockers: readonly GitIdentityBlocker[]; readonly testId: string }): ReactElement {
  return (
    <div data-testid={props.testId} className="space-y-2">
      {props.blockers.map((b) => (
        <div key={b.message} className="space-y-1">
          <p>{b.message}</p>
          {b.commands.length > 0 ? <CopyCommands commands={b.commands} testId={`${props.testId}-commands`} /> : null}
        </div>
      ))}
    </div>
  );
}

interface Overviews {
  readonly global: IdentityOverview | null;
  readonly byProject: Readonly<Record<string, IdentityOverview>>;
}

async function fetchOverviews(client: GitDeliveryApiClient, ids: readonly ProjectId[], read: boolean): Promise<Overviews> {
  const call = read ? client.readIdentity : client.getIdentity;
  const [global, ...each] = await Promise.all([call(), ...ids.map((id) => call(id).catch((): null => null))]);
  return { global, byProject: Object.fromEntries(ids.flatMap((id, i) => (each[i] != null ? [[id, each[i]]] : []))) };
}

/** Home: the global reading plus each project's, as the daemon last read them (never reads Git). */
export function useIdentityOverviews(client: GitDeliveryApiClient | undefined, projectIds: readonly ProjectId[]): Overviews & {
  readonly checking: boolean;
  readonly checkAgain: () => void;
} {
  const [overviews, setOverviews] = useState<Overviews>({ global: null, byProject: {} });
  const [checking, setChecking] = useState(false);
  const key = projectIds.join('\u0000');
  useEffect(() => {
    if (client === undefined) return undefined;
    let cancelled = false;
    void fetchOverviews(client, key.length === 0 ? [] : key.split('\u0000'), false)
      .then((o) => { if (!cancelled) setOverviews(o); })
      .catch((): void => undefined);
    return (): void => { cancelled = true; };
  }, [client, key]);
  const checkAgain = (): void => {
    if (client === undefined) return;
    setChecking(true);
    void fetchOverviews(client, projectIds, true).then(setOverviews).catch((): void => undefined).finally((): void => { setChecking(false); });
  };
  return { ...overviews, checking, checkAgain };
}

/** One project's folders, as the daemon last read them; `checkAgain` reads them again. */
export function useProjectIdentity(client: GitDeliveryApiClient | undefined, projectId: ProjectId | null): {
  readonly overview: IdentityOverview | null;
  readonly checkAgain: () => void;
} {
  const [state, setState] = useState<{ readonly id: ProjectId | null; readonly overview: IdentityOverview } | null>(null);
  const load = useCallback((read: boolean): void => {
    if (client === undefined || projectId === null) return;
    void (read ? client.readIdentity(projectId) : client.getIdentity(projectId))
      .then((overview) => { setState({ id: projectId, overview }); })
      .catch((): void => undefined);
  }, [client, projectId]);
  useEffect(() => { load(false); }, [load]);
  return { overview: state !== null && state.id === projectId ? state.overview : null, checkAgain: (): void => { load(true); } };
}

/** The Home header chip: who Git commits as, with where it came from and the commands to change it. */
export function CommitIdentityChip(props: {
  readonly global: IdentityOverview | null;
  readonly anyFolderDiffers: boolean;
  readonly checking: boolean;
  readonly onCheckAgain: () => void;
}): ReactElement | null {
  const { global, anyFolderDiffers, checking, onCheckAgain } = props;
  const [open, setOpen] = useState(false);
  const { t } = useI18n();
  if (global === null) return null;
  const reading = global.global ?? null;
  // Known missing (read, however long ago, and Git has none) stays a warning once stale.
  const missing = identityState(reading, global.read) === 'missing';
  const warn = missing || anyFolderDiffers;
  const label = reading !== null ? `${reading.identity.name} · ${reading.identity.email}` : t(missing ? 'home.identity.none' : 'home.identity.notChecked');
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <PopoverTrigger
          variant="ghost"
          testId="home-commit-identity-chip"
          ariaLabel={t('home.identity.commitsAs', { label })}
          className={`h-7 max-w-80 gap-1.5 rounded-full border px-2.5 text-xs ${warn ? 'border-status-warning/40 text-status-warning' : 'border-border text-muted-foreground'}`}
        >
          {warn ? <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" /> : <Icon name="git-commit-horizontal" className="size-3.5 shrink-0" aria-hidden="true" />}
          <span className="font-medium">{t('home.identity.commits')}</span>
          <span data-testid="home-commit-identity-label" className="truncate">{label}</span>
        </PopoverTrigger>
        {open ? null : <TooltipContent>{reading !== null ? t('home.identity.from', { source: describeIdentitySource(reading) }) : t(missing ? 'home.identity.noNameEmail' : 'home.identity.notRead')}</TooltipContent>}
      </Tooltip>
      <PopoverContent align="end" className="w-96 space-y-2 text-xs" testId="home-commit-identity-popover">
        {reading !== null ? (
          <p className="text-foreground"><span className="font-medium">{formatGitIdentity(reading)}</span><span className="block text-muted-foreground">{t('home.identity.from', { source: describeIdentitySource(reading) })}</span></p>
        ) : null}
        {global.stale ? <p className="text-muted-foreground">{t('home.identity.stale')}</p> : null}
        {anyFolderDiffers ? <p className="text-status-warning">{t('home.identity.someDiffer')}</p> : null}
        <p className="text-muted-foreground">
          {t(missing ? 'home.identity.runMissing' : 'home.identity.runChange')}
        </p>
        <CopyCommands commands={global.commands ?? []} testId="home-commit-identity-commands" />
        <div className="flex items-center justify-between gap-2 pt-1">
          <span className="text-2xs text-muted-foreground">{t('home.identity.neverChanges')}</span>
          <Button variant="secondary" size="xs" disabled={checking} testId="home-commit-identity-check" onClick={onCheckAgain}>
            <Icon name="refresh-cw" aria-hidden="true" /><span>{t(checking ? 'home.identity.checking' : 'settings.defaults.checkAgain')}</span>
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}

/** Up to two folders of a project card that commit as someone else; nothing when all match. */
export function ProjectIdentityNote(props: { readonly projectId: ProjectId; readonly overview: IdentityOverview | undefined }): ReactElement | null {
  const { shown, more } = differingFolders(props.overview, 2);
  const { t } = useI18n();
  if (shown.length === 0) return null;
  return (
    <ul data-testid={`project-identity-${props.projectId}`} className="space-y-0.5 text-2xs text-muted-foreground">
      {shown.map((f) => (
        <li key={f.folder_id} className="flex min-w-0 items-center gap-1">
          <Icon name="alert-triangle" className="size-3 shrink-0 text-status-warning" aria-hidden="true" />
          <span className="truncate">{t('home.identity.folderAs', { folder: folderName(f.path), who: f.reading != null ? formatGitIdentity(f.reading) : t('home.identity.noOne') })}</span>
          {f.stale ? <StaleMark /> : null}
        </li>
      ))}
      {more > 0 ? <li data-testid={`project-identity-more-${props.projectId}`} className="tabular-nums">{t('home.identity.more', { n: more })}</li> : null}
    </ul>
  );
}

/** A reading older than a minute: shown as it was, never read again by looking. */
function StaleMark(): ReactElement {
  const { t } = useI18n();
  return <span data-testid="identity-stale-mark" className="shrink-0 text-muted-foreground" title={t('home.identity.staleTitle')}>{t('home.identity.checkedEarlier')}</span>;
}

function folderName(path: string): string {
  return path.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? path;
}

/** FoldersTab's Commits column for one folder. */
export function FolderCommitsCell(props: { readonly folder: LinkedFolder; readonly identity: FolderIdentity | undefined }): ReactElement {
  const { folder, identity } = props;
  const state = identity === undefined ? 'unknown' : folderIdentityState(identity);
  const reading = identity?.reading ?? null;
  const { t } = useI18n();
  return (
    <div data-testid={`linked-folder-commits-${folder.id}`} className="w-60 shrink-0 space-y-0.5 text-2xs">
      <p className="font-medium text-muted-foreground">{t('home.identity.commits')}</p>
      {folder.is_git_repo !== true ? (
        <p className="text-muted-foreground">{t('home.identity.notGit')}</p>
      ) : state === 'unknown' ? (
        <p className="text-muted-foreground">{t('home.identity.notChecked')}</p>
      ) : state === 'missing' || reading === null ? (
        <p className="inline-flex items-center gap-1 text-status-warning"><Icon name="alert-triangle" className="size-3" aria-hidden="true" />{t('home.identity.none')}</p>
      ) : (
        <>
          <p className="truncate text-foreground" title={reading.identity.name}>{reading.identity.name}</p>
          <p className="truncate text-muted-foreground" title={reading.identity.email}>{reading.identity.email}</p>
          <p className="truncate text-muted-foreground" title={describeIdentitySource(reading)}>{t('home.identity.sourceConfig', { source: reading.source })}</p>
          {identity?.stale === true ? <p><StaleMark /></p> : null}
          {state === 'differs' ? <Badge tone="warning" testId={`linked-folder-commits-differs-${folder.id}`}>{t('home.identity.differs')}</Badge> : null}
        </>
      )}
    </div>
  );
}

const SOURCE_WORDS: Record<GitIdentitySource, MessageKey> = {
  environment: 'identity.source.environment', worktree: 'identity.source.worktree', local: 'identity.source.local',
  global: 'identity.source.global', system: 'identity.source.system',
};

/** Session notices that Git commits as someone else in a folder than when the session started. */
export function IdentityChangedNotice(props: { readonly sessionId: SessionId; readonly folders: readonly LinkedFolder[] }): ReactElement | null {
  const { sessionId, folders } = props;
  const changes = useSessionStore((s) => s.identityChanges[sessionId]);
  const entries = Object.entries(changes ?? {});
  const { t } = useI18n();
  if (entries.length === 0) return null;
  return (
    <div role="status" data-testid="session-identity-changed-notice" className="mx-4 mt-1 space-y-0.5 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-1.5 text-xs text-status-warning">
      {entries.map(([folderId, source]) => (
        <p key={folderId} className="flex items-center gap-2">
          <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{t('identity.changed', { folder: folders.find((f) => f.id === folderId)?.label ?? folderId, source: t(SOURCE_WORDS[source]) })}</span>
        </p>
      ))}
    </div>
  );
}
