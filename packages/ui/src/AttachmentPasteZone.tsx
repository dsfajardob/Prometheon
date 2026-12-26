import { createContext, useContext, useEffect, useRef, useState } from 'react';
import type { ClipboardEvent, Context, ReactElement, ReactNode } from 'react';
import { cn } from './classNames';

/** A picture stored in the project's workspace (its CAS hash) and the name it was stored under. */
export interface PastedAttachment {
  readonly hash: string;
  readonly name: string;
}

/** Stores one picture in the open project; it rejects with the daemon's sentence when refused. */
export type AttachmentUpload = (file: File) => Promise<PastedAttachment>;

/** Where pictures go for the screen that is open: its project's upload, and the URL of a stored picture. */
export interface AttachmentHost {
  readonly upload: AttachmentUpload;
  readonly url: (hash: string) => string;
}

/** Given by canvas where a project is known; null (the default) means pictures cannot be attached here. */
export const AttachmentHostContext: Context<AttachmentHost | null> = createContext<AttachmentHost | null>(null);

export function useAttachmentHost(): AttachmentHost | null {
  return useContext(AttachmentHostContext);
}

/** The only pictures the daemon takes. */
export const PICTURE_TYPES: readonly string[] = ['image/png', 'image/jpeg', 'image/webp'];

/** The text with one Markdown picture line per attachment (`cas:` links), as it is sent. */
export function withAttachmentLinks(text: string, attachments: readonly PastedAttachment[]): string {
  if (attachments.length === 0) return text;
  const links = attachments.map((file) => `![${file.name.replace(/[[\]\n\r]/g, '')}](cas:${file.hash})`);
  return [text.trimEnd(), ...links].filter((line) => line.length > 0).join('\n');
}

const STRINGS = {
  noProject: 'Open a project to attach pictures.',
  unsupported: 'Paste a PNG, JPEG or WebP picture.',
  failed: 'The picture could not be uploaded.',
  uploading: 'Uploading…',
  remove: (name: string): string => `Remove ${name}`,
} as const;

export interface AttachmentPasteZoneProps {
  /** null when no project is open: a pasted picture then says why it is not attached. */
  readonly upload: AttachmentUpload | null;
  readonly attachments: readonly PastedAttachment[];
  readonly onAttachmentsChange: (next: readonly PastedAttachment[]) => void;
  /** Which list `attachments` is (one zone over several documents): an upload ends in the list it was pasted into. */
  readonly listKey?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

/**
 * Wraps a text field: a picture pasted into it is uploaded and shown as a removable chip. A
 * removed chip only leaves the list; the stored picture stays until it is collected.
 */
export function AttachmentPasteZone(props: AttachmentPasteZoneProps): ReactElement {
  const { upload, attachments, onAttachmentsChange, listKey = '', disabled = false, testId = 'attachment-paste-zone', className, children } = props;
  const [uploading, setUploading] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);
  // Each list as it is now: an upload that ends late adds to it, never to the list as it was at its paste.
  const latest = useRef(new Map<string, readonly PastedAttachment[]>());
  useEffect(() => { latest.current.set(listKey, attachments); }, [listKey, attachments]);

  const onPaste = (event: ClipboardEvent<HTMLDivElement>): void => {
    if (event.defaultPrevented || disabled) return;
    const images = Array.from(event.clipboardData.files).filter((file) => file.type.startsWith('image/'));
    // Cells from a spreadsheet or text from a document come with a rendered picture: the text is pasted.
    if (images.length === 0 || event.clipboardData.getData('text/plain').trim().length > 0) return;
    event.preventDefault();
    if (upload === null) { setNotice(STRINGS.noProject); return; }
    const accepted = images.filter((file) => PICTURE_TYPES.includes(file.type));
    setNotice(accepted.length < images.length ? STRINGS.unsupported : null);
    const key = listKey;
    for (const file of accepted) {
      setUploading((count) => count + 1);
      void upload(file)
        .then((stored) => {
          const next = [...(latest.current.get(key) ?? []).filter((kept) => kept.hash !== stored.hash), stored];
          latest.current.set(key, next);
          onAttachmentsChange(next);
        })
        .catch((err: unknown) => { setNotice(err instanceof Error && err.message.trim().length > 0 ? err.message : STRINGS.failed); })
        .finally(() => { setUploading((count) => count - 1); });
    }
  };

  return (
    <div data-testid={testId} onPaste={onPaste} className={cn('flex flex-col gap-1.5', className)}>
      {children}
      {attachments.length === 0 && uploading === 0 ? null : (
        <ul data-testid={`${testId}-chips`} className="flex flex-wrap gap-1">
          {attachments.map((file) => (
            <li key={file.hash} data-testid={`attachment-chip-${file.hash}`} className="flex max-w-full items-center gap-1 rounded-sm bg-secondary py-0.5 pr-0.5 pl-1.5 text-[11px] text-secondary-foreground">
              <span className="truncate" title={file.name}>{file.name}</span>
              <button
                type="button"
                aria-label={STRINGS.remove(file.name)}
                disabled={disabled}
                onClick={() => { onAttachmentsChange(attachments.filter((kept) => kept.hash !== file.hash)); }}
                className="rounded-sm p-0.5 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
              >
                <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" className="size-3">
                  <path d="M4 4l8 8M12 4l-8 8" />
                </svg>
              </button>
            </li>
          ))}
          {uploading > 0 ? <li role="status" className="py-0.5 text-[11px] text-muted-foreground">{STRINGS.uploading}</li> : null}
        </ul>
      )}
      {notice === null ? null : <p role="alert" data-testid={`${testId}-notice`} className="text-[11px] text-status-warning">{notice}</p>}
    </div>
  );
}
