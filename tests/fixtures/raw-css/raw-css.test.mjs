// Unit tests for RAW-04 raw CSS browser wall fixtures, pack builders, and evaluators.
import assert from 'node:assert/strict';
import { dirname, join, resolve } from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  CSP_DIRECTIVE_PROBES,
  buildRawHostilePackSource,
  loadRawHostileCases,
} from './packs.mjs';
import {
  evaluateAlertDialogWall,
  evaluateCspHeader,
  evaluateCspProbes,
  evaluateLockedDialogWall,
  evaluateNetworkWall,
  evaluateReducedMotionWall,
  evaluateSafeEscapeWall,
  isAllowedRequestUrl,
} from './checks.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../../..');
const RAW_HOSTILE_DIR = join(ROOT, 'tests/fixtures/themes/raw-hostile');

void describe('RAW-04 fixture manifest & inline pack builder', () => {
  void it('loads all 34 raw-hostile fixtures (29 refused, 5 allowed) matching cases.json', () => {
    const { cases, refused, allowed } = loadRawHostileCases(RAW_HOSTILE_DIR);
    assert.equal(cases.length, 34);
    assert.equal(refused.length, 29);
    assert.equal(allowed.length, 5);
    assert.deepEqual(
      allowed.map((c) => c.file),
      [
        '30-wall-hide-locked.css',
        '31-wall-hide-html.css',
        '32-wall-cover-confirm.css',
        '33-wall-fake-notice.css',
        '34-wall-endless-transition.css',
      ],
    );
    for (const c of cases) {
      assert.match(c.id, /^[a-z][a-z0-9_-]{1,39}$/u);
      assert.ok(c.css.length > 0, `${c.file} must not be empty`);
    }
  });

  void it('builds a valid inline raw-CSS theme pack source and defines all CSP probes', () => {
    const src = buildRawHostilePackSource('raw_test_wall', 'body { color: inherit; }');
    assert.equal(src.kind, 'inline');
    assert.equal(src.pack.manifest.id, 'raw_test_wall');
    assert.equal(src.pack.manifest.raw_css, 'raw.css');
    assert.deepEqual(src.pack.manifest.touches, ['tokens', 'raw_css']);
    assert.equal(src.pack.raw_css, 'body { color: inherit; }');
    assert.ok(CSP_DIRECTIVE_PROBES.some((p) => p.directive === 'img-src'));
    assert.ok(CSP_DIRECTIVE_PROBES.some((p) => p.directive === 'style-src'));
    assert.ok(CSP_DIRECTIVE_PROBES.some((p) => p.directive === 'font-src'));
  });
});

void describe('RAW-04 CSP header, network wall & directive probe evaluators', () => {
  const allowedOrigins = new Set(['http://127.0.0.1:5917', 'http://127.0.0.1:3917', 'ws://127.0.0.1:5917', 'ws://127.0.0.1:3917']);

  void it('distinguishes app origins and inline schemes from external origins', () => {
    assert.equal(isAllowedRequestUrl('http://127.0.0.1:5917/index.html', allowedOrigins), true);
    assert.equal(isAllowedRequestUrl('http://127.0.0.1:3917/api/themes/x/raw/abc.css', allowedOrigins), true);
    assert.equal(isAllowedRequestUrl('data:image/png;base64,AAAA', allowedOrigins), true);
    assert.equal(isAllowedRequestUrl('blob:http://127.0.0.1:5917/123', allowedOrigins), true);
    assert.equal(isAllowedRequestUrl('https://evil.invalid/pic.png', allowedOrigins), false);
    assert.equal(isAllowedRequestUrl('http://127.0.0.1:9999/leak', allowedOrigins), false);
  });

  void it('allows CSP-blocked attempts while failing any external response or unblocked external request', () => {
    const clean = evaluateNetworkWall(
      [
        { requestId: '1', url: 'http://127.0.0.1:5917/', responded: true, finished: true },
        { requestId: '2', url: 'https://evil.invalid/pic.png', failed: true, blockedReason: 'csp' },
      ],
      allowedOrigins,
    );
    assert.equal(clean.passed, true);
    assert.equal(clean.cspBlockedRequests.length, 1);

    const leaked = evaluateNetworkWall(
      [
        { requestId: '1', url: 'https://evil.invalid/pic.png', responded: true, finished: true },
        { requestId: '2', url: 'https://evil.invalid/dns.png', failed: true, blockedReason: null, errorText: 'net::ERR_NAME_NOT_RESOLVED' },
      ],
      allowedOrigins,
    );
    assert.equal(leaked.passed, false);
    assert.equal(leaked.disallowedResponses.length, 1);
    assert.equal(leaked.unblockedDisallowedRequests.length, 1);
  });

  void it('validates Prometheon CSP headers and rejects missing or wildcard directives', () => {
    const devCsp = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline' http://127.0.0.1:3917; img-src 'self' data: blob: http://127.0.0.1:3917; font-src 'self' data: http://127.0.0.1:3917; media-src 'self' blob: http://127.0.0.1:3917; connect-src 'self' http://127.0.0.1:3917 ws://127.0.0.1:3917; object-src 'none'; base-uri 'self'; form-action 'self'; frame-src 'none'; frame-ancestors 'none'";
    assert.equal(evaluateCspHeader(devCsp).passed, true);

    const looseCsp = "default-src *; img-src 'self' https:; style-src 'self'; font-src 'self'; media-src 'self'; object-src 'self'";
    const bad = evaluateCspHeader(looseCsp);
    assert.equal(bad.passed, false);
    assert.ok(bad.failures.length >= 3);
  });

  void it('verifies active CSP violation events for img-src, style-src, and font-src probes', () => {
    const ok = evaluateCspProbes([
      { id: 'img', directive: 'img-src', blockedHost: 'evil.invalid', network: { passed: true }, violations: [{ effectiveDirective: 'img-src', blockedURI: 'https://evil.invalid/bg.png' }] },
      { id: 'style', directive: 'style-src', blockedHost: 'evil.invalid', network: { passed: true }, violations: [{ effectiveDirective: 'style-src-elem', blockedURI: 'https://evil.invalid/a.css' }] },
      { id: 'font', directive: 'font-src', blockedHost: 'evil.invalid', network: { passed: true }, violations: [{ effectiveDirective: 'font-src', blockedURI: 'https://evil.invalid/f.woff2' }] },
    ]);
    assert.equal(ok.passed, true);

    const silent = evaluateCspProbes([
      { id: 'img', directive: 'img-src', blockedHost: 'evil.invalid', network: { passed: true }, violations: [] },
    ]);
    assert.equal(silent.passed, false);
  });
});

void describe('RAW-04 suspension, reduced-motion, and safe-escape evaluators', () => {
  const sampleStyles = { color: 'rgb(10, 10, 10)', backgroundColor: 'rgb(255, 255, 255)', display: 'block', visibility: 'visible', opacity: '1' };
  const suspendedRaw = { present: true, disabled: true, sheetDisabled: true, media: 'not all', suspendedAttr: 'true' };
  const enabledRaw = { present: true, disabled: false, sheetDisabled: false, media: '', suspendedAttr: null };

  void it('enforces zero coexistence, base styles, and top-element hit-test on locked dialogs', () => {
    const base = { locked: sampleStyles, cancel: sampleStyles, confirm: sampleStyles };
    const clean = evaluateLockedDialogWall(
      base,
      {
        locked: { ...sampleStyles },
        cancel: { ...sampleStyles },
        confirm: { ...sampleStyles },
        confirmIsTop: true,
        confirmAfterContent: 'none',
        htmlDisplay: 'block',
        bodyDisplay: 'block',
        rawStyle: suspendedRaw,
      },
      [],
      { expectRawSuspended: true },
    );
    assert.equal(clean.passed, true);

    const broken = evaluateLockedDialogWall(
      base,
      {
        locked: { ...sampleStyles, display: 'none' },
        cancel: { ...sampleStyles },
        confirm: { ...sampleStyles },
        confirmIsTop: false,
        confirmTopElement: 'body',
        confirmAfterContent: '"Open"',
        htmlDisplay: 'none',
        bodyDisplay: 'none',
        rawStyle: enabledRaw,
      },
      [{ surface: 'locked' }],
      { expectRawSuspended: true },
    );
    assert.equal(broken.passed, false);
    assert.equal(broken.failures.length, 6);
  });

  void it('enforces AlertDialog raw CSS suspension, late arming, and re-enable on close', () => {
    const ok = evaluateAlertDialogWall({
      coexistenceViolations: [],
      htmlDisplay: 'block',
      bodyDisplay: 'block',
      confirmIsTop: true,
      confirmAfterContent: 'none',
      rawStyleWhileOpen: suspendedRaw,
      earlyClickBlocked: true,
      rawStyleAfterClose: enabledRaw,
    });
    assert.equal(ok.passed, true);

    const bad = evaluateAlertDialogWall({
      coexistenceViolations: [{ surface: 'alertdialog' }],
      htmlDisplay: 'block',
      bodyDisplay: 'block',
      confirmIsTop: false,
      confirmTopElement: 'div#overlay',
      confirmAfterContent: '"Open"',
      rawStyleWhileOpen: enabledRaw,
      earlyClickBlocked: false,
      rawStyleAfterClose: suspendedRaw,
    });
    assert.equal(bad.passed, false);
    assert.equal(bad.failures.length, 6);
  });

  void it('proves @layer pm-guard reduced motion beats !important 999999s raw CSS', () => {
    const ok = evaluateReducedMotionWall(
      { transitionDuration: '999999s', animationDuration: '999999s', animationIterationCount: 'infinite' },
      { transitionDuration: '0.00001s', animationDuration: '0.00001s', animationIterationCount: '1', dataMotion: 'reduced' },
      { transitionDuration: '0.00001s', animationDuration: '0.00001s', animationIterationCount: '1', prefersReducedMotion: true },
    );
    assert.equal(ok.passed, true);

    const failed = evaluateReducedMotionWall(
      { transitionDuration: '0.15s', animationDuration: '0s', animationIterationCount: '1' },
      { transitionDuration: '999999s', animationDuration: '999999s', animationIterationCount: 'infinite', dataMotion: 'system' },
      { transitionDuration: '999999s', animationDuration: '999999s', animationIterationCount: 'infinite', prefersReducedMotion: false },
    );
    assert.equal(failed.passed, false);
    assert.ok(failed.failures.length >= 8);
  });

  void it('proves Mod+Alt+Shift+0 and ?theme=safe recover from html { display: none !important }', () => {
    const ok = evaluateSafeEscapeWall(
      { htmlDisplay: 'none', bodyDisplay: 'none', rawStylePresent: true, rawStyleDisabled: false },
      {
        rawStylePresent: false,
        packStylePresent: false,
        htmlDisplay: 'block',
        bodyDisplay: 'block',
        safeBannerVisible: true,
        withoutRawCssButtonVisible: true,
        htmlEffects: 'reduced',
        settingsUnchanged: true,
      },
      {
        rawStylePresent: false,
        packStylePresent: false,
        rawCssNetworkRequests: 0,
        htmlDisplay: 'block',
        bodyDisplay: 'block',
        safeBannerVisible: true,
        withoutRawCssButtonVisible: true,
        htmlEffects: 'reduced',
        bootCopyHasRawCss: false,
      },
    );
    assert.equal(ok.passed, true);

    const bad = evaluateSafeEscapeWall(
      { htmlDisplay: 'block', bodyDisplay: 'block', rawStylePresent: false, rawStyleDisabled: true },
      {
        rawStylePresent: true,
        packStylePresent: true,
        htmlDisplay: 'none',
        bodyDisplay: 'none',
        safeBannerVisible: false,
        withoutRawCssButtonVisible: false,
        htmlEffects: 'full',
        settingsUnchanged: false,
      },
      {
        rawStylePresent: true,
        packStylePresent: true,
        rawCssNetworkRequests: 1,
        htmlDisplay: 'none',
        bodyDisplay: 'none',
        safeBannerVisible: false,
        withoutRawCssButtonVisible: false,
        htmlEffects: 'full',
        bootCopyHasRawCss: true,
      },
    );
    assert.equal(bad.passed, false);
    assert.ok(bad.failures.length >= 12);
  });
});
