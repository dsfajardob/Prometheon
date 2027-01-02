import type { ReactElement } from 'react';
import { cn } from './classNames';
import { useI18n } from './i18n';

const CAS_IMAGE = /^(?:cas:|\/api\/assets\/)([0-9a-f]{64})$/i;
const PICTURE_LINE = /^\s*!\[([^\]\n]*)\]\(([^)\s]+)\)\s*$/;

/**
 * The one rule for a picture address: only an image in the workspace's asset store (`cas:<hash>`
 * or `/api/assets/<hash>`, also under `apiBaseUrl`) loads. Its hash, or null for any other address.
 */
export function casPictureHash(src: string, apiBaseUrl = ''): string | null {
  const base = apiBaseUrl.replace(/\/+$/, '');
  const local = base.length > 0 && src.startsWith(`${base}/`) ? src.slice(base.length) : src;
  return CAS_IMAGE.exec(local)?.[1] ?? null;
}

export type PictureTextPart =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'picture'; readonly name: string; readonly hash: string };

/** Text split at its own lines that are a stored picture (`![name](cas:<hash>)`); any other line stays text. Pure. */
export function splitPictureLines(text: string): readonly PictureTextPart[] {
  const parts: PictureTextPart[] = [];
  let lines: string[] = [];
  const flush = (): void => {
    if (lines.length > 0) parts.push({ kind: 'text', text: lines.join('\n') });
    lines = [];
  };
  for (const line of text.split('\n')) {
    const match = PICTURE_LINE.exec(line);
    const hash = match === null ? null : casPictureHash(match[2] ?? '');
    if (match === null || hash === null) { lines.push(line); continue; }
    flush();
    parts.push({ kind: 'picture', name: match[1] ?? '', hash });
  }
  flush();
  return parts;
}

function Picture(props: { readonly name: string; readonly src: string }): ReactElement {
  return (
    <a href={props.src} target="_blank" rel="noopener noreferrer" className="block w-fit">
      <img src={props.src} alt={props.name} title={props.name} loading="lazy" className="max-h-40 max-w-full rounded-md border border-border" />
    </a>
  );
}

export interface TextWithPicturesProps {
  readonly text: string;
  /** A stored picture's address; null (no project here): the picture line stays text. */
  readonly pictureUrl: ((hash: string) => string) | null;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** A comment's or an answer's text with each stored picture line drawn as the picture. */
export function TextWithPictures(props: TextWithPicturesProps): ReactElement {
  const { pictureUrl } = props;
  const parts: readonly PictureTextPart[] = pictureUrl === null ? [{ kind: 'text', text: props.text }] : splitPictureLines(props.text);
  return (
    <div data-testid={props.testId} className={cn('flex flex-col gap-1', props.className)}>
      {parts.map((part, index) => (part.kind === 'text'
        ? <p key={String(index)} className="whitespace-pre-wrap break-words">{part.text}</p>
        : <Picture key={String(index)} name={part.name} src={pictureUrl?.(part.hash) ?? ''} />))}
    </div>
  );
}

/** The stored pictures a Markdown text names, as thumbnails (under a text field, which cannot draw them). */
export function PictureThumbnails(props: Omit<TextWithPicturesProps, 'className'>): ReactElement | null {
  const { pictureUrl } = props;
  const { t } = useI18n();
  if (pictureUrl === null) return null;
  const pictures = splitPictureLines(props.text).flatMap((part) => (part.kind === 'picture' ? [part] : []));
  if (pictures.length === 0) return null;
  return (
    <ul data-testid={props.testId} aria-label={t('ui.pictures.list')} className="flex flex-wrap gap-2">
      {pictures.map((picture, index) => <li key={`${picture.hash}-${String(index)}`}><Picture name={picture.name} src={pictureUrl(picture.hash)} /></li>)}
    </ul>
  );
}
