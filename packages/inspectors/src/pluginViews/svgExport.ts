import { triggerBlobDownload } from '@prometheon/ui';

const SVG_NS = 'http://www.w3.org/2000/svg';
const VAR_TOKEN_RE = /var\(\s*(--[a-zA-Z0-9_-]+)\s*(?:,[^)]*)?\)/g;
const PURE_VAR_RE = /^var\(\s*(--[a-zA-Z0-9_-]+)\s*(?:,[^)]*)?\)$/;
const PRESENTATION_ATTRS = ['fill', 'stroke', 'stop-color', 'color'] as const;

export interface SvgExportOptions {
  /** Semantic CSS custom property (e.g. `'--canvas'` or `'--card'`) for the exported background rect. */
  readonly backgroundToken?: string | undefined;
  /** Accessible `<title>` embedded into the exported SVG document. */
  readonly title?: string | undefined;
}

/** Converts an arbitrary title or summary into a safe ASCII `.svg` filename. */
export function sanitizeSvgFilename(stem: string, fallback: string): string {
  const clean = (raw: string): string =>
    raw
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 48);
  const slug = clean(stem) || clean(fallback) || 'export';
  return `prometheon-${slug}.svg`;
}

function collectCssVarTokens(root: Element, extraTokens: readonly string[]): readonly string[] {
  const tokens = new Set<string>(extraTokens);
  const scanValue = (value: string | null): void => {
    if (value === null || !value.includes('var(--')) return;
    VAR_TOKEN_RE.lastIndex = 0;
    for (let match = VAR_TOKEN_RE.exec(value); match !== null; match = VAR_TOKEN_RE.exec(value)) {
      const name = match[1];
      if (name !== undefined) tokens.add(name);
    }
  };
  const visit = (el: Element): void => {
    for (const attr of Array.from(el.attributes)) {
      scanValue(attr.value);
    }
    for (const child of Array.from(el.children)) {
      visit(child);
    }
  };
  visit(root);
  return [...tokens].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

function resolveComputedTokens(
  svg: SVGSVGElement,
  tokens: readonly string[],
): ReadonlyMap<string, string> {
  const out = new Map<string, string>();
  if (typeof window === 'undefined' || typeof window.getComputedStyle !== 'function') {
    return out;
  }
  const svgStyle = window.getComputedStyle(svg);
  const docStyle = typeof document !== 'undefined' && document.documentElement !== null
    ? window.getComputedStyle(document.documentElement)
    : null;
  for (const token of tokens) {
    const raw = svgStyle.getPropertyValue(token).trim() || docStyle?.getPropertyValue(token).trim() || '';
    if (raw !== '') {
      out.set(token, raw.replace(/<\/style/gi, ''));
    }
  }
  return out;
}

function parseViewBox(raw: string | null): { readonly x: number; readonly y: number; readonly width: number; readonly height: number } | null {
  if (raw === null) return null;
  const parts = raw.trim().split(/[\s,]+/).map((p) => Number(p));
  if (parts.length !== 4) return null;
  const [x, y, width, height] = parts;
  if (
    x === undefined || y === undefined || width === undefined || height === undefined ||
    !Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(width) || !Number.isFinite(height) ||
    width <= 0 || height <= 0
  ) {
    return null;
  }
  return { x, y, width, height };
}

function inlineResolvedPresentationAttrs(root: Element, resolved: ReadonlyMap<string, string>): void {
  if (resolved.size === 0) return;
  const visit = (el: Element): void => {
    for (const attrName of PRESENTATION_ATTRS) {
      const value = el.getAttribute(attrName);
      if (value === null) continue;
      const pure = PURE_VAR_RE.exec(value.trim());
      if (pure !== null && pure[1] !== undefined) {
        const mapped = resolved.get(pure[1]);
        if (mapped !== undefined && !mapped.includes('var(')) {
          el.setAttribute(attrName, mapped);
        }
      } else if (value.includes('var(--')) {
        const replaced = value.replace(VAR_TOKEN_RE, (whole, name: string) => {
          const mapped = resolved.get(name);
          return mapped !== undefined && !mapped.includes('var(') ? mapped : whole;
        });
        if (replaced !== value) {
          el.setAttribute(attrName, replaced);
        }
      }
    }
    for (const child of Array.from(el.children)) {
      visit(child);
    }
  };
  visit(root);
}

/**
 * Clones a rendered `<svg>` and produces a standalone XML SVG document with the live
 * theme's computed CSS custom properties embedded in `:root` and inlined onto presentation
 * attributes so the file opens cleanly in any SVG viewer or browser without external CSS.
 */
export function serializeThemedSvg(svg: SVGSVGElement, options?: SvgExportOptions): string {
  const cloneNode = svg.cloneNode(true);
  if (!(cloneNode instanceof Element)) return '';

  cloneNode.setAttribute('xmlns', SVG_NS);
  cloneNode.removeAttribute('class');

  const vb = parseViewBox(cloneNode.getAttribute('viewBox'));
  if (vb !== null) {
    if (!cloneNode.hasAttribute('width')) cloneNode.setAttribute('width', String(vb.width));
    if (!cloneNode.hasAttribute('height')) cloneNode.setAttribute('height', String(vb.height));
  }

  const bgToken = options?.backgroundToken;
  const extraTokens: string[] = ['--font-sans', '--font-mono', '--foreground'];
  if (bgToken !== undefined) extraTokens.push(bgToken);

  const tokens = collectCssVarTokens(cloneNode, extraTokens);
  const resolved = resolveComputedTokens(svg, tokens);

  const ownerDoc = svg.ownerDocument;
  const cssLines: string[] = [];
  if (resolved.size > 0) {
    const decls = [...resolved.entries()].map(([name, value]) => `  ${name}: ${value};`).join('\n');
    cssLines.push(`:root {\n${decls}\n}`);
  }
  const fontFamily = resolved.get('--font-sans') ?? 'system-ui, -apple-system, sans-serif';
  cssLines.push(`svg { font-family: ${fontFamily}; }`);

  const insertBeforeNode = cloneNode.firstChild;

  if (options?.title !== undefined && options.title.trim() !== '') {
    const titleEl = ownerDoc.createElementNS(SVG_NS, 'title');
    titleEl.textContent = options.title.trim();
    cloneNode.insertBefore(titleEl, insertBeforeNode);
  }

  const styleEl = ownerDoc.createElementNS(SVG_NS, 'style');
  styleEl.textContent = cssLines.join('\n');
  cloneNode.insertBefore(styleEl, insertBeforeNode);

  if (bgToken !== undefined && vb !== null) {
    const bgFill = resolved.get(bgToken) ?? `var(${bgToken})`;
    const bgRect = ownerDoc.createElementNS(SVG_NS, 'rect');
    bgRect.setAttribute('data-export-bg', 'true');
    bgRect.setAttribute('x', String(vb.x));
    bgRect.setAttribute('y', String(vb.y));
    bgRect.setAttribute('width', String(vb.width));
    bgRect.setAttribute('height', String(vb.height));
    bgRect.setAttribute('fill', bgFill);
    cloneNode.insertBefore(bgRect, insertBeforeNode);
  }

  inlineResolvedPresentationAttrs(cloneNode, resolved);

  const body = typeof XMLSerializer === 'function'
    ? new XMLSerializer().serializeToString(cloneNode)
    : cloneNode.outerHTML;
  return `<?xml version="1.0" encoding="UTF-8"?>\n${body}`;
}

/** Serializes a live `<svg>` element and initiates a client-side `.svg` file download. */
export function downloadThemedSvg(
  svg: SVGSVGElement | null,
  filenameStem: string,
  fallbackStem: string,
  options?: SvgExportOptions,
): boolean {
  if (svg === null) return false;
  const markup = serializeThemedSvg(svg, options);
  if (markup === '') return false;
  const blob = new Blob([markup], { type: 'image/svg+xml;charset=utf-8' });
  triggerBlobDownload(blob, sanitizeSvgFilename(filenameStem, fallbackStem));
  return true;
}
