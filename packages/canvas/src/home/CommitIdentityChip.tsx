import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { FolderIdentity, GitIdentitySource, IdentityOverview, LinkedFolder, ProjectId, SessionId } from '@prometheon/contracts';
import {
  GLOBAL_IDENTITY_COMMANDS, createGitDeliveryApiClient, describeIdentitySource, differingFolders, folderIdentityState,
  formatGitIdentity,
} from '@prometheon/domain';
import type { GitDeliveryApiClient, GitIdentityBlocker, Spec003ApiClient } from '@prometheon/domain';
import { Badge, Button, Popover, PopoverContent, PopoverTrigger, Tooltip, TooltipContent } from '@prometheon/ui';
import { AlertTriangle, GitCommitHorizontal, RefreshCw } from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';

export function defaultGitDeliveryClient(): GitDeliveryApiClient {
  return createGitDeliveryApiClient(resolveApiBaseUrl());
}

/** Commands shown as selectable text with a Copy button; the app never runs them. */
export function CopyCommands(props: { readonly commands: readonly string[]; readonly testId: string }): ReactElement {
  return (
    <ul data-testid={props.testId} className="space-y-1">
      {props.commands.map((cmd) => (
        <li key={cmd} className="flex items-center gap-1.5">
          <code className="min-w-0 flex-1 select-all truncate rounded-sm bg-muted px-1.5 py-0.5 font-mono text-[11px] text-foreground" title={cmd}>{cmd}</code>
          <Button variant="ghost" size="xs" ariaLabel={`Copy ${cmd}`} onClick={(): void => { void navigator.clipboard?.writeText(cmd).catch((): void => undefined); }}>Copy</Button>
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
export function useIdentityOverviews(client: GitDeliveryApiClient, projectIds: readonly ProjectId[]): Overviews & {
  readonly checking: boolean;
  readonly checkAgain: () => void;
} {
  const [overviews, setOverviews] = useState<Overviews>({ global: null, byProject: {} });
  const [checking, setChecking] = useState(false);
  const key = projectIds.join('\u0000');
  useEffect(() => {
    let cancelled = false;
    void fetchOverviews(client, key.length === 0 ? [] : key.split('\u0000'), false)
      .then((o) => { if (!cancelled) setOverviews(o); })
      .catch((): void => undefined);
    return (): void => { cancelled = true; };
  }, [client, key]);
  const checkAgain = (): void => {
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
  if (global === null) return null;
  const reading = global.global ?? null;
  const missing = reading === null && !global.stale;
  const warn = missing || anyFolderDiffers;
  const label = reading !== null ? `${reading.identity.name} · ${reading.identity.email}` : missing ? 'No Git identity' : 'Not checked yet';
  return (
    <Popover>
      <Tooltip>
        <PopoverTrigger
          variant="ghost"
          testId="home-commit-identity-chip"
          ariaLabel={`Commits as ${label}`}
          className={`h-7 max-w-80 gap-1.5 rounded-full border px-2.5 text-xs ${warn ? 'border-status-warning/40 text-status-warning' : 'border-border text-muted-foreground'}`}
        >
          {warn ? <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" /> : <GitCommitHorizontal className="size-3.5 shrink-0" aria-hidden="true" />}
          <span className="font-medium">Commits</span>
          <span data-testid="home-commit-identity-label" className="truncate">{label}</span>
        </PopoverTrigger>
        <TooltipContent>{reading !== null ? `From ${describeIdentitySource(reading)}` : missing ? 'Git has no name and email' : 'Not read yet'}</TooltipContent>
      </Tooltip>
      <PopoverContent align="end" className="w-96 space-y-2 text-xs" testId="home-commit-identity-popover">
        {reading !== null ? (
          <p className="text-foreground"><span className="font-medium">{formatGitIdentity(reading)}</span><span className="block text-muted-foreground">{`From ${describeIdentitySource(reading)}`}</span></p>
        ) : null}
        {global.stale ? <p className="text-muted-foreground">Not checked in the last minute.</p> : null}
        {anyFolderDiffers ? <p className="text-status-warning">Some project folders commit as someone else; see each project.</p> : null}
        <p className="text-muted-foreground">
          {missing ? 'Code flows cannot start until Git has a name and email. Run in a terminal:' : 'To commit as someone else, run in a terminal:'}
        </p>
        <CopyCommands commands={GLOBAL_IDENTITY_COMMANDS} testId="home-commit-identity-commands" />
        <div className="flex items-center justify-between gap-2 pt-1">
          <span className="text-[11px] text-muted-foreground">Prometheon never changes your Git config.</span>
          <Button variant="secondary" size="xs" disabled={checking} testId="home-commit-identity-check" onClick={onCheckAgain}>
            <RefreshCw aria-hidden="true" /><span>{checking ? 'Checking…' : 'Check again'}</span>
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}

/** Up to two folders of a project card that commit as someone else; nothing when all match. */
export function ProjectIdentityNote(props: { readonly projectId: ProjectId; readonly overview: IdentityOverview | undefined }): ReactElement | null {
  const { shown, more } = differingFolders(props.overview, 2);
  if (shown.length === 0) return null;
  return (
    <ul data-testid={`project-identity-${props.projectId}`} className="space-y-0.5 text-[11px] text-muted-foreground">
      {shown.map((f) => (
        <li key={f.folder_id} className="flex min-w-0 items-center gap-1">
          <AlertTriangle className="size-3 shrink-0 text-status-warning" aria-hidden="true" />
          <span className="truncate">{`${folderName(f.path)} commits as ${f.reading != null ? formatGitIdentity(f.reading) : 'no one (no Git identity)'}`}</span>
        </li>
      ))}
      {more > 0 ? <li data-testid={`project-identity-more-${props.projectId}`} className="tabular-nums">{`and ${String(more)} more`}</li> : null}
    </ul>
  );
}

function folderName(path: string): string {
  return path.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? path;
}

/** FoldersTab's Commits column for one folder. */
export function FolderCommitsCell(props: { readonly folder: LinkedFolder; readonly identity: FolderIdentity | undefined }): ReactElement {
  const { folder, identity } = props;
  const state = identity === undefined ? 'unknown' : folderIdentityState(identity);
  const reading = identity?.reading ?? null;
  return (
    <div data-testid={`linked-folder-commits-${folder.id}`} className="w-60 shrink-0 space-y-0.5 text-[11px]">
      <p className="font-medium text-muted-foreground">Commits</p>
      {folder.is_git_repo !== true ? (
        <p className="text-muted-foreground">Not a Git folder</p>
      ) : state === 'unknown' ? (
        <p className="text-muted-foreground">Not checked yet</p>
      ) : state === 'missing' || reading === null ? (
        <p className="inline-flex items-center gap-1 text-status-warning"><AlertTriangle className="size-3" aria-hidden="true" />No Git identity</p>
      ) : (
        <>
          <p className="truncate text-foreground" title={reading.identity.name}>{reading.identity.name}</p>
          <p className="truncate text-muted-foreground" title={reading.identity.email}>{reading.identity.email}</p>
          <p className="truncate text-muted-foreground" title={describeIdentitySource(reading)}>{`${reading.source} config`}</p>
          {state === 'differs' ? <Badge tone="warning" testId={`linked-folder-commits-differs-${folder.id}`}>≠ Differs from global</Badge> : null}
        </>
      )}
    </div>
  );
}

const SOURCE_WORDS: Record<GitIdentitySource, string> = {
  environment: 'environment variables', worktree: 'worktree config', local: "the repository's own config", global: 'global config', system: 'system config',
};

/** Session notices that Git commits as someone else in a folder than when the session started. */
export function IdentityChangedNotice(props: {
  readonly client: Pick<Spec003ApiClient, 'connectSessionEvents'> | null | undefined;
  readonly sessionId: SessionId;
  readonly folders: readonly LinkedFolder[];
}): ReactElement | null {
  const { client, sessionId, folders } = props;
  const [seen, setSeen] = useState<{ readonly sessionId: SessionId; readonly changes: Readonly<Record<string, GitIdentitySource>> } | null>(null);
  useEffect(() => {
    if (client?.connectSessionEvents === undefined) return undefined;
    return client.connectSessionEvents(sessionId, {
      onEvent: (frame): void => {
        const change = frame.identityChanged;
        if (change === undefined) return;
        setSeen((prev) => ({ sessionId, changes: { ...(prev?.sessionId === sessionId ? prev.changes : {}), [change.folderId]: change.source } }));
      },
    });
  }, [client, sessionId]);
  const entries = seen !== null && seen.sessionId === sessionId ? Object.entries(seen.changes) : [];
  if (entries.length === 0) return null;
  return (
    <div role="status" data-testid="session-identity-changed-notice" className="mx-4 mt-1 space-y-0.5 rounded-md border border-status-warning/30 bg-status-warning/10 px-3 py-1.5 text-xs text-status-warning">
      {entries.map(([folderId, source]) => (
        <p key={folderId} className="flex items-center gap-2">
          <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{`Git now commits as someone else in ${folders.find((f) => f.id === folderId)?.label ?? folderId} than when this session started; merges used the identity from ${SOURCE_WORDS[source]}.`}</span>
        </p>
      ))}
    </div>
  );
}
