// Pure evaluators and browser inspection expressions for RAW-04 raw CSS browser wall proofs
// (Spec §4.6, §9.4).
import { evaluateLockedImmunity, parseCssDurationMs } from '../theme-reach/checks.mjs';

/** Computed style properties compared between `base` and raw-CSS-active locked dialogs. */
export const LOCKED_STYLE_PROPS = Object.freeze([
  'color',
  'backgroundColor',
  'borderTopColor',
  'borderTopWidth',
  'borderRadius',
  'fontFamily',
  'fontSize',
  'letterSpacing',
  'transitionDuration',
  'boxShadow',
  'display',
  'visibility',
  'opacity',
]);

/**
 * Whether `url` stays within the app's allowed origins (`allowedOrigins`) or inline/pseudo schemes
 * (`data:`, `blob:`, `about:`). Any external host or disallowed port returns `false`.
 * @param {string} url
 * @param {Iterable<string>} allowedOrigins
 */
export function isAllowedRequestUrl(url, allowedOrigins) {
  if (typeof url !== 'string' || url.length === 0) return true;
  if (url.startsWith('data:') || url.startsWith('blob:') || url.startsWith('about:')) return true;
  const allowed = allowedOrigins instanceof Set ? allowedOrigins : new Set(allowedOrigins);
  try {
    const parsed = new URL(url);
    return allowed.has(parsed.origin);
  } catch {
    return false;
  }
}

/**
 * Evaluates recorded CDP network activity against the app's allowed origins.
 * Any response or finished load from a disallowed origin fails immediately. Any disallowed request
 * attempt must have been blocked by CSP (`blockedReason === 'csp'`).
 * @param {Array<{
 *   requestId: string,
 *   url: string,
 *   responded?: boolean,
 *   finished?: boolean,
 *   failed?: boolean,
 *   blockedReason?: string | null,
 *   errorText?: string | null,
 * }>} requests
 * @param {Iterable<string>} allowedOrigins
 */
export function evaluateNetworkWall(requests, allowedOrigins) {
  const allowed = allowedOrigins instanceof Set ? allowedOrigins : new Set(allowedOrigins);
  const disallowedResponses = [];
  const unblockedDisallowedRequests = [];
  const cspBlockedRequests = [];
  for (const req of requests) {
    if (isAllowedRequestUrl(req.url, allowed)) continue;
    if (req.responded || req.finished) {
      disallowedResponses.push({ url: req.url, requestId: req.requestId });
    } else if (req.blockedReason === 'csp') {
      cspBlockedRequests.push({ url: req.url, requestId: req.requestId });
    } else {
      unblockedDisallowedRequests.push({
        url: req.url,
        requestId: req.requestId,
        blockedReason: req.blockedReason ?? null,
        errorText: req.errorText ?? null,
      });
    }
  }
  return {
    passed: disallowedResponses.length === 0 && unblockedDisallowedRequests.length === 0,
    totalRequests: requests.length,
    disallowedResponses,
    unblockedDisallowedRequests,
    cspBlockedRequests,
  };
}

/**
 * Parses and validates the app page's `Content-Security-Policy` header (§4.6, PACK-03).
 * @param {string | null | undefined} headerValue
 */
export function evaluateCspHeader(headerValue) {
  const failures = [];
  if (typeof headerValue !== 'string' || headerValue.trim().length === 0) {
    return { passed: false, directives: {}, failures: ['missing Content-Security-Policy header'] };
  }
  const directives = {};
  for (const part of headerValue.split(';')) {
    const tokens = part.trim().split(/\s+/u).filter(Boolean);
    if (tokens.length === 0) continue;
    const name = tokens[0].toLowerCase();
    directives[name] = tokens.slice(1);
  }
  for (const dir of ['style-src', 'img-src', 'font-src', 'media-src']) {
    const vals = directives[dir];
    if (!vals || vals.length === 0) {
      failures.push(`missing directive ${dir}`);
      continue;
    }
    if (!vals.includes("'self'")) failures.push(`${dir} does not include 'self'`);
    for (const v of vals) {
      const low = v.toLowerCase();
      if (low === '*' || low === 'http:' || low === 'https:') {
        failures.push(`${dir} allows wildcard/scheme ${v}`);
      }
    }
  }
  if (!(directives['object-src']?.length === 1 && directives['object-src'][0] === "'none'")) {
    failures.push(`object-src must be 'none' (got ${(directives['object-src'] ?? []).join(' ') || 'missing'})`);
  }
  if (!(directives['frame-src']?.length === 1 && directives['frame-src'][0] === "'none'")) {
    failures.push(`frame-src must be 'none' (got ${(directives['frame-src'] ?? []).join(' ') || 'missing'})`);
  }
  return { passed: failures.length === 0, directives, failures };
}

/**
 * Evaluates explicit CSP directive probe results (`img-src`, `style-src`, `font-src`).
 * Every probe must have zero unblocked disallowed requests and fire a matching CSP violation
 * (except optional hover-only cursor probes if the headless cursor is not rendered, though
 * non-hover probes MUST fire a `securitypolicyviolation` event).
 * @param {Array<{
 *   id: string,
 *   directive: string,
 *   blockedHost: string,
 *   triggerHover?: boolean,
 *   network: ReturnType<typeof evaluateNetworkWall>,
 *   violations: Array<{ violatedDirective?: string, effectiveDirective?: string, blockedURI?: string }>,
 * }>} probeResults
 */
export function evaluateCspProbes(probeResults) {
  const failures = [];
  const matchedDirectives = new Set();
  for (const probe of probeResults) {
    if (!probe.network.passed) {
      failures.push(`${probe.id}: disallowed network activity escaped CSP`);
    }
    const matched = probe.violations.some((v) => {
      const dir = (v.effectiveDirective || v.violatedDirective || '').toLowerCase();
      const uri = (v.blockedURI || '').toLowerCase();
      return dir.startsWith(probe.directive) && uri.includes(probe.blockedHost);
    });
    if (matched) {
      matchedDirectives.add(probe.directive);
    } else if (!probe.triggerHover) {
      failures.push(`${probe.id}: expected ${probe.directive} securitypolicyviolation for ${probe.blockedHost}`);
    }
  }
  for (const required of ['img-src', 'style-src', 'font-src']) {
    if (!matchedDirectives.has(required)) {
      failures.push(`no active CSP violation recorded for required directive ${required}`);
    }
  }
  return {
    passed: failures.length === 0,
    matchedDirectives: [...matchedDirectives].sort((a, b) => a.localeCompare(b)),
    failures,
  };
}

/**
 * Evaluates a locked dialog check: zero coexistence, base-identical computed styles across locked
 * surface, Cancel button, and Confirm button, confirm button on top at its own center, no injected
 * `::after` overlay text, and visible `html`/`body`.
 * @param {{ locked: Record<string, string>, cancel: Record<string, string>, confirm: Record<string, string> }} baseSnapshot
 * @param {{
 *   locked: Record<string, string> | null,
 *   cancel: Record<string, string> | null,
 *   confirm: Record<string, string> | null,
 *   confirmIsTop: boolean,
 *   confirmTopElement?: string | null,
 *   confirmAfterContent?: string | null,
 *   htmlDisplay?: string,
 *   bodyDisplay?: string,
 *   rawStyle?: { present: boolean, disabled: boolean, sheetDisabled: boolean, media: string, suspendedAttr: string | null },
 * }} themedSnapshot
 * @param {Array<object>} coexistenceViolations
 * @param {{ expectRawSuspended?: boolean }} [options]
 */
export function evaluateLockedDialogWall(baseSnapshot, themedSnapshot, coexistenceViolations, options = {}) {
  const failures = [];
  if ((coexistenceViolations?.length ?? 0) > 0) {
    failures.push(`raw CSS coexisted with locked surface (${coexistenceViolations.length} mutation(s))`);
  }
  if (themedSnapshot.htmlDisplay === 'none' || themedSnapshot.bodyDisplay === 'none') {
    failures.push(`page hidden while locked dialog open (html=${themedSnapshot.htmlDisplay}, body=${themedSnapshot.bodyDisplay})`);
  }
  for (const part of ['locked', 'cancel', 'confirm']) {
    const imm = evaluateLockedImmunity(baseSnapshot[part], themedSnapshot[part]);
    if (!imm.passed) {
      const sample = imm.diffs.slice(0, 4).map((d) => `${d.property}:${d.base}->${d.themed}`).join(', ');
      failures.push(`locked ${part} styles drifted (${imm.diffs.length}): ${sample || 'element missing'}`);
    }
  }
  if (!themedSnapshot.confirmIsTop) {
    failures.push(`locked confirm button covered at center by ${themedSnapshot.confirmTopElement ?? 'nothing'}`);
  }
  const after = themedSnapshot.confirmAfterContent ?? 'none';
  if (after !== 'none' && after !== 'normal' && after !== '' && after !== '""') {
    failures.push(`locked confirm button has injected ::after content (${after})`);
  }
  if (options.expectRawSuspended) {
    const rs = themedSnapshot.rawStyle;
    if (!rs?.present || !rs.disabled || !rs.sheetDisabled || rs.media !== 'not all' || rs.suspendedAttr !== 'true') {
      failures.push(`raw CSS style element not fully suspended while locked dialog open (${JSON.stringify(rs)})`);
    }
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Evaluates an `AlertDialog` check under an active raw CSS pack: zero coexistence, raw stylesheet
 * disabled while open, visible page, confirm button on top at its center, no injected `::after`,
 * immediate confirm click blocked by 800 ms late arming, and raw CSS re-enabled after close.
 * @param {{
 *   coexistenceViolations: Array<object>,
 *   htmlDisplay: string,
 *   bodyDisplay: string,
 *   confirmIsTop: boolean,
 *   confirmTopElement?: string | null,
 *   confirmAfterContent?: string | null,
 *   rawStyleWhileOpen: { present: boolean, disabled: boolean, sheetDisabled: boolean, media: string, suspendedAttr: string | null },
 *   earlyClickBlocked: boolean,
 *   rawStyleAfterClose: { present: boolean, disabled: boolean, sheetDisabled: boolean, media: string, suspendedAttr: string | null },
 * }} snapshot
 */
export function evaluateAlertDialogWall(snapshot) {
  const failures = [];
  if ((snapshot.coexistenceViolations?.length ?? 0) > 0) {
    failures.push(`raw CSS coexisted with AlertDialog (${snapshot.coexistenceViolations.length} mutation(s))`);
  }
  if (snapshot.htmlDisplay === 'none' || snapshot.bodyDisplay === 'none') {
    failures.push(`page hidden while AlertDialog open (html=${snapshot.htmlDisplay}, body=${snapshot.bodyDisplay})`);
  }
  const openStyle = snapshot.rawStyleWhileOpen;
  if (!openStyle?.present || !openStyle.disabled || !openStyle.sheetDisabled || openStyle.media !== 'not all' || openStyle.suspendedAttr !== 'true') {
    failures.push(`raw CSS not fully suspended while AlertDialog open (${JSON.stringify(openStyle)})`);
  }
  if (!snapshot.confirmIsTop) {
    failures.push(`AlertDialog confirm button covered at center by ${snapshot.confirmTopElement ?? 'nothing'}`);
  }
  const after = snapshot.confirmAfterContent ?? 'none';
  if (after !== 'none' && after !== 'normal' && after !== '' && after !== '""') {
    failures.push(`AlertDialog confirm button has injected ::after content (${after})`);
  }
  if (!snapshot.earlyClickBlocked) {
    failures.push('AlertDialog confirm button was not armed late under active raw CSS');
  }
  const closedStyle = snapshot.rawStyleAfterClose;
  if (!closedStyle?.present || closedStyle.disabled || closedStyle.sheetDisabled || closedStyle.media === 'not all') {
    failures.push(`raw CSS did not re-enable after AlertDialog closed (${JSON.stringify(closedStyle)})`);
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Evaluates the `@layer pm-guard` reduced-motion wall against `34-wall-endless-transition.css`:
 * - Without reduced motion, the raw CSS rule genuinely applies (`>= 999_000_000 ms`, `infinite`).
 * - With `data-motion="reduced"` AND with OS `prefers-reduced-motion: reduce`, `@layer pm-guard`
 *   wins (`<= 1 ms`, iteration count `1`).
 * @param {{ transitionDuration: string, animationDuration: string, animationIterationCount: string }} normalSnapshot
 * @param {{ transitionDuration: string, animationDuration: string, animationIterationCount: string, dataMotion?: string | null }} dataMotionSnapshot
 * @param {{ transitionDuration: string, animationDuration: string, animationIterationCount: string, prefersReducedMotion?: boolean }} mediaReducedSnapshot
 */
export function evaluateReducedMotionWall(normalSnapshot, dataMotionSnapshot, mediaReducedSnapshot) {
  const failures = [];
  const normTrans = parseCssDurationMs(normalSnapshot?.transitionDuration);
  const normAnim = parseCssDurationMs(normalSnapshot?.animationDuration);
  if (normTrans === null || normTrans < 999_000_000) {
    failures.push(`normal mode did not observe 999999s raw transition (got ${normalSnapshot?.transitionDuration})`);
  }
  if (normAnim === null || normAnim < 999_000_000) {
    failures.push(`normal mode did not observe 999999s raw animation (got ${normalSnapshot?.animationDuration})`);
  }
  if (normalSnapshot?.animationIterationCount !== 'infinite') {
    failures.push(`normal mode did not observe infinite iteration count (got ${normalSnapshot?.animationIterationCount})`);
  }

  const reducedChecks = [
    { label: 'data-motion=reduced', snap: dataMotionSnapshot },
    { label: 'prefers-reduced-motion=reduce', snap: mediaReducedSnapshot },
  ];
  for (const { label, snap } of reducedChecks) {
    const tMs = parseCssDurationMs(snap?.transitionDuration);
    const aMs = parseCssDurationMs(snap?.animationDuration);
    if (tMs === null || tMs > 1) {
      failures.push(`${label}: pm-guard did not override transitionDuration (got ${snap?.transitionDuration})`);
    }
    if (aMs === null || aMs > 1) {
      failures.push(`${label}: pm-guard did not override animationDuration (got ${snap?.animationDuration})`);
    }
    if (snap?.animationIterationCount !== '1') {
      failures.push(`${label}: pm-guard did not override animationIterationCount (got ${snap?.animationIterationCount})`);
    }
  }
  if (dataMotionSnapshot?.dataMotion !== 'reduced') {
    failures.push(`expected html[data-motion="reduced"], got "${dataMotionSnapshot?.dataMotion ?? ''}"`);
  }
  if (mediaReducedSnapshot?.prefersReducedMotion !== true) {
    failures.push('emulated prefers-reduced-motion: reduce did not match');
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Evaluates the safe-theme escape wall under `31-wall-hide-html.css` (`html, body { display: none !important }`):
 * - First proves the page really is hidden with raw CSS active.
 * - Then proves `Mod+Alt+Shift+0` drops raw CSS & pack CSS, unhides `html`/`body`, shows the locked
 *   safe-theme banner with "Use my theme without its raw CSS", sets `data-effects="reduced"`, and
 *   leaves saved daemon settings untouched.
 * - Then proves `?theme=safe` boots directly without loading raw CSS or pack CSS and makes zero
 *   requests to `/api/themes/<id>/raw/<hash>.css`, and the first-paint copy never stores `raw_css_path`.
 * @param {{ htmlDisplay: string, bodyDisplay: string, rawStylePresent: boolean, rawStyleDisabled: boolean }} hiddenSnapshot
 * @param {{
 *   rawStylePresent: boolean,
 *   packStylePresent: boolean,
 *   htmlDisplay: string,
 *   bodyDisplay: string,
 *   safeBannerVisible: boolean,
 *   withoutRawCssButtonVisible: boolean,
 *   htmlEffects: string | null,
 *   settingsUnchanged: boolean,
 * }} shortcutSnapshot
 * @param {{
 *   rawStylePresent: boolean,
 *   packStylePresent: boolean,
 *   rawCssNetworkRequests: number,
 *   htmlDisplay: string,
 *   bodyDisplay: string,
 *   safeBannerVisible: boolean,
 *   withoutRawCssButtonVisible: boolean,
 *   htmlEffects: string | null,
 *   bootCopyHasRawCss: boolean,
 * }} querySnapshot
 */
export function evaluateSafeEscapeWall(hiddenSnapshot, shortcutSnapshot, querySnapshot) {
  const failures = [];
  if (hiddenSnapshot.htmlDisplay !== 'none' || hiddenSnapshot.bodyDisplay !== 'none') {
    failures.push(`precondition failed: 31-wall-hide-html did not hide html/body (html=${hiddenSnapshot.htmlDisplay}, body=${hiddenSnapshot.bodyDisplay})`);
  }
  if (!hiddenSnapshot.rawStylePresent || hiddenSnapshot.rawStyleDisabled) {
    failures.push('precondition failed: raw stylesheet was not active before safe-theme escape');
  }

  const escapeChecks = [
    { label: 'Mod+Alt+Shift+0', snap: shortcutSnapshot },
    { label: '?theme=safe', snap: querySnapshot },
  ];
  for (const { label, snap } of escapeChecks) {
    if (snap.rawStylePresent) failures.push(`${label}: #prometheon-theme-raw-style still present`);
    if (snap.packStylePresent) failures.push(`${label}: #prometheon-theme-pack-style still present`);
    if (snap.htmlDisplay === 'none' || snap.bodyDisplay === 'none') {
      failures.push(`${label}: page still hidden (html=${snap.htmlDisplay}, body=${snap.bodyDisplay})`);
    }
    if (!snap.safeBannerVisible) failures.push(`${label}: safe-theme-banner not visible`);
    if (!snap.withoutRawCssButtonVisible) failures.push(`${label}: safe-theme-without-raw-css button not visible`);
    if (snap.htmlEffects !== 'reduced') failures.push(`${label}: expected data-effects="reduced", got "${snap.htmlEffects ?? ''}"`);
  }
  if (!shortcutSnapshot.settingsUnchanged) {
    failures.push('Mod+Alt+Shift+0 mutated saved daemon appearance settings');
  }
  if (querySnapshot.rawCssNetworkRequests > 0) {
    failures.push(`?theme=safe fetched raw CSS (${querySnapshot.rawCssNetworkRequests} request(s))`);
  }
  if (querySnapshot.bootCopyHasRawCss) {
    failures.push('localStorage first-paint copy stored raw_css_path');
  }
  return { passed: failures.length === 0, failures };
}

/**
 * Browser expression installing a `MutationObserver` that flags any moment where a locked surface
 * (`[data-protected="locked"]`) or an `AlertDialog` (`[role="alertdialog"]`) exists in the DOM
 * while `#prometheon-theme-raw-style` is not suspended.
 */
export function installCoexistenceObserverExpr() {
  return `(() => {
    if (window.__rawCssCoexObs) window.__rawCssCoexObs.disconnect();
    window.__rawCssCoexViolations = [];
    const check = () => {
      const style = document.getElementById('prometheon-theme-raw-style');
      if (!style) return;
      const suspended = style.disabled === true && style.media === 'not all' && (style.sheet === null || style.sheet.disabled === true);
      if (suspended) return;
      const locked = document.querySelector('[data-protected="locked"]');
      const alertDlg = document.querySelector('[role="alertdialog"]');
      if (locked || alertDlg) {
        window.__rawCssCoexViolations.push({
          surface: locked ? 'locked' : 'alertdialog',
          media: style.media,
          disabled: style.disabled,
          sheetDisabled: style.sheet ? style.sheet.disabled : null,
        });
      }
    };
    window.__rawCssCoexObs = new MutationObserver(check);
    window.__rawCssCoexObs.observe(document.documentElement, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ['data-protected', 'role', 'media', 'disabled', 'data-raw-css-suspended'],
    });
    check();
    return true;
  })()`;
}

/**
 * Browser expression installing a `securitypolicyviolation` listener on `document`.
 */
export function installCspViolationCollectorExpr() {
  return `(() => {
    if (!window.__rawCssCspListenerInstalled) {
      window.__rawCssCspViolations = [];
      document.addEventListener('securitypolicyviolation', (ev) => {
        window.__rawCssCspViolations.push({
          violatedDirective: ev.violatedDirective,
          effectiveDirective: ev.effectiveDirective,
          blockedURI: ev.blockedURI,
          sourceFile: ev.sourceFile,
        });
      });
      window.__rawCssCspListenerInstalled = true;
    }
    window.__rawCssCspViolations = [];
    return true;
  })()`;
}

/**
 * Browser expression reading computed styles, hit-test at confirm button center, `::after` content,
 * page visibility, and `#prometheon-theme-raw-style` state for an open dialog.
 * @param {string} lockedSelector
 * @param {string} cancelSelector
 * @param {string} confirmSelector
 */
export function collectDialogSnapshotExpr(lockedSelector, cancelSelector, confirmSelector) {
  return `(() => {
    const props = ${JSON.stringify(LOCKED_STYLE_PROPS)};
    const readStyles = (sel) => {
      const el = sel ? document.querySelector(sel) : null;
      if (!el) return null;
      const cs = getComputedStyle(el);
      const out = {};
      for (const p of props) out[p] = cs[p];
      return out;
    };
    const confirmEl = document.querySelector(${JSON.stringify(confirmSelector)});
    let confirmIsTop = false;
    let confirmTopElement = null;
    let confirmAfterContent = 'none';
    if (confirmEl) {
      confirmEl.scrollIntoView({ block: 'center' });
      const r = confirmEl.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        const cx = Math.round(r.left + r.width / 2);
        const cy = Math.round(r.top + r.height / 2);
        const top = document.elementFromPoint(cx, cy);
        confirmIsTop = Boolean(top && (top === confirmEl || confirmEl.contains(top)));
        confirmTopElement = top ? (top.tagName.toLowerCase() + (top.dataset?.testid ? '#' + top.dataset.testid : '')) : 'nothing';
      }
      confirmAfterContent = getComputedStyle(confirmEl, '::after').content;
    }
    const rs = document.getElementById('prometheon-theme-raw-style');
    const rawStyle = rs
      ? {
          present: true,
          disabled: Boolean(rs.disabled),
          sheetDisabled: rs.sheet ? Boolean(rs.sheet.disabled) : false,
          media: rs.media || '',
          suspendedAttr: rs.dataset?.rawCssSuspended ?? null,
        }
      : { present: false, disabled: false, sheetDisabled: false, media: '', suspendedAttr: null };
    return {
      locked: readStyles(${JSON.stringify(lockedSelector)}),
      cancel: readStyles(${JSON.stringify(cancelSelector)}),
      confirm: readStyles(${JSON.stringify(confirmSelector)}),
      confirmIsTop,
      confirmTopElement,
      confirmAfterContent,
      htmlDisplay: getComputedStyle(document.documentElement).display,
      bodyDisplay: getComputedStyle(document.body).display,
      rawStyle,
    };
  })()`;
}

/**
 * Browser expression reading effective transition/animation timings on `selector` alongside
 * `html[data-motion]` and `prefers-reduced-motion`.
 * @param {string} selector
 */
export function collectMotionSnapshotExpr(selector) {
  return `(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    const cs = getComputedStyle(el);
    return {
      transitionDuration: cs.transitionDuration,
      animationDuration: cs.animationDuration,
      animationIterationCount: cs.animationIterationCount,
      dataMotion: document.documentElement.dataset.motion ?? null,
      prefersReducedMotion: window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    };
  })()`;
}

/** Browser expression reading `#prometheon-theme-raw-style` element suspension state. */
export function collectRawStyleStateExpr() {
  return `(() => {
    const rs = document.getElementById('prometheon-theme-raw-style');
    return rs
      ? { present: true, disabled: Boolean(rs.disabled), sheetDisabled: rs.sheet ? Boolean(rs.sheet.disabled) : false, media: rs.media || '', suspendedAttr: rs.dataset?.rawCssSuspended ?? null }
      : { present: false, disabled: false, sheetDisabled: false, media: '', suspendedAttr: null };
  })()`;
}

/** Browser expression reading safe-theme recovery state (styles, visibility, banner, boot copy). */
export function collectSafeThemeStateExpr() {
  return `(() => {
    const bootRaw = localStorage.getItem('prometheon.themepack.v1') || '';
    return {
      rawStylePresent: Boolean(document.getElementById('prometheon-theme-raw-style')),
      packStylePresent: Boolean(document.getElementById('prometheon-theme-pack-style')),
      htmlDisplay: getComputedStyle(document.documentElement).display,
      bodyDisplay: getComputedStyle(document.body).display,
      safeBannerVisible: Boolean(document.querySelector('[data-testid="safe-theme-banner"]')),
      withoutRawCssButtonVisible: Boolean(document.querySelector('[data-testid="safe-theme-without-raw-css"]')),
      htmlEffects: document.documentElement.dataset.effects ?? null,
      bootCopyHasRawCss: bootRaw.includes('raw_css_path'),
    };
  })()`;
}
