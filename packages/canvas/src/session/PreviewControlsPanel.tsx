import { useEffect, useState } from 'react';
import type { ClipboardEvent, FormEvent, ReactElement } from 'react';
import type {
  CardId, LinkedFolder, PreviewInstance, PreviewLogResponse, PreviewMode, PreviewStatus, SessionId, StartPreviewRequest,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type { PreviewListQuery } from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  FIELD_CLASS,
  Icon,
  Textarea,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface PreviewCommentAttachment {
  readonly name: string; readonly mime: string; readonly sizeBytes: number; readonly hash: string; readonly assetUrl: string;
}

export interface PreviewControlsClient {
  readonly listPreviews?: ((query?: PreviewListQuery) => Promise<PreviewInstance[]>) | undefined;
  readonly startPreview?: ((request: StartPreviewRequest) => Promise<PreviewInstance>) | undefined;
  readonly openPreview?: ((previewId: string) => Promise<PreviewInstance>) | undefined;
  readonly stopPreview?: ((previewId: string) => Promise<PreviewInstance>) | undefined;
  readonly getPreviewLogs?: ((previewId: string) => Promise<PreviewLogResponse>) | undefined;
  readonly acceptFolderPreview?: ((folderId: string) => Promise<LinkedFolder>) | undefined;
}

export interface PreviewControlsPanelProps {
  readonly folders: readonly LinkedFolder[];
  readonly defaultFolderId?: string | null | undefined;
  readonly sessionId?: SessionId | null | undefined;
  readonly cardId?: CardId | null | undefined;
  readonly client: PreviewControlsClient | null;
  readonly testIdPrefix?: string | undefined;
  readonly embedded?: boolean | undefined;
  readonly onFolderUpdated?: ((folder: LinkedFolder) => void) | undefined;
  readonly onSubmitComment?: ((body: string, attachments: readonly PreviewCommentAttachment[]) => void | Promise<void>) | undefined;
  readonly uploadAttachment?: ((file: File) => Promise<string>) | undefined;
}

function statusMeta(status: PreviewStatus): { readonly label: string; readonly dot: string } {
  switch (status) {
    case 'starting': return { label: tr('preview.status.starting'), dot: 'bg-status-running' };
    case 'running': return { label: tr('status.running'), dot: 'bg-status-running animate-pulse' };
    case 'stopped': return { label: tr('preview.status.stopped'), dot: 'bg-status-idle' };
    case 'failed': return { label: tr('status.failed'), dot: 'bg-status-error' };
    default: return status satisfies never;
  }
}

function openLabel(mode: PreviewMode): string {
  switch (mode) {
    case 'command': return tr('preview.openBrowser');
    case 'static_files': return tr('preview.openFolder');
    default: return mode satisfies never;
  }
}

function fallbackHexDigest(bytes: Uint8Array): string {
  const lanes = new Uint32Array([0x811c9dc5, 0x01000193, 0x9e3779b9, 0x85ebca6b, 0xc2b2ae35, 0x27d4eb2f, 0x165667b1, 0xd3a2646c]);
  for (let i = 0; i < bytes.length; i += 1) lanes[i & 7] = Math.imul((lanes[i & 7] ?? 0) ^ (bytes[i] ?? 0), 0x01000193) >>> 0;
  return Array.from(lanes, (n) => n.toString(16).padStart(8, '0')).join('');
}

async function computeAttachmentHash(file: File): Promise<string> {
  const bytes = typeof file.arrayBuffer === 'function' ? new Uint8Array(await file.arrayBuffer()) : new TextEncoder().encode(`${file.name}:${file.type}:${String(file.size)}`);
  const subtle = globalThis.crypto?.subtle;
  if (subtle !== undefined) {
    try { return Array.from(new Uint8Array(await subtle.digest('SHA-256', new Uint8Array(bytes))), (b) => b.toString(16).padStart(2, '0')).join(''); }
    catch { return fallbackHexDigest(bytes); }
  }
  return fallbackHexDigest(bytes);
}

function extractPastedImages(clipboard: DataTransfer | null): File[] {
  if (clipboard === null) return [];
  const fromItems = clipboard.items !== undefined
    ? Array.from(clipboard.items).flatMap((i) => (i.kind === 'file' && i.type.startsWith('image/') ? [i.getAsFile()].filter((f): f is File => f !== null) : []))
    : [];
  return fromItems.length > 0 ? fromItems : clipboard.files !== undefined ? Array.from(clipboard.files).filter((f) => f.type.startsWith('image/')) : [];
}

const errorText = (err: unknown): string => (err instanceof Spec002ApiError ? err.detail : err instanceof Error ? err.message : tr('preview.failed'));

/** The last `count` non-empty lines a preview printed, for the failure note. */
const lastLines = (text: string, count: number): string =>
  text.split(/\r?\n/).map((line) => line.trimEnd()).filter((line) => line.length > 0).slice(-count).join('\n');

export function PreviewControlsPanel(props: PreviewControlsPanelProps): ReactElement | null {
  useI18n();
  const { folders, defaultFolderId, sessionId, cardId, client, testIdPrefix = 'preview', embedded = false, onFolderUpdated, onSubmitComment, uploadAttachment } = props;
  const [selectedFolderId, setSelectedFolderId] = useState<string>(defaultFolderId ?? folders[0]?.id ?? '');
  const [folderOverrides, setFolderOverrides] = useState<Readonly<Record<string, LinkedFolder>>>({});
  const [warnedIds, setWarnedIds] = useState<Readonly<Record<string, boolean>>>({});
  const [instance, setInstance] = useState<PreviewInstance | null>(null);
  const [logs, setLogs] = useState<string>('');
  const [logsOpen, setLogsOpen] = useState<boolean>(true);
  const [warningOpen, setWarningOpen] = useState<boolean>(false);
  const [busy, setBusy] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [commentDraft, setCommentDraft] = useState<string>('');
  const [attachments, setAttachments] = useState<readonly PreviewCommentAttachment[]>([]);
  const [commentBusy, setCommentBusy] = useState<boolean>(false);
  const [commentSaved, setCommentSaved] = useState<boolean>(false);

  const baseFolder = folders.find((f) => f.id === selectedFolderId) ?? folders.find((f) => f.id === defaultFolderId) ?? folders[0];
  const folder = baseFolder !== undefined ? (folderOverrides[baseFolder.id] ?? baseFolder) : undefined;
  const isActive = instance !== null && (instance.status === 'starting' || instance.status === 'running');
  const activeInstanceId = instance !== null && instance.mode === 'command' ? instance.id : null;
  // A command preview is `starting` until the daemon's probe reaches its port; the browser opens
  // only then, so the panel looks more often while it waits.
  const isStarting = instance?.status === 'starting';
  const hasFailed = instance?.status === 'failed';

  useEffect(() => {
    const getLogs = client?.getPreviewLogs;
    if (activeInstanceId === null || !isActive || getLogs === undefined) return undefined;
    let cancelled = false;
    const poll = (): void => {
      void getLogs(activeInstanceId).then((res) => {
        if (cancelled) return;
        setLogs(res.logs);
        // The failure note shows the last lines; the full log stays one click away.
        if (res.preview.status === 'failed') setLogsOpen(false);
        setInstance((cur) => (cur !== null && cur.id === res.preview.id ? res.preview : cur));
      }).catch(() => undefined);
    };
    poll();
    const timer = setInterval(poll, isStarting ? 500 : 2000);
    return (): void => { cancelled = true; clearInterval(timer); };
  }, [activeInstanceId, isActive, isStarting, client]);

  if (folder === undefined) return null;

  const previewCmd = folder.preview_command?.trim() ?? '';
  const previewPath = folder.preview_path?.trim() ?? '';
  const proposedCmd = folder.proposed_preview_command?.trim() ?? '';
  const needsAccept = proposedCmd.length > 0 || (previewCmd.length > 0 && folder.preview_command_read_at_utc_ms == null);
  const pendingCmd = proposedCmd || previewCmd;
  const isWarned = warnedIds[folder.id] === true || folder.preview_first_start_warned_at_utc_ms != null;

  const runAction = async (fn: () => Promise<void>): Promise<void> => {
    if (busy) return;
    setBusy(true); setError(null);
    try { await fn(); } catch (err: unknown) { setError(errorText(err)); } finally { setBusy(false); }
  };

  const executeStart = async (acknowledgeWarning: boolean): Promise<void> => {
    const start = client?.startPreview;
    if (start === undefined || busy) return;
    setBusy(true); setError(null);
    try {
      const started = await start({
        folder_id: folder.id, ...(sessionId != null ? { session_id: sessionId } : {}), ...(cardId != null ? { card_id: cardId } : {}),
        acknowledge_first_start_warning: acknowledgeWarning, open_on_start: true,
      });
      if (acknowledgeWarning) setWarnedIds((prev) => ({ ...prev, [folder.id]: true }));
      setWarningOpen(false); setInstance(started); setLogs(''); setLogsOpen(started.mode === 'command');
      if (started.mode === 'command' && started.status !== 'starting' && started.status !== 'running' && client?.getPreviewLogs !== undefined) {
        void client.getPreviewLogs(started.id).then((res) => { setLogs(res.logs); }).catch(() => undefined);
      }
    } catch (err: unknown) {
      if (err instanceof Spec002ApiError && err.fields.some((f) => f.code === 'first_start_warning_required')) setWarningOpen(true);
      else if (err instanceof Spec002ApiError && err.fields.some((f) => f.code === 'worktree_preview_cap_reached') && client?.listPreviews !== undefined) {
        const list = await client.listPreviews({ ...(sessionId != null ? { session_id: sessionId } : {}), ...(cardId != null ? { card_id: cardId } : {}), folder_id: folder.id }).catch(() => []);
        const active = list.find((p) => p.status === 'running' || p.status === 'starting') ?? list[0] ?? null;
        if (active !== null) setInstance(active); else setError(errorText(err));
      } else setError(errorText(err));
    } finally { setBusy(false); }
  };

  const handleCommentPaste = (event: ClipboardEvent<HTMLDivElement>): void => {
    const images = extractPastedImages(event.clipboardData);
    if (images.length === 0) return;
    event.preventDefault();
    void Promise.all(images.map(async (file): Promise<PreviewCommentAttachment> => {
      const hash = uploadAttachment !== undefined ? await uploadAttachment(file) : await computeAttachmentHash(file);
      return { name: file.name.trim() || 'screenshot.png', mime: file.type || 'image/png', sizeBytes: file.size, hash, assetUrl: `/api/assets/${hash}` };
    })).then((next) => { setAttachments((prev) => [...prev, ...next]); setCommentSaved(false); })
      .catch((err: unknown) => { setError(errorText(err)); });
  };

  const handleCommentSubmit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    const trimmed = commentDraft.trim();
    if (commentBusy || (trimmed.length === 0 && attachments.length === 0)) return;
    const formatted = [...(trimmed.length > 0 ? [trimmed] : []), ...attachments.map((att) => `[screenshot: ${att.name} (${att.assetUrl})]`)].join('\n');
    setCommentBusy(true); setError(null);
    try { await onSubmitComment?.(formatted, attachments); setCommentDraft(''); setAttachments([]); setCommentSaved(true); }
    catch (err: unknown) { setError(errorText(err)); } finally { setCommentBusy(false); }
  };

  const meta = instance !== null ? statusMeta(instance.status) : null;
  const canOpen = instance !== null && (isActive || instance.mode === 'static_files') && client?.openPreview !== undefined;
  // Open is offered while the server starts but works only once it answers.
  const isReady = instance !== null && (instance.mode === 'static_files' || instance.status === 'running');
  const openInstance = (target: PreviewInstance): void => {
    const open = client?.openPreview;
    if (open !== undefined) void runAction(async () => { setInstance(await open(target.id)); });
  };
  const failureLines = hasFailed ? lastLines(logs, 6) : '';
  return (
    <div {...part('panel')} data-testid={`${testIdPrefix}-panel`} className={embedded ? 'border-t border-border pt-2 space-y-2 text-xs' : 'rounded-lg border border-border bg-card p-3 space-y-2.5 text-xs'}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="font-medium text-foreground">{tr('preview.title')}</span>
          {folders.length > 1 ? (
            <select {...part('field')} aria-label={tr('preview.folder')} data-testid={`${testIdPrefix}-folder-select`} value={folder.id} onChange={(e) => { setSelectedFolderId(e.target.value); setInstance(null); setLogs(''); setError(null); }} className={`${FIELD_CLASS} h-7 w-auto`}>
              {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
            </select>
          ) : <span className="text-muted-foreground">{folder.label}</span>}
          {meta !== null && instance !== null ? (
            <span data-testid={`${testIdPrefix}-status`} className="inline-flex items-center gap-1.5 text-muted-foreground">
              <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${meta.dot}`} /><span>{meta.label}</span>
            </span>
          ) : null}
          {instance !== null && instance.mode === 'command' && instance.status === 'running' ? (
            <a {...part('link')} data-testid={`${testIdPrefix}-url`} href={instance.url} target="_blank" rel="noreferrer" onClick={(e) => { e.preventDefault(); openInstance(instance); }} className="min-w-0 truncate rounded-sm font-mono text-2xs tabular-nums text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">{instance.url}</a>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Button type="button" variant="secondary" size="xs" testId={`${testIdPrefix}-start`} disabled={busy || isActive || needsAccept || client?.startPreview === undefined} onClick={() => { if (previewCmd.length > 0 && !isWarned) { setError(null); setWarningOpen(true); } else { void executeStart(false); } }}><Icon name="play" className="size-3" aria-hidden="true" /><span>{tr('preview.start')}</span></Button>
          {canOpen ? <Button type="button" variant="secondary" size="xs" testId={`${testIdPrefix}-open`} disabled={busy || !isReady} title={isReady ? undefined : tr('preview.openWhenReady')} onClick={() => { openInstance(instance); }}><Icon name="external-link" className="size-3" aria-hidden="true" /><span>{openLabel(instance.mode)}</span></Button> : null}
          {isActive && client?.stopPreview !== undefined ? <Button type="button" variant="ghost" size="xs" testId={`${testIdPrefix}-stop`} disabled={busy} onClick={() => { const stop = client.stopPreview; if (stop !== undefined) void runAction(async () => { setInstance(await stop(instance.id)); }); }}><Icon name="square" className="size-3" aria-hidden="true" /><span>{tr('preview.stop')}</span></Button> : null}
          {activeInstanceId !== null && client?.getPreviewLogs !== undefined ? <Button type="button" variant="ghost" size="xs" testId={`${testIdPrefix}-logs-toggle`} onClick={() => { setLogsOpen((p) => !p); }}><Icon name="terminal" className="size-3" aria-hidden="true" /><span>{tr(logsOpen ? 'preview.hideLogs' : 'preview.showLogs')}</span></Button> : null}
        </div>
      </div>
      {needsAccept ? (
        <div {...part('alert', { tone: 'warning' })} data-testid={`${testIdPrefix}-accept-banner`} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-2 text-2xs">
          <div className="min-w-0 flex-1 space-y-0.5">
            <span className="font-medium text-status-warning">{tr(proposedCmd.length > 0 ? 'preview.acceptProposed' : 'preview.acceptInFolders')}</span>
            <code className="block font-mono text-foreground break-all">{pendingCmd}</code>
          </div>
          {client?.acceptFolderPreview !== undefined ? <Button type="button" variant="secondary" size="xs" testId={`${testIdPrefix}-accept-command`} disabled={busy} onClick={() => { const accept = client.acceptFolderPreview; if (accept !== undefined) void runAction(async () => { const u = await accept(folder.id); setFolderOverrides((p) => ({ ...p, [u.id]: u })); onFolderUpdated?.(u); }); }}>{tr('preview.accept')}</Button> : null}
        </div>
      ) : (
        <p className="truncate text-2xs text-muted-foreground">
          {previewCmd.length > 0
            ? <>{`${tr('preview.command')} `}<code className="font-mono text-foreground">{previewCmd}</code>{previewPath.length > 0 ? <> · <code className="font-mono text-foreground">{previewPath}</code></> : null}</>
            : <>{`${tr('preview.directOpen')} `}<code className="font-mono text-foreground">{previewPath || folder.path}</code></>}
        </p>
      )}
      {isStarting && instance.port != null ? (
        <p role="status" data-testid={`${testIdPrefix}-waiting`} className="text-2xs tabular-nums text-muted-foreground">{tr('preview.waitingPort', { port: String(instance.port) })}</p>
      ) : null}
      {hasFailed ? (
        <div {...part('alert', { tone: 'danger' })} role="alert" data-testid={`${testIdPrefix}-failure`} className="space-y-1 rounded-md bg-status-error/10 px-2.5 py-2 text-2xs">
          <p className="font-medium text-status-error">{instance.error ?? tr('preview.failedUnknown')}</p>
          {failureLines.length > 0 ? (
            <>
              <p className="text-muted-foreground">{tr('preview.failedLastLines')}</p>
              <pre {...part('code')} data-testid={`${testIdPrefix}-failure-lines`} className="max-h-24 overflow-auto font-mono leading-relaxed text-foreground whitespace-pre-wrap break-words">{failureLines}</pre>
            </>
          ) : null}
          <p className="text-muted-foreground">{tr('preview.failedNext')}</p>
        </div>
      ) : null}
      {error !== null ? <p role="alert" data-testid={`${testIdPrefix}-error`} className="text-status-error">{error}</p> : null}
      {activeInstanceId !== null && logsOpen ? (
        <pre {...part('code')} data-testid={`${testIdPrefix}-logs`} className="max-h-36 overflow-auto rounded-md bg-muted/60 px-2.5 py-2 font-mono text-2xs leading-relaxed text-foreground whitespace-pre-wrap break-words">{logs.length > 0 ? logs : tr('preview.waitingOutput')}</pre>
      ) : null}
      <div data-testid={`${testIdPrefix}-comment-box`} onPaste={handleCommentPaste} className="space-y-1.5">
        <form onSubmit={(e) => { void handleCommentSubmit(e); }} className="space-y-1.5">
          <Textarea ariaLabel={tr('preview.commentLabel')} testId={`${testIdPrefix}-comment-input`} rows={2} disabled={commentBusy} value={commentDraft} onChange={(e) => { setCommentDraft(e.target.value); setCommentSaved(false); }} placeholder={tr('preview.commentPlaceholder')} />
          {attachments.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {attachments.map((att, idx) => (
                <span {...part('chip')} key={`${att.hash}-${String(idx)}`} data-draft-attachment="" data-testid={`${testIdPrefix}-attachment-chip`} data-asset-url={att.assetUrl} title={att.assetUrl} className="inline-flex items-center gap-1.5 rounded-md bg-secondary px-2 py-1 text-2xs text-secondary-foreground">
                  <Icon name="image" className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" /><span className="font-medium text-foreground">{att.name}</span>
                  <span className="tabular-nums text-muted-foreground">{att.sizeBytes < 1024 ? `${String(att.sizeBytes)} B` : `${(att.sizeBytes / 1024).toFixed(1)} KB`}</span>
                  <span className="font-mono text-muted-foreground">{att.assetUrl.slice(0, 24)}</span>
                  <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" aria-label={tr('preview.remove', { name: att.name })} onClick={() => { setAttachments((prev) => prev.filter((_, i) => i !== idx)); }} className="text-muted-foreground transition-colors hover:text-foreground"><Icon name="x" className="size-3" aria-hidden="true" /></button>
                </span>
              ))}
            </div>
          ) : null}
          <div className="flex items-center justify-between gap-2">
            {commentSaved ? <span role="status" data-testid={`${testIdPrefix}-comment-saved`} className="text-2xs text-status-success">{tr('preview.noteAdded')}</span> : <span className="text-2xs text-muted-foreground">{tr('preview.pasteHint')}</span>}
            <Button type="submit" variant="secondary" size="xs" testId={`${testIdPrefix}-comment-submit`} disabled={commentBusy || (commentDraft.trim().length === 0 && attachments.length === 0)} title={!commentBusy && commentDraft.trim().length === 0 && attachments.length === 0 ? tr('preview.addNoteEmpty') : undefined}>{tr('preview.addNote')}</Button>
          </div>
        </form>
      </div>
      <AlertDialog open={warningOpen} onOpenChange={setWarningOpen}>
        <AlertDialogContent testId={`${testIdPrefix}-first-start-dialog`}>
          <AlertDialogHeader>
            <AlertDialogTitle>{tr('preview.warnTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{tr('preview.warnBody')}</AlertDialogDescription>
          </AlertDialogHeader>
          <div className="px-5 py-1"><pre {...part('code')} className="rounded-md bg-muted/60 px-3 py-2 font-mono text-xs text-foreground whitespace-pre-wrap break-all">{previewCmd}</pre></div>
          <AlertDialogFooter>
            <Button type="button" variant="ghost" size="sm" autoFocus testId={`${testIdPrefix}-first-start-cancel`} disabled={busy} onClick={() => { setWarningOpen(false); }}>{tr('ui.common.cancel')}</Button>
            <Button type="button" variant="primary" size="sm" testId={`${testIdPrefix}-first-start-confirm`} disabled={busy} onClick={() => { void executeStart(true); }}>{tr('preview.startOpen')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
