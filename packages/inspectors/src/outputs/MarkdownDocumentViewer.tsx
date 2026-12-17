import { useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { cn } from '@prometheon/ui';

export interface MarkdownDocumentViewerProps {
  readonly markdown: string;
}

type MarkdownBlock =
  | { readonly kind: 'heading'; readonly level: number; readonly text: string; readonly id: string }
  | { readonly kind: 'code'; readonly text: string }
  | { readonly kind: 'list'; readonly ordered: boolean; readonly items: readonly string[] }
  | { readonly kind: 'paragraph'; readonly text: string };

const HEADING = /^(#{1,6})\s+(.*)$/;
const LIST_ITEM = /^\s*([-*+]|\d+[.)])\s+(.*)$/;
const INLINE = /(`[^`]+`)|(\*\*[^*]+\*\*)|(\*[^*]+\*|_[^_]+_)|\[([^\]]+)\]\(([^)\s]+)\)/g;
const SAFE_LINK = /^(https?:|mailto:)/i;

/** Splits markdown into headings, fenced code, lists and paragraphs. Pure; never produces HTML. */
export function parseMarkdownBlocks(markdown: string): readonly MarkdownBlock[] {
  const blocks: MarkdownBlock[] = [];
  const usedIds = new Map<string, number>();
  const lines = markdown.split(/\r?\n/);
  let index = 0;
  while (index < lines.length) {
    const line = lines[index] ?? '';
    const heading = HEADING.exec(line);
    if (line.trim().length === 0) {
      index += 1;
    } else if (line.trimStart().startsWith('```')) {
      const body: string[] = [];
      index += 1;
      while (index < lines.length && !(lines[index] ?? '').trimStart().startsWith('```')) {
        body.push(lines[index] ?? '');
        index += 1;
      }
      index += 1;
      blocks.push({ kind: 'code', text: body.join('\n') });
    } else if (heading !== null) {
      const text = (heading[2] ?? '').trim();
      const base = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'section';
      const seen = usedIds.get(base) ?? 0;
      usedIds.set(base, seen + 1);
      blocks.push({ kind: 'heading', level: (heading[1] ?? '#').length, text, id: seen === 0 ? base : `${base}-${String(seen)}` });
      index += 1;
    } else if (LIST_ITEM.test(line)) {
      const ordered = /^\s*\d/.test(line);
      const items: string[] = [];
      let item = LIST_ITEM.exec(lines[index] ?? '');
      while (item !== null) {
        items.push(item[2] ?? '');
        index += 1;
        item = LIST_ITEM.exec(lines[index] ?? '');
      }
      blocks.push({ kind: 'list', ordered, items });
    } else {
      const body: string[] = [];
      while (index < lines.length) {
        const next = lines[index] ?? '';
        if (next.trim().length === 0 || HEADING.test(next) || LIST_ITEM.test(next) || next.trimStart().startsWith('```')) {
          break;
        }
        body.push(next.trim());
        index += 1;
      }
      blocks.push({ kind: 'paragraph', text: body.join(' ') });
    }
  }
  return blocks;
}

function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(INLINE)) {
    const at = match.index;
    if (at > last) {
      nodes.push(text.slice(last, at));
    }
    const [whole, code, strong, em, label, href] = match;
    const key = String(at);
    if (code !== undefined) {
      nodes.push(<code key={key} className="rounded-sm bg-muted px-1 font-mono text-[0.9em]">{code.slice(1, -1)}</code>);
    } else if (strong !== undefined) {
      nodes.push(<strong key={key} className="font-semibold">{strong.slice(2, -2)}</strong>);
    } else if (em !== undefined) {
      nodes.push(<em key={key}>{em.slice(1, -1)}</em>);
    } else if (label !== undefined && href !== undefined && SAFE_LINK.test(href)) {
      nodes.push(
        <a key={key} href={href} target="_blank" rel="noopener noreferrer" className="text-primary underline decoration-primary/40 underline-offset-2">
          {label}
        </a>,
      );
    } else {
      nodes.push(label ?? whole);
    }
    last = at + whole.length;
  }
  if (last < text.length) {
    nodes.push(text.slice(last));
  }
  return nodes;
}

const HEADING_CLASS: readonly string[] = ['text-xl', 'text-lg', 'text-base', 'text-sm', 'text-sm', 'text-sm'];

/** An expanded markdown document at reading width with a clickable heading outline. */
export function MarkdownDocumentViewer(props: MarkdownDocumentViewerProps): ReactElement {
  const blocks = useMemo(() => parseMarkdownBlocks(props.markdown), [props.markdown]);
  const headings = blocks.flatMap((block) => (block.kind === 'heading' ? [block] : []));
  const articleRef = useRef<HTMLElement | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);

  const jumpTo = (id: string): void => {
    setActiveId(id);
    articleRef.current?.querySelector(`[data-heading-id="${id}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  };

  return (
    <div data-testid="markdown-document-viewer" className="flex gap-6">
      {headings.length > 0 ? (
        <nav aria-label="Outline" className="sticky top-0 w-40 shrink-0 space-y-0.5 self-start text-xs">
          {headings.map((heading) => (
            <button
              key={heading.id}
              type="button"
              data-testid={`markdown-outline-${heading.id}`}
              data-active={activeId === heading.id ? 'true' : 'false'}
              onClick={() => { jumpTo(heading.id); }}
              style={{ paddingLeft: `${String((heading.level - 1) * 8)}px` }}
              className={cn(
                'block w-full truncate rounded-sm py-0.5 text-left transition-colors hover:text-foreground',
                activeId === heading.id ? 'text-foreground' : 'text-muted-foreground',
              )}
            >
              {heading.text}
            </button>
          ))}
        </nav>
      ) : null}
      <article ref={articleRef} className="min-w-0 max-w-[68ch] flex-1 space-y-3 text-sm leading-7 text-foreground">
        {blocks.map((block, index) => {
          const key = String(index);
          switch (block.kind) {
            case 'heading':
              return (
                <h3 key={key} data-heading-id={block.id} className={cn('scroll-mt-4 pt-2 font-semibold tracking-tight', HEADING_CLASS[block.level - 1])}>
                  {renderInline(block.text)}
                </h3>
              );
            case 'code':
              return <pre key={key} className="overflow-auto rounded-md bg-muted p-3 font-mono text-xs leading-5">{block.text}</pre>;
            case 'list': {
              const items = block.items.map((item, itemIndex) => <li key={String(itemIndex)}>{renderInline(item)}</li>);
              return block.ordered
                ? <ol key={key} className="list-decimal space-y-1 pl-5">{items}</ol>
                : <ul key={key} className="list-disc space-y-1 pl-5">{items}</ul>;
            }
            case 'paragraph':
              return <p key={key}>{renderInline(block.text)}</p>;
            default:
              return block satisfies never;
          }
        })}
      </article>
    </div>
  );
}
