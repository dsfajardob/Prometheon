import { useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { casPictureHash, cn, getLocale, part, translate } from '@prometheon/ui';
import { buildAssetUrl } from '../AssetAndDiffPanel';
import { MermaidDiagramBlock } from './MermaidDiagramBlock';

export interface MarkdownDocumentViewerProps {
  readonly markdown: string;
  /** The daemon's address, for images stored in the workspace's asset store. */
  readonly apiBaseUrl?: string | undefined;
  /** Text in a narrow panel (an inspector): no heading outline, smaller headings, no diagrams drawn. */
  readonly compact?: boolean | undefined;
  readonly testId?: string | undefined;
}

type MarkdownBlock =
  | { readonly kind: 'heading'; readonly level: number; readonly text: string; readonly id: string }
  | { readonly kind: 'code'; readonly lang: string; readonly text: string }
  | { readonly kind: 'table'; readonly header: readonly string[]; readonly rows: readonly (readonly string[])[] }
  | { readonly kind: 'list'; readonly ordered: boolean; readonly items: readonly string[] }
  | { readonly kind: 'paragraph'; readonly text: string };

const HEADING = /^(#{1,6})\s+(.*)$/;
const LIST_ITEM = /^\s*([-*+]|\d+[.)])\s+(.*)$/;
const FENCE = /^\s*```\s*([\w-]*)/;
const TABLE_ROW = /^\s*\|/;
const TABLE_RULE = /^\s*\|?\s*:?-{2,}/;
const INLINE = /(`[^`]+`)|(\*\*[^*]+\*\*)|(\*[^*]+\*|_[^_]+_)|!\[([^\]]*)\]\(([^)\s]+)\)|\[([^\]]+)\]\(([^)\s]+)\)/g;
const SAFE_LINK = /^(https?:|mailto:)/i;

function tableCells(line: string): string[] {
  return line.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((cell) => cell.trim());
}

function isBlockStart(lines: readonly string[], index: number): boolean {
  const line = lines[index] ?? '';
  return HEADING.test(line) || LIST_ITEM.test(line) || FENCE.test(line) || (TABLE_ROW.test(line) && TABLE_RULE.test(lines[index + 1] ?? ''));
}

/** Only an image in the workspace's asset store loads (`casPictureHash`, the one rule); any other address is refused. */
export function resolveImageSource(src: string, apiBaseUrl: string): string | null {
  const hash = casPictureHash(src, apiBaseUrl);
  return hash === null ? null : buildAssetUrl(apiBaseUrl, hash);
}

/** Splits markdown into headings, fenced code, lists and paragraphs. Pure; never produces HTML: a tag in prose is drawn as text. */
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
    } else if (FENCE.test(line)) {
      const lang = (FENCE.exec(line)?.[1] ?? '').toLowerCase();
      const body: string[] = [];
      index += 1;
      while (index < lines.length && !FENCE.test(lines[index] ?? '')) {
        body.push(lines[index] ?? '');
        index += 1;
      }
      index += 1;
      blocks.push({ kind: 'code', lang, text: body.join('\n') });
    } else if (TABLE_ROW.test(line) && TABLE_RULE.test(lines[index + 1] ?? '')) {
      const header = tableCells(line);
      const rows: string[][] = [];
      index += 2;
      while (index < lines.length && TABLE_ROW.test(lines[index] ?? '')) {
        rows.push(tableCells(lines[index] ?? ''));
        index += 1;
      }
      blocks.push({ kind: 'table', header, rows });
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
        if (next.trim().length === 0 || isBlockStart(lines, index)) {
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

function renderInline(text: string, apiBaseUrl: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(INLINE)) {
    const at = match.index;
    if (at > last) {
      nodes.push(text.slice(last, at));
    }
    const [whole, code, strong, em, alt, src, label, href] = match;
    const key = String(at);
    if (code !== undefined) {
      nodes.push(<code {...part('code')} key={key} className="rounded-sm bg-muted px-1 font-mono text-[0.9em]">{code.slice(1, -1)}</code>);
    } else if (strong !== undefined) {
      nodes.push(<strong key={key} className="font-semibold">{strong.slice(2, -2)}</strong>);
    } else if (em !== undefined) {
      nodes.push(<em key={key}>{em.slice(1, -1)}</em>);
    } else if (src !== undefined) {
      const url = resolveImageSource(src, apiBaseUrl);
      nodes.push(url !== null
        ? <img key={key} src={url} alt={alt ?? ''} className="my-2 max-w-full rounded-md" />
        : <span key={key} data-testid="markdown-blocked-image" className="text-muted-foreground">{translate(getLocale(), 'markdownDoc.imageBlocked', { src })}</span>);
    } else if (label !== undefined && href !== undefined && SAFE_LINK.test(href)) {
      nodes.push(
        <a {...part('link')} key={key} href={href} target="_blank" rel="noopener noreferrer" className="text-primary underline decoration-primary/40 underline-offset-2">
          {label}
        </a>,
      );
    } else {
      nodes.push(label !== undefined && href !== undefined ? `${label} (${href})` : whole);
    }
    last = at + whole.length;
  }
  if (last < text.length) {
    nodes.push(text.slice(last));
  }
  return nodes;
}

const HEADING_CLASS: readonly string[] = ['text-xl', 'text-lg', 'text-base', 'text-sm', 'text-sm', 'text-sm'];
const COMPACT_HEADING_CLASS: readonly string[] = ['text-base', 'text-sm', 'text-sm', 'text-sm', 'text-sm', 'text-sm'];

/** An expanded markdown document at reading width with a clickable heading outline. */
export function MarkdownDocumentViewer(props: MarkdownDocumentViewerProps): ReactElement {
  const apiBaseUrl = props.apiBaseUrl ?? '';
  const compact = props.compact === true;
  const inline = (text: string): ReactNode[] => renderInline(text, apiBaseUrl);
  const blocks = useMemo(() => parseMarkdownBlocks(props.markdown), [props.markdown]);
  const headings = compact ? [] : blocks.flatMap((block) => (block.kind === 'heading' ? [block] : []));
  const articleRef = useRef<HTMLElement | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);

  const jumpTo = (id: string): void => {
    setActiveId(id);
    articleRef.current?.querySelector(`[data-heading-id="${id}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  };

  return (
    <div data-testid={props.testId ?? 'markdown-document-viewer'} className={cn('flex', compact ? 'min-w-0' : 'gap-6')}>
      {headings.length > 0 ? (
        <nav aria-label={translate(getLocale(), 'markdownDoc.outline')} className="sticky top-0 w-40 shrink-0 space-y-0.5 self-start text-xs">
          {headings.map((heading) => (
            <button
              {...part('row')}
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
      <article ref={articleRef} className={cn('min-w-0 flex-1 text-sm text-foreground', compact ? 'space-y-2 leading-6 break-words' : 'max-w-[68ch] space-y-3 leading-7')}>
        {blocks.map((block, index) => {
          const key = String(index);
          switch (block.kind) {
            case 'heading':
              return (
                <h3 key={key} data-heading-id={block.id} className={cn('scroll-mt-4 font-semibold tracking-tight', compact ? 'pt-1' : 'pt-2', (compact ? COMPACT_HEADING_CLASS : HEADING_CLASS)[block.level - 1])}>
                  {inline(block.text)}
                </h3>
              );
            case 'code':
              if (block.lang === 'mermaid' && !compact) return <MermaidDiagramBlock key={key} source={block.text} />;
              return <pre {...part('code')} key={key} className={cn('overflow-auto rounded-md bg-muted font-mono leading-5', compact ? 'p-2 text-2xs' : 'p-3 text-xs')}>{block.text}</pre>;
            case 'list': {
              const items = block.items.map((item, itemIndex) => <li key={String(itemIndex)}>{inline(item)}</li>);
              return block.ordered
                ? <ol key={key} className="list-decimal space-y-1 pl-5">{items}</ol>
                : <ul key={key} className="list-disc space-y-1 pl-5">{items}</ul>;
            }
            case 'table':
              return (
                <div key={key} className="overflow-auto rounded-md border border-border">
                  <table className="w-full border-collapse text-left text-xs leading-5">
                    <thead className="bg-muted/40 text-muted-foreground">
                      <tr>{block.header.map((cell, cellIndex) => <th key={String(cellIndex)} scope="col" className="px-2.5 py-1.5 font-medium">{inline(cell)}</th>)}</tr>
                    </thead>
                    <tbody className="divide-y divide-border tabular-nums">
                      {block.rows.map((row, rowIndex) => (
                        <tr key={String(rowIndex)}>{row.map((cell, cellIndex) => <td key={String(cellIndex)} className="px-2.5 py-1.5 align-top">{inline(cell)}</td>)}</tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              );
            case 'paragraph':
              return <p key={key}>{inline(block.text)}</p>;
            default:
              return block satisfies never;
          }
        })}
      </article>
    </div>
  );
}
