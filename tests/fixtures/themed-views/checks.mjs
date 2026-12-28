// Pure WCAG 2.1 contrast math, CSS Color 4 parsers, browser inspection expressions, and
// evaluators for PLUGVIEW-03 (Spec §9.5: drawn, fits, reads >= 4.5:1, works, on-contract).
import { readFileSync } from 'node:fs';

/** Minimum WCAG 2.1 contrast ratio for text runs inside plugin views (Spec §9.5). */
export const MIN_TEXT_CONTRAST = 4.5;

/** Small sRGB 8-bit quantization epsilon so 4.50 OKLCH pairs don't false-fail at 4.49. */
export const CONTRAST_EPSILON = 0.02;

/** Minimum interactive control hit-target size in CSS pixels (Spec §9.5). */
export const MIN_CONTROL_SIZE_PX = 24;

/** Tolerance for sentinel/part transition-duration comparison (ms). */
export const PART_DURATION_TOLERANCE_MS = 0.5;

const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);

/**
 * Converts OKLCH (L in 0..1, C >= 0, H in degrees) to sRGB [0..255, 0..255, 0..255].
 * Uses Björn Ottosson's exact OKLab → linear sRGB matrices.
 */
export function oklchToSrgb(L, C, H) {
  const rad = (H * Math.PI) / 180;
  const a = C * Math.cos(rad);
  const b = C * Math.sin(rad);

  const lRoot = L + 0.3963377774 * a + 0.2158037573 * b;
  const mRoot = L - 0.1055613458 * a - 0.0638541728 * b;
  const sRoot = L - 0.0894841775 * a - 1.2914855480 * b;

  const l = lRoot * lRoot * lRoot;
  const m = mRoot * mRoot * mRoot;
  const s = sRoot * sRoot * sRoot;

  const linR = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
  const linG = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
  const linB = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;

  const encode = (c) => {
    const x = clamp01(c);
    const srgb = x <= 0.0031308 ? 12.92 * x : 1.055 * Math.pow(x, 1 / 2.4) - 0.055;
    return Math.round(clamp01(srgb) * 255);
  };
  return [encode(linR), encode(linG), encode(linB)];
}

/**
 * Parses a resolved CSS color string (`rgb(...)`, `rgba(...)`, `color(srgb ...)`, `oklch(...)`,
 * `transparent`) into `{ r, g, b, a }` (r/g/b in 0..255, a in 0..1), or `null` if unparseable.
 * @param {string | null | undefined} input
 * @returns {{ r: number, g: number, b: number, a: number } | null}
 */
export function parseCssColor(input) {
  if (typeof input !== 'string') return null;
  const s = input.trim().toLowerCase();
  if (s === '' || s === 'none') return null;
  if (s === 'transparent') return { r: 0, g: 0, b: 0, a: 0 };

  const parseAlpha = (raw) => {
    if (raw === undefined || raw === null || raw === '') return 1;
    const t = raw.trim();
    if (t.endsWith('%')) return clamp01(Number(t.slice(0, -1)) / 100);
    const n = Number(t);
    return Number.isFinite(n) ? clamp01(n) : 1;
  };

  // rgb(r, g, b[, a]) or rgb(r g b / a)
  const rgbMatch = /^rgba?\(\s*([^)]+)\s*\)$/.exec(s);
  if (rgbMatch) {
    const [rgbPart, alphaPart] = rgbMatch[1].split('/');
    const parts = rgbPart.trim().split(/[\s,]+/).filter(Boolean);
    if (parts.length < 3) return null;
    const chan = (tok) => (tok.endsWith('%') ? (Number(tok.slice(0, -1)) / 100) * 255 : Number(tok));
    const r = chan(parts[0]);
    const g = chan(parts[1]);
    const b = chan(parts[2]);
    const a = alphaPart !== undefined ? parseAlpha(alphaPart) : parts[3] !== undefined ? parseAlpha(parts[3]) : 1;
    if (![r, g, b, a].every(Number.isFinite)) return null;
    return {
      r: Math.max(0, Math.min(255, r)),
      g: Math.max(0, Math.min(255, g)),
      b: Math.max(0, Math.min(255, b)),
      a,
    };
  }

  // color(srgb r g b [/ a])
  const srgbMatch = /^color\(\s*srgb\s+([^)]+)\s*\)$/.exec(s);
  if (srgbMatch) {
    const [rgbPart, alphaPart] = srgbMatch[1].split('/');
    const parts = rgbPart.trim().split(/\s+/).filter(Boolean);
    if (parts.length < 3) return null;
    const r = Number(parts[0]) * 255;
    const g = Number(parts[1]) * 255;
    const b = Number(parts[2]) * 255;
    const a = parseAlpha(alphaPart);
    if (![r, g, b, a].every(Number.isFinite)) return null;
    return {
      r: Math.max(0, Math.min(255, r)),
      g: Math.max(0, Math.min(255, g)),
      b: Math.max(0, Math.min(255, b)),
      a,
    };
  }

  // oklch(L C H [/ a])
  const oklchMatch = /^oklch\(\s*([^)]+)\s*\)$/.exec(s);
  if (oklchMatch) {
    const [lchPart, alphaPart] = oklchMatch[1].split('/');
    const parts = lchPart.trim().split(/\s+/).filter(Boolean);
    if (parts.length < 3) return null;
    const L = parts[0].endsWith('%') ? Number(parts[0].slice(0, -1)) / 100 : Number(parts[0]);
    const C = parts[1].endsWith('%') ? (Number(parts[1].slice(0, -1)) / 100) * 0.4 : Number(parts[1]);
    const rawH = parts[2];
    const H = rawH === 'none'
      ? 0
      : rawH.endsWith('rad')
        ? (Number(rawH.slice(0, -3)) * 180) / Math.PI
        : rawH.endsWith('turn')
          ? Number(rawH.slice(0, -4)) * 360
          : rawH.endsWith('deg')
            ? Number(rawH.slice(0, -3))
            : Number(rawH);
    const a = parseAlpha(alphaPart);
    if (![L, C, H, a].every(Number.isFinite)) return null;
    const [r, g, b] = oklchToSrgb(L, C, H);
    return { r, g, b, a };
  }

  return null;
}

/**
 * Alpha-composites foreground `fg` over opaque (or semi-transparent) `bg` using Porter-Duff `source-over`.
 * @param {{ r: number, g: number, b: number, a: number }} fg
 * @param {{ r: number, g: number, b: number, a: number }} bg
 */
export function compositeOver(fg, bg) {
  const outA = fg.a + bg.a * (1 - fg.a);
  if (outA <= 0) return { r: 0, g: 0, b: 0, a: 0 };
  return {
    r: (fg.r * fg.a + bg.r * bg.a * (1 - fg.a)) / outA,
    g: (fg.g * fg.a + bg.g * bg.a * (1 - fg.a)) / outA,
    b: (fg.b * fg.a + bg.b * bg.a * (1 - fg.a)) / outA,
    a: outA,
  };
}

/**
 * Composites an ordered stack of background layers (from back-most to front-most) onto a fallback base.
 * @param {readonly { r: number, g: number, b: number, a: number }[]} layersBackToFront
 * @param {{ r: number, g: number, b: number, a: number }} fallbackBase
 */
export function resolvePaintedBackground(layersBackToFront, fallbackBase) {
  let acc = { ...fallbackBase, a: 1 };
  for (const layer of layersBackToFront) {
    if (!layer || layer.a <= 0) continue;
    acc = compositeOver(layer, acc);
  }
  return acc;
}

/**
 * Computes WCAG 2.1 relative luminance for an sRGB color (r/g/b in 0..255).
 * @param {{ r: number, g: number, b: number }} color
 */
export function relativeLuminance(color) {
  const lin = (c) => {
    const s = clamp01(c / 255);
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * lin(color.r) + 0.7152 * lin(color.g) + 0.0722 * lin(color.b);
}

/**
 * Computes WCAG 2.1 contrast ratio between foreground (composited over background if translucent)
 * and opaque background.
 * @param {{ r: number, g: number, b: number, a?: number }} fg
 * @param {{ r: number, g: number, b: number, a?: number }} bg
 */
export function contrastRatio(fg, bg) {
  const opaqueBg = { r: bg.r, g: bg.g, b: bg.b, a: 1 };
  const effectiveFg = (fg.a ?? 1) < 1 ? compositeOver({ r: fg.r, g: fg.g, b: fg.b, a: fg.a ?? 1 }, opaqueBg) : fg;
  const l1 = relativeLuminance(effectiveFg);
  const l2 = relativeLuminance(opaqueBg);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}

/**
 * Reads valid contract part names from `definitions/theme-contract.json`.
 * @param {string} contractPath
 * @returns {string[]}
 */
export function readContractPartNames(contractPath) {
  const contract = JSON.parse(readFileSync(contractPath, 'utf8'));
  return Object.keys(contract.parts ?? {}).sort();
}

/**
 * Parses a CSS `transitionDuration` string into milliseconds (first entry), or `null`.
 * @param {string | null | undefined} value
 * @returns {number | null}
 */
export function parseCssDurationMs(value) {
  if (typeof value !== 'string' || value.trim() === '') return null;
  const first = value.split(',')[0].trim();
  if (first.endsWith('ms')) {
    const n = Number(first.slice(0, -2));
    return Number.isFinite(n) ? n : null;
  }
  if (first.endsWith('s')) {
    const n = Number(first.slice(0, -1));
    return Number.isFinite(n) ? n * 1000 : null;
  }
  return null;
}

/**
 * Pure browser-side JS expression inspecting one rendered plugin surface (`[data-testid="plugin-surface-<id>"]`):
 * - Drawn check: error boundaries, loading state, load error, view body presence & geometry.
 * - Fit check: window horizontal overflow, slot horizontal overflow, cut text without ellipsis.
 * - Readability check: every visible enabled text run's foreground vs true painted background stack
 *   (via `elementsFromPoint` + DOM ancestor fallback, composited through alpha & opacity).
 * - Controls check: every visible enabled interactive control is >= 24x24px, is top element at its
 *   own center, takes focus, and visually shows focus when focused.
 * - Contract check: every `[data-part]` inside the surface, root CSS token propagation, locked check.
 *
 * @param {{
 *   surfaceId: string,
 *   slot: string,
 *   viewKind: string,
 *   expectNonEmpty: boolean,
 *   expectedPackId: string,
 *   expectErrorNotice?: boolean,
 * }} params
 */
export function collectSurfaceSnapshotExpr(params) {
  return `(() => {
    const surfaceId = ${JSON.stringify(params.surfaceId)};
    const slot = ${JSON.stringify(params.slot)};
    const viewKind = ${JSON.stringify(params.viewKind)};
    const expectNonEmpty = ${JSON.stringify(params.expectNonEmpty)};
    const expectedPackId = ${JSON.stringify(params.expectedPackId)};
    const expectErrorNotice = ${JSON.stringify(Boolean(params.expectErrorNotice))};

    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const docScrollWidth = document.documentElement.scrollWidth;

    const surface = document.querySelector('[data-testid="plugin-surface-' + surfaceId + '"]');
    const errorBoundaries = [...document.querySelectorAll('[data-testid*="error-boundary"], [data-testid="error-boundary"]')]
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && /something went wrong|unexpected error|crashed/i.test(el.textContent || '');
      })
      .map((el) => (el.textContent || '').trim().slice(0, 140));

    if (!surface) {
      return {
        surfaceId, slot, viewKind, found: false,
        errorBoundaries, viewportWidth: vw, viewportHeight: vh, docScrollWidth,
      };
    }

    // Bring surface into view so elementsFromPoint and bounding rects are accurate.
    surface.scrollIntoView({ block: 'start', inline: 'nearest' });

    const slotContainer =
      surface.closest('[data-testid="plugin-page"]')
      || surface.closest('[data-part="plugin-surface"][data-slot]')
      || surface.parentElement
      || surface;

    const surfaceRect = surface.getBoundingClientRect();
    const slotRect = slotContainer.getBoundingClientRect();

    // Check view body presence & geometry.
    const viewBody = surface.querySelector('[data-testid^="plugin-view-"]');
    const viewBodyRect = viewBody ? viewBody.getBoundingClientRect() : null;
    const statusNoticeEl = surface.querySelector('[role="status"]');
    const statusNoticeText = statusNoticeEl ? (statusNoticeEl.textContent || '').trim() : null;
    const loadErrorEl = [...surface.querySelectorAll('p.text-status-error')].find((p) => !p.closest('[role="status"]'));
    const loadErrorText = loadErrorEl ? (loadErrorEl.textContent || '').trim() : null;

    const labelOf = (el) =>
      el.dataset?.testid
      || (el.tagName.toLowerCase()
        + (el.getAttribute('data-part') ? '[part=' + el.getAttribute('data-part') + ']' : '')
        + (el.getAttribute('aria-label') ? '[' + el.getAttribute('aria-label').slice(0, 24) + ']' : ''));

    const isHidden = (el) => {
      if (!el || el.nodeType !== 1) return true;
      if (el.closest('[aria-hidden="true"], [hidden], .sr-only')) return true;
      const cs = getComputedStyle(el);
      return cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0;
    };

    // Canvas-assisted color resolver to handle rgb/rgba/oklch/color(srgb)/display-p3 identically to Chromium's renderer.
    const probeCanvas = document.createElement('canvas');
    probeCanvas.width = 1;
    probeCanvas.height = 1;
    const probeCtx = probeCanvas.getContext('2d', { willReadFrequently: true, colorSpace: 'srgb' });
    const colorCache = new Map();
    const resolveColor = (raw) => {
      if (!raw || raw === 'none' || raw === 'transparent') return { r: 0, g: 0, b: 0, a: 0 };
      if (colorCache.has(raw)) return colorCache.get(raw);
      // Fast path for rgba(r, g, b, a) with exact alpha preservation.
      const m = /^rgba?\\(\\s*([\\d.]+)\\s*,\\s*([\\d.]+)\\s*,\\s*([\\d.]+)(?:\\s*,\\s*([\\d.]+))?\\s*\\)$/.exec(raw);
      if (m) {
        const res = { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]), a: m[4] === undefined ? 1 : Number(m[4]) };
        colorCache.set(raw, res);
        return res;
      }
      if (!probeCtx) return { r: 0, g: 0, b: 0, a: 0 };
      probeCtx.clearRect(0, 0, 1, 1);
      probeCtx.fillStyle = 'rgba(0, 0, 0, 0)';
      probeCtx.fillStyle = raw;
      probeCtx.fillRect(0, 0, 1, 1);
      const d = probeCtx.getImageData(0, 0, 1, 1).data;
      const res = { r: d[0], g: d[1], b: d[2], a: d[3] / 255 };
      colorCache.set(raw, res);
      return res;
    };

    const isDark = document.documentElement.classList.contains('dark');
    const fallbackBase = isDark ? { r: 18, g: 18, b: 20, a: 1 } : { r: 255, g: 255, b: 255, a: 1 };

    const composite = (fg, bg) => {
      const outA = fg.a + bg.a * (1 - fg.a);
      if (outA <= 0) return { r: 0, g: 0, b: 0, a: 0 };
      return {
        r: (fg.r * fg.a + bg.r * bg.a * (1 - fg.a)) / outA,
        g: (fg.g * fg.a + bg.g * bg.a * (1 - fg.a)) / outA,
        b: (fg.b * fg.a + bg.b * bg.a * (1 - fg.a)) / outA,
        a: outA,
      };
    };

    const effectiveOpacityOf = (el) => {
      let op = 1;
      let cur = el;
      while (cur && cur.nodeType === 1) {
        op *= Number(getComputedStyle(cur).opacity || '1');
        cur = cur.parentElement;
      }
      return op;
    };

    const paintedBackgroundBehind = (el, cx, cy) => {
      // Gather visual stack at (cx, cy) when inside viewport; fall back to DOM ancestors if offscreen.
      let stack = [];
      if (cx >= 0 && cx < vw && cy >= 0 && cy < vh) {
        const hit = document.elementsFromPoint(cx, cy);
        const idx = hit.indexOf(el);
        if (idx >= 0) {
          stack = hit.slice(idx); // front-most (el) to back-most (html)
        }
      }
      if (stack.length === 0) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          stack.push(cur);
          cur = cur.parentElement;
        }
      }
      // Walk from back-most to front-most, compositing each element's backgroundColor scaled by its opacity.
      let acc = { ...fallbackBase };
      for (let i = stack.length - 1; i >= 0; i -= 1) {
        const node = stack[i];
        const cs = getComputedStyle(node);
        const bg = resolveColor(cs.backgroundColor);
        const op = Number(cs.opacity || '1');
        if (bg.a * op > 0.001) {
          acc = composite({ r: bg.r, g: bg.g, b: bg.b, a: bg.a * op }, acc);
        }
      }
      return acc;
    };

    // --- Overflow & clipping checks inside the surface ---
    const slotOverflow = [];
    const clippedText = [];

    const hasHorizontalScrollAncestor = (el) => {
      let cur = el.parentElement;
      while (cur && cur !== slotContainer && cur !== document.body) {
        const cs = getComputedStyle(cur);
        if (/(auto|scroll)/.test(cs.overflowX)) return true;
        cur = cur.parentElement;
      }
      const scs = getComputedStyle(slotContainer);
      return /(auto|scroll)/.test(scs.overflowX);
    };

    const slotAllowsScrollX = /(auto|scroll)/.test(getComputedStyle(slotContainer).overflowX);
    if (!slotAllowsScrollX && surfaceRect.right > slotRect.right + 2) {
      slotOverflow.push({
        label: labelOf(surface),
        right: Math.round(surfaceRect.right),
        slotRight: Math.round(slotRect.right),
        scrollWidth: Math.round(surface.scrollWidth),
        clientWidth: Math.round(surface.clientWidth),
      });
    }

    for (const el of surface.querySelectorAll('*')) {
      if (isHidden(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) continue;
      const cs = getComputedStyle(el);

      // Horizontal overflow beyond the slot container (skipping elements inside dedicated horizontal scrollers).
      const inScroller = hasHorizontalScrollAncestor(el) || /(auto|scroll)/.test(cs.overflowX);
      if (!inScroller && r.right > slotRect.right + 2) {
        slotOverflow.push({
          label: labelOf(el),
          right: Math.round(r.right),
          slotRight: Math.round(slotRect.right),
          text: (el.textContent || '').trim().slice(0, 48),
        });
      }

      const hasDirectText = [...el.childNodes].some((n) => n.nodeType === 3 && (n.nodeValue || '').trim().length > 0);
      const clipsX = cs.overflowX === 'hidden' || cs.overflowX === 'clip';
      if (hasDirectText && el.scrollWidth > el.clientWidth + 2) {
        if (clipsX) {
          // Cut text without ellipsis on hidden/clip boxes.
          if (cs.textOverflow !== 'ellipsis') {
            clippedText.push({
              label: labelOf(el),
              scrollWidth: Math.round(el.scrollWidth),
              clientWidth: Math.round(el.clientWidth),
              text: (el.textContent || '').trim().slice(0, 48),
            });
          }
        } else if (!inScroller && r.left + el.scrollWidth > slotRect.right + 2) {
          // Unbroken text overflowing its own box and the slot container (without false-firing on decorative ::before/::after outsets).
          slotOverflow.push({
            label: labelOf(el) + ':textOverflow',
            right: Math.round(r.left + el.scrollWidth),
            slotRight: Math.round(slotRect.right),
            text: (el.textContent || '').trim().slice(0, 48),
          });
        }
      }
    }

    // --- Text contrast checks (every visible, enabled text run inside the surface) ---
    const textSamples = [];
    const seenBuckets = new Set();
    const walker = document.createTreeWalker(surface, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const txt = (node.nodeValue || '').trim();
      if (!txt) continue;
      const el = node.parentElement;
      if (!el || isHidden(el)) continue;
      if (el.closest(':disabled, [aria-disabled="true"]')) continue;

      const range = document.createRange();
      range.selectNodeContents(node);
      const r = range.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) continue;

      // Scroll element into viewport if needed so elementsFromPoint hits the real visual stack.
      if (r.top < 0 || r.bottom > vh || r.left < 0 || r.right > vw) {
        el.scrollIntoView({ block: 'center', inline: 'nearest' });
      }
      const r2 = range.getBoundingClientRect();
      const cx = Math.min(vw - 2, Math.max(1, r2.left + Math.min(r2.width, 40) / 2));
      const cy = Math.min(vh - 2, Math.max(1, r2.top + r2.height / 2));

      const cs = getComputedStyle(el);
      const fgRaw = resolveColor(cs.color);
      const effOp = effectiveOpacityOf(el);
      const fg = { r: fgRaw.r, g: fgRaw.g, b: fgRaw.b, a: fgRaw.a * effOp };
      const bg = paintedBackgroundBehind(el, cx, cy);
      const bucketKey = [labelOf(el), cs.color, Math.round(bg.r), Math.round(bg.g), Math.round(bg.b), Math.round(effOp * 100)].join('|');
      if (seenBuckets.has(bucketKey)) continue;
      seenBuckets.add(bucketKey);

      textSamples.push({
        label: labelOf(el),
        text: txt.slice(0, 48),
        fg,
        bg,
        fontSizePx: parseFloat(cs.fontSize || '14'),
      });
    }

    // --- Interactive controls checks (size >= 24x24, top element at center, takes & shows focus) ---
    const interactiveSel = 'button:not(:disabled), a[href], [role="tab"], [role="button"]:not([aria-disabled="true"]), input:not([type="hidden"]):not(:disabled), select:not(:disabled), textarea:not(:disabled)';
    const controls = [];
    for (const el of surface.querySelectorAll(interactiveSel)) {
      if (isHidden(el)) continue;
      el.scrollIntoView({ block: 'center', inline: 'nearest' });
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) continue;

      const cx = Math.round(r.left + r.width / 2);
      const cy = Math.round(r.top + r.height / 2);
      const topEl = (cx >= 0 && cx < vw && cy >= 0 && cy < vh) ? document.elementFromPoint(cx, cy) : null;
      const isTop = Boolean(topEl && (el.contains(topEl) || topEl === el));
      const coveredBy = isTop ? null : (topEl ? labelOf(topEl) : 'outside-viewport');

      // Blur first if already focused (e.g. dialog initial focus) so beforeSnap captures the true unfocused look.
      if (document.activeElement === el) el.blur();
      const beforeCs = getComputedStyle(el);
      const beforeSnap = {
        outline: beforeCs.outlineStyle + ':' + beforeCs.outlineWidth + ':' + beforeCs.outlineColor,
        boxShadow: beforeCs.boxShadow,
        borderColor: beforeCs.borderTopColor,
        backgroundColor: beforeCs.backgroundColor,
      };
      // Focus the control (keyboard focus modality is primed by the driver before calling).
      try { el.focus({ focusVisible: true, preventScroll: true }); } catch { el.focus({ preventScroll: true }); }
      const tookFocus = document.activeElement === el;
      const afterCs = getComputedStyle(el);
      const hasOutline = afterCs.outlineStyle !== 'none' && parseFloat(afterCs.outlineWidth || '0') > 0;
      const hasRingShadow = afterCs.boxShadow !== 'none' && afterCs.boxShadow !== '' && afterCs.boxShadow !== beforeSnap.boxShadow;
      const visualChange =
        afterCs.outlineStyle + ':' + afterCs.outlineWidth + ':' + afterCs.outlineColor !== beforeSnap.outline
        || afterCs.boxShadow !== beforeSnap.boxShadow
        || afterCs.borderTopColor !== beforeSnap.borderColor
        || afterCs.backgroundColor !== beforeSnap.backgroundColor;
      const showsFocus = tookFocus && (hasOutline || hasRingShadow || visualChange);
      if (tookFocus) el.blur();

      controls.push({
        label: labelOf(el),
        width: Number(r.width.toFixed(1)),
        height: Number(r.height.toFixed(1)),
        isTop,
        coveredBy,
        tookFocus,
        showsFocus,
      });
    }

    // --- Contract parts & theme token propagation check ---
    const rootStyle = getComputedStyle(document.documentElement);
    const surfStyle = getComputedStyle(surface);
    const tokenNames = ['--foreground', '--background', '--card', '--border', '--primary'];
    const tokenMismatches = [];
    for (const tok of tokenNames) {
      const rv = rootStyle.getPropertyValue(tok).trim();
      const sv = surfStyle.getPropertyValue(tok).trim();
      if (rv && sv && rv !== sv) {
        tokenMismatches.push({ token: tok, root: rv, surface: sv });
      }
    }

    const partsObserved = {};
    const collectPart = (el) => {
      const name = el.getAttribute('data-part');
      if (!name) return;
      const cs = getComputedStyle(el);
      if (!partsObserved[name]) partsObserved[name] = { count: 0, durations: [] };
      partsObserved[name].count += 1;
      if (!partsObserved[name].durations.includes(cs.transitionDuration)) {
        partsObserved[name].durations.push(cs.transitionDuration);
      }
    };
    collectPart(surface);
    for (const el of surface.querySelectorAll('[data-part]')) {
      if (el.closest('[data-protected]')) continue;
      collectPart(el);
    }

    const insideLocked = Boolean(surface.closest('[data-protected="locked"]'));
    const htmlThemePack = document.documentElement.dataset.themePack || 'base';

    return {
      surfaceId,
      slot,
      viewKind,
      found: true,
      expectNonEmpty,
      expectErrorNotice,
      expectedPackId,
      htmlThemePack,
      insideLocked,
      errorBoundaries,
      viewportWidth: vw,
      viewportHeight: vh,
      docScrollWidth,
      surfaceRect: { width: Math.round(surfaceRect.width), height: Math.round(surfaceRect.height) },
      viewBodyFound: Boolean(viewBody),
      viewBodyRect: viewBodyRect ? { width: Math.round(viewBodyRect.width), height: Math.round(viewBodyRect.height) } : null,
      loadErrorText,
      statusNoticeText,
      slotOverflow: slotOverflow.slice(0, 12),
      clippedText: clippedText.slice(0, 12),
      textSamples,
      controls,
      partsObserved,
      tokenMismatches,
    };
  })()`;
}

/**
 * Pure evaluator for one surface snapshot produced by `collectSurfaceSnapshotExpr`.
 * Checks all five §9.5 guarantees: drawn, fits, reads (>= 4.5:1), works, and on-contract.
 *
 * @param {Record<string, any>} snapshot
 * @param {{
 *   validParts: ReadonlySet<string>,
 *   expectedDurations?: Record<string, number>,
 * }} contractCtx
 */
export function evaluateSurfaceSnapshot(snapshot, contractCtx) {
  const failures = [];
  const { validParts, expectedDurations = {} } = contractCtx;

  // 1. Drawn
  if (!snapshot || !snapshot.found) {
    failures.push({ category: 'drawn', message: `surface "${snapshot?.surfaceId ?? 'unknown'}" not found in slot ${snapshot?.slot ?? 'unknown'}` });
    return { passed: false, failures, metrics: { textChecked: 0, minContrast: null, controlsChecked: 0, partsCount: 0 } };
  }
  if ((snapshot.errorBoundaries ?? []).length > 0) {
    failures.push({ category: 'drawn', message: `error boundary rendered: ${snapshot.errorBoundaries[0]}` });
  }
  if (snapshot.loadErrorText) {
    failures.push({ category: 'drawn', message: `surface load error: ${snapshot.loadErrorText}` });
  }
  if (!snapshot.viewBodyFound) {
    failures.push({ category: 'drawn', message: `view body missing for ${snapshot.surfaceId} (${snapshot.viewKind})` });
  } else if (snapshot.expectNonEmpty && (!snapshot.viewBodyRect || snapshot.viewBodyRect.width <= 0 || snapshot.viewBodyRect.height <= 0)) {
    failures.push({
      category: 'drawn',
      message: `empty box rendered for populated view ${snapshot.surfaceId} (${snapshot.viewBodyRect?.width ?? 0}x${snapshot.viewBodyRect?.height ?? 0})`,
    });
  }
  if (snapshot.expectErrorNotice && (!snapshot.statusNoticeText || snapshot.statusNoticeText.length === 0)) {
    failures.push({ category: 'error-state', message: `expected error notice ([role="status"]) on ${snapshot.surfaceId}, found none` });
  }

  // 2. Fits (overflow & clipping)
  if (snapshot.docScrollWidth > snapshot.viewportWidth + 1) {
    failures.push({
      category: 'fits',
      message: `window horizontal overflow: scrollWidth ${snapshot.docScrollWidth} > viewport ${snapshot.viewportWidth}`,
    });
  }
  for (const ov of snapshot.slotOverflow ?? []) {
    failures.push({
      category: 'fits',
      message: `slot overflow on ${ov.label}: right ${ov.right} > slotRight ${ov.slotRight}${ov.text ? ` ("${ov.text}")` : ''}`,
    });
  }
  for (const clip of snapshot.clippedText ?? []) {
    failures.push({
      category: 'fits',
      message: `text cut without ellipsis on ${clip.label}: scrollWidth ${clip.scrollWidth} > clientWidth ${clip.clientWidth} ("${clip.text}")`,
    });
  }

  // 3. Reads (>= 4.5:1 WCAG contrast)
  let minContrast = null;
  const contrastFailures = [];
  for (const sample of snapshot.textSamples ?? []) {
    const ratio = contrastRatio(sample.fg, sample.bg);
    if (minContrast === null || ratio < minContrast) minContrast = ratio;
    if (ratio < MIN_TEXT_CONTRAST - CONTRAST_EPSILON) {
      contrastFailures.push({
        label: sample.label,
        text: sample.text,
        ratio: Number(ratio.toFixed(2)),
        fg: sample.fg,
        bg: sample.bg,
      });
    }
  }
  for (const cf of contrastFailures.slice(0, 8)) {
    failures.push({
      category: 'reads',
      message: `low contrast ${cf.ratio}:1 (< ${MIN_TEXT_CONTRAST}:1) on ${cf.label} ("${cf.text}")`,
    });
  }

  // 4. Works (controls >= 24x24, top element at center, focusable & shows focus)
  for (const ctrl of snapshot.controls ?? []) {
    if (ctrl.width < MIN_CONTROL_SIZE_PX - 0.5 || ctrl.height < MIN_CONTROL_SIZE_PX - 0.5) {
      failures.push({
        category: 'works',
        message: `control under 24x24 on ${ctrl.label}: ${ctrl.width}x${ctrl.height}`,
      });
    }
    if (!ctrl.isTop) {
      failures.push({
        category: 'works',
        message: `control ${ctrl.label} is covered at its center by ${ctrl.coveredBy ?? 'another element'}`,
      });
    }
    if (!ctrl.tookFocus) {
      failures.push({ category: 'works', message: `control ${ctrl.label} did not take focus` });
    } else if (!ctrl.showsFocus) {
      failures.push({ category: 'works', message: `control ${ctrl.label} shows no visible focus indicator` });
    }
  }

  // 5. On the contract
  if (snapshot.insideLocked) {
    failures.push({ category: 'contract', message: `plugin surface ${snapshot.surfaceId} is inside [data-protected="locked"]` });
  }
  const expectedPack = snapshot.expectedPackId || 'base';
  if (expectedPack !== 'base' && snapshot.htmlThemePack !== expectedPack) {
    failures.push({
      category: 'contract',
      message: `expected active theme pack "${expectedPack}", page has "${snapshot.htmlThemePack}"`,
    });
  }
  if (!snapshot.partsObserved?.['plugin-surface']) {
    failures.push({ category: 'contract', message: `surface ${snapshot.surfaceId} is missing data-part="plugin-surface"` });
  }
  for (const tm of snapshot.tokenMismatches ?? []) {
    failures.push({
      category: 'contract',
      message: `theme token ${tm.token} drifted on surface (${tm.surface} != root ${tm.root})`,
    });
  }
  for (const [partName, obs] of Object.entries(snapshot.partsObserved ?? {})) {
    if (!validParts.has(partName)) {
      failures.push({ category: 'contract', message: `unknown data-part "${partName}" not in theme-contract.json` });
      continue;
    }
    const expectedMs = expectedDurations[partName];
    if (typeof expectedMs === 'number') {
      const parsed = (obs.durations ?? []).map(parseCssDurationMs).filter((n) => n !== null);
      const matched = parsed.some((ms) => Math.abs(ms - expectedMs) <= PART_DURATION_TOLERANCE_MS);
      if (!matched) {
        failures.push({
          category: 'contract',
          message: `part "${partName}" did not receive theme transition-duration ${expectedMs}ms (got ${(obs.durations ?? []).join(', ') || 'none'})`,
        });
      }
    }
  }

  return {
    passed: failures.length === 0,
    failures,
    metrics: {
      textChecked: (snapshot.textSamples ?? []).length,
      minContrast: minContrast === null ? null : Number(minContrast.toFixed(2)),
      controlsChecked: (snapshot.controls ?? []).length,
      partsCount: Object.keys(snapshot.partsObserved ?? {}).length,
    },
  };
}
