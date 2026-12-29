import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import type { PictureRequest, WatchedFile } from '@prometheon/contracts';
import type { PictureRequestApiClient } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface PictureRequestDialogProps {
  /** A pending request; the dialog is shown only while it is pending. */
  readonly request: PictureRequest;
  readonly client: PictureRequestApiClient;
  /** The address of a stored file of the daemon (a reference picture), for an `<img>`. */
  readonly assetUrl: (hash: string) => string;
  /** The daemon took the picture: the request it answered, now fulfilled. */
  readonly onFulfilled: (request: PictureRequest) => void;
  readonly onClose: () => void;
}

type Choice = { readonly kind: 'file'; readonly file: File } | { readonly kind: 'watched'; readonly name: string };

const ACCEPTED = 'image/png,image/jpeg,image/webp,image/gif';

/** Agent text shown as plain text: control characters (but new lines and tabs) and direction marks go. */
export function plainPrompt(prompt: string): string {
  return prompt.replace(/[^\P{Cc}\n\t]|[\u200E\u200F\u202A-\u202E\u2066-\u2069]/gu, '');
}

/** "Make this picture": the agent's prompt, then a file the person made, dropped, chosen or picked from the watched folder. */
export function PictureRequestDialog(props: PictureRequestDialogProps): ReactElement {
  const { request, client, assetUrl, onFulfilled, onClose } = props;
  useI18n();
  const prompt = useMemo(() => plainPrompt(request.prompt), [request.prompt]);
  const [watched, setWatched] = useState<readonly WatchedFile[]>([]);
  const [choice, setChoice] = useState<Choice | null>(null);
  const [sending, setSending] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<boolean>(false);
  const [dragging, setDragging] = useState<boolean>(false);
  const fileInput = useRef<HTMLInputElement>(null);

  // The watched folder is read when the dialog opens and each time the window gets the focus back.
  const readWatched = useCallback((): void => {
    client.getPictureRequest(request.session_id, request.id).then((detail) => { setWatched(detail.watched_files); }, () => undefined);
  }, [client, request.session_id, request.id]);
  useEffect(() => {
    readWatched();
    window.addEventListener('focus', readWatched);
    return (): void => { window.removeEventListener('focus', readWatched); };
  }, [readWatched]);

  const fileUrl = useMemo(() => (choice?.kind === 'file' ? URL.createObjectURL(choice.file) : null), [choice]);
  useEffect(() => (): void => { if (fileUrl !== null) URL.revokeObjectURL(fileUrl); }, [fileUrl]);
  const previewUrl = choice?.kind === 'watched' ? client.watchedFileUrl(request.session_id, request.id, choice.name) : fileUrl;

  const choose = (next: Choice): void => {
    setChoice(next);
    setError(null);
  };
  const chooseFile = (file: File | undefined): void => {
    if (file !== undefined) choose({ kind: 'file', file });
  };
  const onDrop = (event: DragEvent<HTMLDivElement>): void => {
    event.preventDefault();
    setDragging(false);
    if (!sending) chooseFile(event.dataTransfer.files[0]);
  };

  const copy = (): void => {
    void navigator.clipboard.writeText(prompt).then(() => { setCopied(true); }, () => undefined);
  };

  const send = (): void => {
    if (choice === null || sending) return;
    setSending(true);
    setError(null);
    const sent = choice.kind === 'file'
      ? client.uploadPicture(request.session_id, request.id, choice.file, choice.file.name)
      : client.pickWatchedFile(request.session_id, request.id, choice.name);
    sent.then(onFulfilled, (err: unknown) => {
      setError(err instanceof Error ? err.message : tr('pictureRequest.notHandedIn'));
      setSending(false);
    });
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !sending) onClose(); }}>
      <DialogContent testId="picture-request-dialog" showCloseButton={!sending}>
        <DialogHeader>
          <DialogTitle>{tr('pictureRequest.title')}</DialogTitle>
          <DialogDescription>{request.name}</DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto px-5 py-4 text-xs">
          <section className="flex flex-col gap-1.5">
            <p {...part('well')} data-testid="picture-request-prompt" className="max-h-40 overflow-y-auto rounded-md bg-muted/50 px-3 py-2 break-words whitespace-pre-wrap text-foreground">{prompt}</p>
            <div className="flex items-center justify-between gap-3 text-muted-foreground">
              <span data-testid="picture-request-size" className="tabular-nums">
                {request.size != null ? `${String(request.size.width)} × ${String(request.size.height)} px` : tr('pictureRequest.anySize')}
              </span>
              <Button variant="ghost" size="xs" testId="picture-request-copy" onClick={copy}>
                <Icon name="copy" />
                {copied ? tr('output.copied') : tr('pictureRequest.copyPrompt')}
              </Button>
            </div>
          </section>
          {request.references.length > 0 ? (
            <section className="flex flex-col gap-1.5">
              <h3 className="text-muted-foreground">{tr('pictureRequest.references')}</h3>
              <div className="flex flex-wrap gap-2">
                {request.references.map((ref) => (
                  <img key={ref.hash} src={assetUrl(ref.hash)} alt={ref.filename} className="size-16 rounded-md border border-border object-cover" />
                ))}
              </div>
            </section>
          ) : null}
          <div
            data-testid="picture-request-drop"
            data-dragging={dragging ? 'true' : undefined}
            onDragOver={(event) => { event.preventDefault(); setDragging(true); }}
            onDragLeave={() => { setDragging(false); }}
            onDrop={onDrop}
            className="flex min-h-32 flex-col items-center justify-center gap-2 rounded-md border border-dashed border-border px-3 py-4 text-muted-foreground transition-colors data-[dragging=true]:border-primary"
          >
            {previewUrl !== null ? (
              <img data-testid="picture-request-preview" src={previewUrl} alt={choice?.kind === 'file' ? choice.file.name : choice?.name ?? ''} className="max-h-48 max-w-full rounded-md object-contain" />
            ) : (
              <span>{tr('pictureRequest.drop')}</span>
            )}
            <Button variant="secondary" size="xs" testId="picture-request-choose" disabled={sending} onClick={() => { fileInput.current?.click(); }}>{tr('pictureRequest.choose')}</Button>
            <input
              {...part('field')}
              ref={fileInput}
              type="file"
              accept={ACCEPTED}
              hidden
              data-testid="picture-request-file"
              onChange={(event) => { chooseFile(event.target.files?.[0]); event.target.value = ''; }}
            />
          </div>
          {watched.length > 0 ? (
            <section className="flex flex-col gap-1.5">
              <h3 className="text-muted-foreground">{request.watch_folder != null ? tr('pictureRequest.inFolder', { folder: request.watch_folder }) : tr('pictureRequest.inWatched')}</h3>
              <div className="flex flex-wrap gap-2">
                {watched.map((file) => (
                  <button
                    {...part('chip', { state: { pressed: choice?.kind === 'watched' && choice.name === file.name } })}
                    key={file.name}
                    type="button"
                    data-testid={`picture-request-watched-${file.name}`}
                    aria-pressed={choice?.kind === 'watched' && choice.name === file.name}
                    title={file.name}
                    disabled={sending}
                    onClick={() => { choose({ kind: 'watched', name: file.name }); }}
                    className="rounded-md border border-border transition-colors hover:border-border-strong aria-pressed:border-primary aria-pressed:ring-2 aria-pressed:ring-primary/25"
                  >
                    <img src={client.watchedFileUrl(request.session_id, request.id, file.name)} alt={file.name} className="size-16 rounded-md object-cover" />
                  </button>
                ))}
              </div>
            </section>
          ) : null}
          {error !== null ? <p role="alert" data-testid="picture-request-error" className="text-status-error">{error}</p> : null}
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" testId="picture-request-cancel" disabled={sending} onClick={onClose}>{tr('ui.common.cancel')}</Button>
          <Button variant="primary" size="sm" testId="picture-request-send" disabled={choice === null || sending} ariaBusy={sending} onClick={send}>{tr('pictureRequest.use')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
