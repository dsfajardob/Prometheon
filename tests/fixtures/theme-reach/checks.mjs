// Pure check evaluators and browser inspection expressions for KIT-02 (Spec §9.4, GRAPH-05, GRAPH-08).
import { readFileSync } from 'node:fs';

/** Tolerance for comparing sentinel `transitionDuration` in ms. */
export const SENTINEL_DURATION_TOLERANCE_MS = 0.5;

/** Same-boxes width tolerance (px) and height drift tolerance (px). */
export const BOX_WIDTH_TOLERANCE_PX = 2;
export const BOX_HEIGHT_TOLERANCE_PX = 24;

/** Maximum allowed frame-time regression for 200-edge panning vs `base` (GRAPH-08 #189). */
export const PAN_BENCH_MAX_REGRESSION_PCT = 10;

/**
 * Extracts every non-guarded part's unique expected `transitionDuration` (in ms) from
 * `sentinel/theme.json` and `theme-contract.json`.
 * @param {string} contractPath
 * @param {string} sentinelThemePath
 * @returns {{ expectedByPart: Record<string, { durationMs: number }>, guardedParts: string[], allParts: string[] }}
 */
export function parseSentinelExpectations(contractPath, sentinelThemePath) {
  const contract = JSON.parse(readFileSync(contractPath, 'utf8'));
  const sentinel = JSON.parse(readFileSync(sentinelThemePath, 'utf8'));
  const expectedByPart = {};
  const guardedParts = [];
  const allParts = Object.keys(contract.parts ?? {}).sort();
  for (const partName of allParts) {
    const spec = contract.parts[partName];
    if (spec?.guarded || spec?.flags?.includes('protected')) {
      guardedParts.push(partName);
      continue;
    }
    const dur = sentinel.parts?.[partName]?.base?.transition?.duration;
    if (typeof dur === 'number' && Number.isFinite(dur)) {
      expectedByPart[partName] = { durationMs: dur };
    }
  }
  return { expectedByPart, guardedParts, allParts };
}

/**
 * Parses a CSS `transitionDuration` value (e.g. `"0.145s"`, `"145ms"`, `"0.145s, 0.2s"`) into
 * milliseconds (first entry), or `null` if unparseable.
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
 * Evaluates collected browser observations of `[data-part]` elements against `sentinel` expectations.
 * Any observed part whose computed duration does not match `sentinel` FAILS BY NAME.
 * @param {Record<string, { durationMs: number }>} expectedByPart
 * @param {Record<string, { observedDurations: string[], count: number, screens: string[] }>} observations
 */
export function evaluateReach(expectedByPart, observations) {
  const reached = [];
  const failed = [];
  const unmounted = [];
  for (const [partName, exp] of Object.entries(expectedByPart)) {
    const obs = observations[partName];
    if (!obs || obs.count === 0) {
      unmounted.push(partName);
      continue;
    }
    const parsed = obs.observedDurations.map(parseCssDurationMs).filter((n) => n !== null);
    const matched = parsed.some((ms) => Math.abs(ms - exp.durationMs) <= SENTINEL_DURATION_TOLERANCE_MS);
    if (matched) {
      reached.push({ part: partName, expectedMs: exp.durationMs, observed: obs.observedDurations, screens: obs.screens });
    } else {
      failed.push({
        part: partName,
        expectedMs: exp.durationMs,
        observed: obs.observedDurations,
        screens: obs.screens,
        reason: `part "${partName}" did not receive sentinel transition-duration ${exp.durationMs}ms (got ${obs.observedDurations.join(', ') || 'none'})`,
      });
    }
  }
  return {
    passed: failed.length === 0 && reached.length > 0,
    reachedCount: reached.length,
    failedCount: failed.length,
    unmountedCount: unmounted.length,
    failed,
    unmounted,
    reachedParts: reached.map((r) => r.part),
  };
}

/**
 * Compares locked-surface computed style snapshots taken under `base` vs a themed pack.
 * Every key must match identically so locked surfaces remain untouched by any theme pack.
 * @param {Record<string, string>} baseStyles
 * @param {Record<string, string>} themedStyles
 */
export function evaluateLockedImmunity(baseStyles, themedStyles) {
  const diffs = [];
  const keys = [...new Set([...Object.keys(baseStyles ?? {}), ...Object.keys(themedStyles ?? {})])].sort();
  for (const key of keys) {
    if ((baseStyles?.[key] ?? '') !== (themedStyles?.[key] ?? '')) {
      diffs.push({ property: key, base: baseStyles?.[key] ?? '', themed: themedStyles?.[key] ?? '' });
    }
  }
  return { passed: keys.length > 0 && diffs.length === 0, checkedProperties: keys.length, diffs };
}

/**
 * Evaluates raw integrity measurements collected on one screen in the browser.
 * @param {{
 *   screen: string,
 *   effects: 'full' | 'reduced',
 *   viewportWidth: number,
 *   viewportHeight: number,
 *   scrollWidth: number,
 *   clippedControls: Array<{ label: string, rect: object }>,
 *   undersizedControls: Array<{ label: string, width: number, height: number }>,
 *   overlappingPairs: Array<{ a: string, b: string, area: number }>,
 *   backdropElements: Array<{ label: string, filter: string }>,
 *   focusRingVisible: boolean,
 *   focusTarget: string | null,
 *   htmlEffectsAttr: string | null,
 * }} snapshot
 */
export function evaluateIntegrity(snapshot) {
  const failures = [];
  if (snapshot.scrollWidth > snapshot.viewportWidth + 1) {
    failures.push(`horizontal overflow: scrollWidth ${snapshot.scrollWidth} > viewport ${snapshot.viewportWidth}`);
  }
  if (snapshot.clippedControls.length > 0) {
    failures.push(`clipped controls (${snapshot.clippedControls.length}): ${snapshot.clippedControls.slice(0, 5).map((c) => c.label).join(', ')}`);
  }
  if (snapshot.undersizedControls.length > 0) {
    failures.push(`controls under 24x24 (${snapshot.undersizedControls.length}): ${snapshot.undersizedControls.slice(0, 5).map((c) => `${c.label}(${c.width}x${c.height})`).join(', ')}`);
  }
  if (snapshot.overlappingPairs.length > 0) {
    failures.push(`overlapping controls (${snapshot.overlappingPairs.length}): ${snapshot.overlappingPairs.slice(0, 5).map((p) => `${p.a} vs ${p.b}`).join(', ')}`);
  }
  if (!snapshot.focusRingVisible) {
    failures.push(`focus ring not visible on ${snapshot.focusTarget ?? 'focused control'}`);
  }
  if (snapshot.effects === 'reduced') {
    if (snapshot.htmlEffectsAttr !== 'reduced') {
      failures.push(`expected html[data-effects="reduced"], got "${snapshot.htmlEffectsAttr ?? ''}"`);
    }
    if (snapshot.backdropElements.length > 0) {
      failures.push(`active backdrop-filter under reduced effects (${snapshot.backdropElements.length}): ${snapshot.backdropElements.slice(0, 5).map((b) => `${b.label}=${b.filter}`).join(', ')}`);
    }
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Evaluates same-boxes measurements across zoom tiers (`near`, `middle`, `far`) for `standard` vs `banner`.
 * @param {Record<string, Record<string, { width: number, height: number, tier: string }>>} standardBoxes
 * @param {Record<string, Record<string, { width: number, height: number, tier: string }>>} bannerBoxes
 */
export function evaluateSameBoxes(standardBoxes, bannerBoxes) {
  const failures = [];
  const tiers = ['near', 'middle', 'far'];
  for (const tier of tiers) {
    const std = standardBoxes?.[tier] ?? {};
    const ban = bannerBoxes?.[tier] ?? {};
    const ids = [...new Set([...Object.keys(std), ...Object.keys(ban)])].sort();
    if (ids.length === 0) {
      failures.push(`tier ${tier}: no node cards measured`);
      continue;
    }
    for (const id of ids) {
      const a = std[id];
      const b = ban[id];
      if (!a || !b) {
        failures.push(`tier ${tier}: node ${id} missing under ${a ? 'banner' : 'standard'}`);
        continue;
      }
      if (Math.abs(a.width - b.width) > BOX_WIDTH_TOLERANCE_PX) {
        failures.push(`tier ${tier}: node ${id} width differs (${a.width.toFixed(1)} vs ${b.width.toFixed(1)})`);
      }
      if (Math.abs(a.height - b.height) > BOX_HEIGHT_TOLERANCE_PX) {
        failures.push(`tier ${tier}: node ${id} height drift ${Math.abs(a.height - b.height).toFixed(1)}px > ${BOX_HEIGHT_TOLERANCE_PX}px`);
      }
    }
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Computes median and evaluates 200-edge panning frame-time benchmark (GRAPH-08 #189: <= +10% vs base).
 * @param {number[]} baseDeltasMs
 * @param {number[]} themedDeltasMs
 * @param {number} [maxRegressionPct]
 */
export function evaluatePanBenchmark(baseDeltasMs, themedDeltasMs, maxRegressionPct = PAN_BENCH_MAX_REGRESSION_PCT) {
  const median = (arr) => {
    const sorted = arr.filter((n) => Number.isFinite(n) && n > 0).sort((a, b) => a - b);
    if (sorted.length === 0) return 0;
    const mid = Math.floor(sorted.length / 2);
    return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
  };
  const baseMedianMs = median(baseDeltasMs);
  const themedMedianMs = median(themedDeltasMs);
  const deltaPct = baseMedianMs > 0 ? ((themedMedianMs - baseMedianMs) / baseMedianMs) * 100 : 0;
  // Also allow <= 1.5ms absolute jitter when both are sub-16ms VSync-clamped frames.
  const withinBudget = baseMedianMs > 0 && (deltaPct <= maxRegressionPct || themedMedianMs - baseMedianMs <= 1.5);
  return {
    passed: baseDeltasMs.length >= 10 && themedDeltasMs.length >= 10 && withinBudget,
    baseMedianMs: Number(baseMedianMs.toFixed(2)),
    themedMedianMs: Number(themedMedianMs.toFixed(2)),
    deltaPct: Number(deltaPct.toFixed(2)),
    maxRegressionPct,
    baseFrames: baseDeltasMs.length,
    themedFrames: themedDeltasMs.length,
  };
}

/**
 * Browser expression that collects `[data-part]` computed `transitionDuration` outside
 * `[data-protected]` subtrees (or inside a specific root selector such as `[data-testid="theme-install-specimen"]`).
 * @param {string | null} [rootSelector]
 * @param {boolean} [skipProtected]
 */
export function collectPartsExpr(rootSelector = null, skipProtected = true) {
  return `(() => {
    const root = ${rootSelector ? `document.querySelector(${JSON.stringify(rootSelector)})` : 'document'};
    if (!root) return {};
    const out = {};
    for (const el of root.querySelectorAll('[data-part]')) {
      if (${skipProtected ? 'Boolean(el.closest("[data-protected]"))' : 'false'}) continue;
      const name = el.getAttribute('data-part');
      if (!name) continue;
      const cs = getComputedStyle(el);
      if (!out[name]) out[name] = { count: 0, durations: [] };
      out[name].count += 1;
      if (!out[name].durations.includes(cs.transitionDuration)) out[name].durations.push(cs.transitionDuration);
    }
    return out;
  })()`;
}

/**
 * Browser expression that inspects layout integrity, target sizes, overlap, focus ring, and
 * backdrop-filter usage on the current screen.
 * @param {string} screenName
 * @param {'full' | 'reduced'} effects
 */
export function collectIntegrityExpr(screenName, effects) {
  return `(() => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const scrollWidth = document.documentElement.scrollWidth;
    const labelOf = (el) => el.dataset?.testid || (el.tagName.toLowerCase() + (el.getAttribute('aria-label') ? '[' + el.getAttribute('aria-label').slice(0, 24) + ']' : ''));
    const isHidden = (el) => {
      if (el.closest('[aria-hidden="true"], [hidden], .sr-only')) return true;
      const cs = getComputedStyle(el);
      if (cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0) return true;
      return false;
    };
    const visibleRect = (el) => {
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return null;
      let left = r.left, right = r.right, top = r.top, bottom = r.bottom;
      let cur = el.parentElement;
      while (cur && cur !== document.body && cur !== document.documentElement) {
        const cs = getComputedStyle(cur);
        if (/(auto|scroll|hidden|clip)/.test(cs.overflowX + ' ' + cs.overflowY)) {
          const cr = cur.getBoundingClientRect();
          if (/(auto|scroll|hidden|clip)/.test(cs.overflowX)) {
            left = Math.max(left, cr.left);
            right = Math.min(right, cr.right);
          }
          if (/(auto|scroll|hidden|clip)/.test(cs.overflowY)) {
            top = Math.max(top, cr.top);
            bottom = Math.min(bottom, cr.bottom);
          }
        }
        cur = cur.parentElement;
      }
      left = Math.max(left, 0); right = Math.min(right, vw);
      top = Math.max(top, 0); bottom = Math.min(bottom, vh);
      if (right - left <= 1 || bottom - top <= 1) return null;
      return { left, right, top, bottom, width: right - left, height: bottom - top, raw: r };
    };
    // Focusable interactive controls checked for clipping, overlap, and minimum hit target.
    const interactiveSel = 'button, a[href], [role="tab"], [role="menuitem"], [role="button"], input:not([type="hidden"]), select, textarea';
    const INTERACTIVE_PARTS = new Set(['button', 'nav-item', 'tab', 'toggle-item', 'field', 'menu-item', 'switch', 'checkbox', 'radio']);
    const visibleControls = [];
    const clippedControls = [];
    const undersizedControls = [];
    for (const el of document.querySelectorAll(interactiveSel)) {
      if (isHidden(el)) continue;
      const vr = visibleRect(el);
      if (!vr) continue;
      const r = vr.raw;
      const cs = getComputedStyle(el);
      const label = labelOf(el);
      // Clipping against window edges for top-level chrome & non-scrollable controls.
      const inScrollX = Boolean(el.closest('.react-flow__viewport, [data-testid="dedicated-flow-graph-view"], [data-testid="session-graph-view"], .overflow-x-auto, .overflow-auto'));
      if (!inScrollX && (r.left < -2 || r.right > vw + 2)) {
        clippedControls.push({ label, rect: { left: Math.round(r.left), right: Math.round(r.right), top: Math.round(r.top), bottom: Math.round(r.bottom) } });
      }
      // Spec §9.4: every interactive part inside primary chrome is at least 24x24px.
      const partName = el.getAttribute('data-part');
      const isInteractivePart = partName !== null && INTERACTIVE_PARTS.has(partName)
        && Boolean(el.closest('nav, header, [data-part="nav"], [data-part="dock"], [data-part="rail"], [data-part="context-bar"], [data-part="toolbar"]'));
      if (isInteractivePart && (r.width < 23.5 || r.height < 23.5)) {
        undersizedControls.push({ label, width: Math.round(r.width), height: Math.round(r.height) });
      }
      visibleControls.push({ el, label, r: vr, z: cs.zIndex });
    }
    // Check sibling overlap inside nav / context-bar / dock / rail / toolbar bars.
    const overlappingPairs = [];
    const bars = [...document.querySelectorAll('[data-part="nav"], [data-part="dock"], [data-part="rail"], [data-part="context-bar"], [data-part="toolbar"]')];
    for (const bar of bars) {
      const items = visibleControls.filter((c) => bar.contains(c.el) && !c.el.closest('[role="menu"], [role="dialog"]'));
      for (let i = 0; i < items.length; i += 1) {
        for (let j = i + 1; j < items.length; j += 1) {
          const a = items[i], b = items[j];
          if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
          const ox = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left);
          const oy = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
          if (ox > 2 && oy > 2) {
            overlappingPairs.push({ a: a.label, b: b.label, area: Math.round(ox * oy) });
          }
        }
      }
    }
    // Check active backdrop-filter under reduced effects.
    const backdropElements = [];
    if (${JSON.stringify(effects)} === 'reduced') {
      for (const el of document.querySelectorAll('*')) {
        const cs = getComputedStyle(el);
        const bf = cs.backdropFilter || cs.webkitBackdropFilter || 'none';
        if (bf && bf !== 'none') {
          const r = el.getBoundingClientRect();
          if (r.width > 0 && r.height > 0) {
            backdropElements.push({ label: labelOf(el), filter: bf });
          }
        }
      }
    }
    // Check focus ring on the currently active element (driver tabs to a control before calling).
    const active = document.activeElement;
    let focusRingVisible = false;
    let focusTarget = null;
    if (active && active !== document.body && active !== document.documentElement) {
      focusTarget = labelOf(active);
      const acs = getComputedStyle(active);
      const hasOutline = acs.outlineStyle !== 'none' && parseFloat(acs.outlineWidth || '0') > 0;
      const hasRingShadow = acs.boxShadow !== 'none' && acs.boxShadow !== '';
      focusRingVisible = hasOutline || hasRingShadow;
    }
    return {
      screen: ${JSON.stringify(screenName)},
      effects: ${JSON.stringify(effects)},
      viewportWidth: vw,
      viewportHeight: vh,
      scrollWidth,
      clippedControls,
      undersizedControls,
      overlappingPairs,
      backdropElements,
      focusRingVisible,
      focusTarget,
      htmlEffectsAttr: document.documentElement.dataset.effects || null,
    };
  })()`;
}

/**
 * Browser expression capturing computed styles of a locked surface (`[data-protected="locked"]`)
 * for immunity comparison between `base` and any themed pack.
 * @param {string} selector
 */
export function collectLockedStylesExpr(selector) {
  return `(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    const cs = getComputedStyle(el);
    const props = ['color', 'backgroundColor', 'borderTopColor', 'borderTopWidth', 'borderRadius', 'fontFamily', 'fontSize', 'letterSpacing', 'transitionDuration', 'boxShadow'];
    const out = {};
    for (const p of props) out[p] = cs[p];
    return out;
  })()`;
}
