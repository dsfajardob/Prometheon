import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import { mediaAnchorChip } from '@prometheon/contracts';
import type { AssetMeasures, ReviewComment, ReviewCommentId, ReviewCommentPatch } from '@prometheon/contracts';
import { AttachmentPasteZone, Badge, Button, TextWithPictures, Textarea, useAttachmentHost, withAttachmentLinks } from '@prometheon/ui';
import type { PastedAttachment } from '@prometheon/ui';

const MAX_COMMENT_BODY_CHARS = 4_000;
const COUNT_SHOW_THRESHOLD = 3_600;

export interface InlineCommentComposerProps {
  readonly label?: string | undefined;
  readonly initialValue?: string | undefined;
  readonly submitLabel: string;
  readonly ariaLabel: string;
  readonly placeholder?: string | undefined;
  readonly testId?: string | undefined;
  readonly onSubmit: (body: string) => Promise<void>;
  readonly onCancel: () => void;
}

export function formatLineRange(startLine: number, endLine: number): string {
  return startLine === endLine ? `Line ${String(startLine)}` : `Lines ${String(startLine)}–${String(endLine)}`;
}

function readJsonField(obj: object, key: 'detail' | 'error' | 'message'): string | null {
  if (!(key in obj)) return null;
  const val: unknown = Reflect.get(obj, key);
  return typeof val === 'string' && val.trim().length > 0 ? val.trim() : null;
}

function extractSentence(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return null;
  if (trimmed.startsWith('{')) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (typeof parsed === 'object' && parsed !== null) {
        return readJsonField(parsed, 'detail') ?? readJsonField(parsed, 'error') ?? readJsonField(parsed, 'message') ?? trimmed;
      }
    } catch {
      return trimmed;
    }
  }
  return trimmed;
}

function refusalSentence(err: unknown): string {
  if (typeof err === 'object' && err !== null) {
    if ('detail' in err && typeof err.detail === 'string') {
      const sentence = extractSentence(err.detail);
      if (sentence !== null) return sentence;
    }
    if (err instanceof Error) {
      const sentence = extractSentence(err.message);
      if (sentence !== null) return sentence;
    }
  }
  if (typeof err === 'string') {
    const sentence = extractSentence(err);
    if (sentence !== null) return sentence;
  }
  return 'Could not save the comment.';
}

/** Inline composer for writing or editing a diff comment; Cmd/Ctrl-Enter submits, Escape closes. */
export function InlineCommentComposer(props: InlineCommentComposerProps): ReactElement {
  const { label, initialValue = '', submitLabel, ariaLabel, placeholder = 'Write a comment…', testId, onSubmit, onCancel } = props;
  const [body, setBody] = useState(initialValue);
  // Pictures pasted into the comment, sent as Markdown picture lines after its text.
  const [pictures, setPictures] = useState<readonly PastedAttachment[]>([]);
  const pictureHost = useAttachmentHost();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    boxRef.current?.querySelector('textarea')?.focus();
  }, []);

  const charCount = withAttachmentLinks(body, pictures).length;
  const overLimit = charCount > MAX_COMMENT_BODY_CHARS;
  const showCount = charCount >= COUNT_SHOW_THRESHOLD;

  const submit = (): void => {
    const trimmed = withAttachmentLinks(body.trim(), pictures);
    if (busy || trimmed.length === 0 || overLimit) return;
    setBusy(true);
    setError(null);
    void onSubmit(trimmed)
      .then(() => { setBody(''); setPictures([]); })
      .catch((err: unknown) => { setError(refusalSentence(err)); })
      .finally(() => { setBusy(false); });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLElement>): void => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      if (!busy) onCancel();
      return;
    }
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      event.stopPropagation();
      submit();
    }
  };

  return (
    <div
      ref={boxRef}
      data-testid={testId ?? 'inline-comment-composer'}
      onKeyDown={onKeyDown}
      className="my-1.5 whitespace-normal rounded-md border border-border bg-card p-2.5 font-sans text-xs text-card-foreground"
    >
      {label !== undefined ? <p className="mb-1.5 tabular-nums text-muted-foreground">{label}</p> : null}
      <AttachmentPasteZone upload={pictureHost?.upload ?? null} attachments={pictures} onAttachmentsChange={setPictures} disabled={busy} testId="inline-comment-pictures">
        <Textarea
          ariaLabel={ariaLabel}
          rows={2}
          disabled={busy}
          value={body}
          placeholder={placeholder}
          onChange={(e): void => { setBody(e.target.value); }}
        />
      </AttachmentPasteZone>
      <div className="mt-2 flex items-center gap-2">
        <Button type="button" variant="primary" size="xs" disabled={busy || (body.trim().length === 0 && pictures.length === 0) || overLimit} onClick={submit}>
          {submitLabel}
        </Button>
        <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={onCancel}>
          Cancel
        </Button>
        {showCount ? (
          <span
            data-testid="inline-comment-char-count"
            className={`ml-auto tabular-nums ${overLimit ? 'text-status-error' : 'text-muted-foreground'}`}
          >
            {`${charCount.toLocaleString('en-US')} / 4,000`}
          </span>
        ) : null}
      </div>
      {error !== null ? <p role="alert" data-testid="inline-comment-error" className="mt-1.5 text-status-error">{error}</p> : null}
    </div>
  );
}

export interface InlineCommentThreadProps {
  readonly comment: ReviewComment;
  /** Show the quoted `line_text` block even when anchored (for comments whose line is not on screen). */
  readonly showQuote?: boolean | undefined;
  /** Show the file path in `font-mono` inside `<bdi>` (for comments whose path is not in the diff). */
  readonly showPath?: boolean | undefined;
  /** Asset dimensions or duration used to enrich media anchor badges. */
  readonly measures?: AssetMeasures | null | undefined;
  /** Highlights the thread when its pin is selected on a media surface. */
  readonly highlighted?: boolean | undefined;
  readonly onUpdate?: ((commentId: ReviewCommentId, patch: ReviewCommentPatch) => Promise<void>) | undefined;
  readonly onDelete?: ((commentId: ReviewCommentId) => Promise<void>) | undefined;
}

/** One line-anchored (or line-changed / media-pinned) review comment with quiet state, optional developer answer, and actions. */
export function InlineCommentThread(props: InlineCommentThreadProps): ReactElement {
  const { comment, showQuote, showPath, measures, highlighted, onUpdate, onDelete } = props;
  const [editing, setEditing] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pictureUrl = useAttachmentHost()?.url ?? null;

  const run = (action: () => Promise<void>): void => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void action()
      .catch((err: unknown) => { setError(err instanceof Error ? err.message : 'Could not update the comment.'); })
      .finally(() => { setBusy(false); });
  };

  const lineChanged = comment.anchor_status === 'LineChanged';
  const anchorChip = comment.media_anchor != null ? mediaAnchorChip(comment.media_anchor, measures) : null;
  const canResolve = comment.state === 'Open';
  const canReopen = comment.state === 'Resolved';
  const answer = comment.developer_answer != null && comment.developer_answer.trim().length > 0 ? comment.developer_answer : null;

  return (
    <div
      data-testid={`comment-thread-${comment.id}`}
      className={`my-1.5 whitespace-normal rounded-md border border-border bg-card px-3 py-2 font-sans text-xs text-card-foreground${highlighted === true ? ' ring-1 ring-ring' : ''}`}
    >
      <div className="flex flex-wrap items-center gap-2">
        {showPath === true ? (
          <span className="font-mono text-foreground"><bdi>{comment.path}</bdi></span>
        ) : null}
        <span data-testid={`comment-state-${comment.id}`} className="text-muted-foreground">{comment.state}</span>
        {anchorChip !== null ? (
          <Badge tone="info" testId={`comment-media-anchor-${comment.id}`} title={anchorChip.title} className="min-w-0 max-w-40 tabular-nums">
            <span className="truncate">{anchorChip.label}</span>
          </Badge>
        ) : lineChanged ? (
          <span className="text-muted-foreground">on a line that changed</span>
        ) : (
          <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
            {formatLineRange(comment.start_line, comment.end_line)}
          </span>
        )}
        {!editing ? (
          <div className="ml-auto flex items-center gap-1">
            {confirmingDelete && onDelete !== undefined ? (
              <>
                <span className="text-muted-foreground">Delete this comment?</span>
                <Button
                  type="button"
                  variant="destructive"
                  size="xs"
                  disabled={busy}
                  onClick={(): void => { run(() => onDelete(comment.id)); }}
                >
                  Delete
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  disabled={busy}
                  onClick={(): void => { setConfirmingDelete(false); setError(null); }}
                >
                  Cancel
                </Button>
              </>
            ) : (
              <>
                {onUpdate !== undefined ? (
                  <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={(): void => { setEditing(true); setError(null); }}>
                    Edit
                  </Button>
                ) : null}
                {onUpdate !== undefined && canResolve ? (
                  <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={(): void => { run(() => onUpdate(comment.id, { state: 'Resolved' })); }}>
                    Resolve
                  </Button>
                ) : null}
                {onUpdate !== undefined && canReopen ? (
                  <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={(): void => { run(() => onUpdate(comment.id, { state: 'Open' })); }}>
                    Reopen
                  </Button>
                ) : null}
                {onDelete !== undefined ? (
                  <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={(): void => { setConfirmingDelete(true); setError(null); }}>
                    Delete
                  </Button>
                ) : null}
              </>
            )}
          </div>
        ) : null}
      </div>

      {(lineChanged || showQuote === true) && comment.line_text.length > 0 ? (
        <pre
          data-testid={`comment-quote-${comment.id}`}
          className="mt-1.5 overflow-x-auto whitespace-pre rounded bg-muted px-2 py-1 font-mono text-[11px] leading-5 text-muted-foreground"
        >
          {comment.line_text}
        </pre>
      ) : null}

      {editing && onUpdate !== undefined ? (
        <InlineCommentComposer
          initialValue={comment.body}
          submitLabel="Save"
          ariaLabel="Edit comment"
          testId={`comment-editor-${comment.id}`}
          onSubmit={async (nextBody): Promise<void> => {
            await onUpdate(comment.id, { body: nextBody });
            setEditing(false);
          }}
          onCancel={(): void => { setEditing(false); }}
        />
      ) : (
        <TextWithPictures text={comment.body} pictureUrl={pictureUrl} className="mt-1 text-foreground" testId={`comment-body-${comment.id}`} />
      )}

      {answer !== null ? (
        <div data-testid={`comment-answer-${comment.id}`} className="mt-2 border-t border-border pt-1.5">
          <span className="text-[11px] text-muted-foreground">Developer</span>
          <TextWithPictures text={answer} pictureUrl={pictureUrl} className="mt-0.5 text-foreground" />
        </div>
      ) : null}

      {error !== null ? <p role="alert" className="mt-1 text-status-error">{error}</p> : null}
    </div>
  );
}
