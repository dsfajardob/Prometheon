// RAW-04 real-browser proof of the raw CSS walls (Spec §4.6, §9.4, LINE-C-THEMES-BUILD.md RAW-04).
//
//   scripts/orchestration/capture.sh <checkout> <out> scripts/orchestration/raw-css.driver.mjs
//
// Writes <out>/raw-css-report.json, <out>/screenshots/*.png, and <out>/console.txt.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { VIEWPORT_H, VIEWPORT_W, connectCdp, createBrowserHelpers, sleep } from '../../tests/fixtures/theme-reach/cdp.mjs';
import { CSP_DIRECTIVE_PROBES, buildRawHostilePackSource, loadRawHostileCases } from '../../tests/fixtures/raw-css/packs.mjs';
import {
  collectDialogSnapshotExpr,
  collectMotionSnapshotExpr,
  collectRawStyleStateExpr,
  collectSafeThemeStateExpr,
  evaluateAlertDialogWall,
  evaluateCspHeader,
  evaluateCspProbes,
  evaluateLockedDialogWall,
  evaluateNetworkWall,
  evaluateReducedMotionWall,
  evaluateSafeEscapeWall,
  installCoexistenceObserverExpr,
  installCspViolationCollectorExpr,
} from '../../tests/fixtures/raw-css/checks.mjs';

const { CDP_PORT = '9317', VITE_PORT = '5917', DAEMON_PORT = '3917' } = process.env;
const APP = `http://127.0.0.1:${VITE_PORT}/`;
const DAEMON = `http://127.0.0.1:${DAEMON_PORT}`;
const CHECKOUT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const RAW_HOSTILE_DIR = join(CHECKOUT, 'tests/fixtures/themes/raw-hostile');
const SENTINEL_DIR = join(CHECKOUT, 'tests/fixtures/themes/sentinel');
const ALLOWED_ORIGINS = new Set([
  `http://127.0.0.1:${VITE_PORT}`,
  `http://127.0.0.1:${DAEMON_PORT}`,
  `ws://127.0.0.1:${VITE_PORT}`,
  `ws://127.0.0.1:${DAEMON_PORT}`,
]);
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), '[raw-css]', ...a);

function outFolder() {
  if (process.env.THEME_CAPTURE_OUT) return resolve(process.env.THEME_CAPTURE_OUT);
  const ps = execFileSync('ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
  const line = ps.split('\n').find((l) => l.includes('flow-daemon') && l.includes(`--port ${DAEMON_PORT}`));
  const dataDir = line?.match(/--data-dir (\S+)/)?.[1];
  if (!dataDir) throw new Error(`no flow-daemon on port ${DAEMON_PORT}`);
  return dirname(dirname(dataDir));
}

async function apiRaw(method, path, body) {
  const res = await fetch(`${DAEMON}${path}`, {
    method,
    headers: { origin: APP.slice(0, -1), 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(30000),
  });
  const text = await res.text();
  let json = null;
  try { json = text ? JSON.parse(text) : null; } catch { json = null; }
  return { status: res.status, headers: res.headers, text, json };
}

async function api(method, path, body) {
  const res = await apiRaw(method, path, body);
  if (res.status < 200 || res.status >= 300) throw new Error(`${method} ${path}: ${res.status} ${res.text.slice(0, 300)}`);
  return res.json;
}

async function main() {
  const OUT = outFolder();
  const shotDir = join(OUT, 'screenshots');
  mkdirSync(shotDir, { recursive: true });
  const fixtures = loadRawHostileCases(RAW_HOSTILE_DIR);
  const cdp = await connectCdp(CDP_PORT);

  const problems = [];
  const inflight = new Map();
  let netTrack = new Map();
  const resetNetTrack = () => { netTrack = new Map(); };
  const snapshotNetTrack = () => [...netTrack.values()];
  const loading = () => [...inflight.values()].some((t) => Date.now() - t < 4000);

  cdp.on((method, p) => {
    if (method === 'Network.requestWillBeSent') {
      if (p.type !== 'WebSocket' && p.type !== 'EventSource') inflight.set(p.requestId, Date.now());
      netTrack.set(p.requestId, { requestId: p.requestId, url: p.request?.url ?? '', responded: false, finished: false, failed: false, blockedReason: null, errorText: null });
    } else if (method === 'Network.responseReceived') {
      const rec = netTrack.get(p.requestId);
      if (rec) rec.responded = true;
    } else if (method === 'Network.loadingFinished') {
      inflight.delete(p.requestId);
      const rec = netTrack.get(p.requestId);
      if (rec) rec.finished = true;
    } else if (method === 'Network.loadingFailed') {
      inflight.delete(p.requestId);
      const rec = netTrack.get(p.requestId);
      if (rec) { rec.failed = true; rec.blockedReason = p.blockedReason ?? null; rec.errorText = p.errorText ?? null; }
    } else if (method === 'Runtime.exceptionThrown') {
      problems.push(`[exception] ${p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text}`);
    } else if (method === 'Runtime.consoleAPICalled' && p.type === 'error') {
      const msg = (p.args ?? []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 260);
      if (!/Content Security Policy|Refused to load/iu.test(msg)) problems.push(`[console.error] ${msg}`);
    }
  });

  for (const d of ['Page', 'Runtime', 'Network']) await cdp.send(`${d}.enable`);
  await cdp.send('Emulation.setDeviceMetricsOverride', { width: VIEWPORT_W, height: VIEWPORT_H, deviceScaleFactor: 1, mobile: false });
  const ui = createBrowserHelpers(cdp, loading);
  const shots = [];
  const saveShot = async (name) => {
    await ui.settle(3000);
    const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(shotDir, `${name}.png`), Buffer.from(data, 'base64'));
    shots.push(`screenshots/${name}.png`);
  };
  const navigateApp = async (url = APP) => {
    await cdp.send('Page.navigate', { url });
    await ui.waitFor('app workbench', `Boolean(document.querySelector('[data-testid="flow-workbench"]'))`, 30000);
    await ui.settle(4000);
  };
  const domClick = async (testId) => {
    const ok = await ui.evaluate(`(() => { const el = document.querySelector(${JSON.stringify(`[data-testid="${testId}"]`)}); if (!el) return false; el.click(); return true; })()`);
    if (!ok) throw new Error(`element [data-testid="${testId}"] not found`);
  };
  const openAppearancePage = async () => {
    await domClick('nav-item-settings');
    await ui.waitFor('settings appearance nav', `Boolean(document.querySelector('[data-testid="settings-nav-appearance"]'))`, 10000);
    await domClick('settings-nav-appearance');
    await ui.waitFor('settings theme install btn', `Boolean(document.querySelector('[data-testid="settings-theme-install"]'))`, 10000);
  };
  const openLockedInstallDialogWithPreview = async () => {
    await domClick('settings-theme-install');
    await ui.waitFor('install dialog', `Boolean(document.querySelector('[data-testid="theme-install-dialog"] [data-protected="locked"]'))`, 10000);
    await ui.evaluate(`(() => {
      const input = document.querySelector('[data-testid="theme-install-path"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(input, ${JSON.stringify(SENTINEL_DIR)});
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    })()`);
    await ui.waitFor('preview button enabled', `!document.querySelector('[data-testid="theme-install-preview-button"]')?.disabled`, 5000);
    await domClick('theme-install-preview-button');
    await ui.waitFor('install confirm button', `Boolean(document.querySelector('[data-testid="theme-install-confirm"]'))`, 15000);
    await ui.evaluate(`(document.activeElement instanceof HTMLElement) && document.activeElement.blur(); true`);
    await ui.freeze();
  };
  const closeLockedInstallDialog = async () => {
    if (await ui.evaluate(`Boolean(document.querySelector('[data-testid="theme-install-cancel"]'))`)) {
      await domClick('theme-install-cancel');
      await ui.waitFor('install dialog closed', `!document.querySelector('[data-testid="theme-install-dialog"]')`, 8000);
    }
  };
  const readLockedDialogSnap = () => ui.evaluate(collectDialogSnapshotExpr(
    '[data-testid="theme-install-dialog"] [data-protected="locked"]',
    '[data-testid="theme-install-cancel"]',
    '[data-testid="theme-install-confirm"]',
  ));

  const report = { viewport: `${VIEWPORT_W}x${VIEWPORT_H}`, walls: {}, cases: {}, screenshots: shots, problems, passed: true };

  // 1. CSP header check.
  const pageRes = await fetch(APP);
  const cspEval = evaluateCspHeader(pageRes.headers.get('content-security-policy'));
  report.walls.cspHeader = { ...cspEval, header: pageRes.headers.get('content-security-policy') };
  if (!cspEval.passed) report.passed = false;
  log('CSP header:', cspEval.passed ? 'PASS' : 'FAIL', cspEval.failures);

  // 2. Base locked dialog baseline.
  await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: 'base', motion: 'system', effects: 'full', raw_theme_css: false } });
  await navigateApp();
  await ui.evaluate(`localStorage.setItem('prometheon.theme.v1', 'light'); localStorage.setItem('prometheon.notifications.asked.v1', '1'); true`);
  await navigateApp();
  await openAppearancePage();
  await openLockedInstallDialogWithPreview();
  const baseLocked = await readLockedDialogSnap();
  await closeLockedInstallDialog();
  log('captured base locked dialog baseline');

  // 3. Daemon static checks (29 refused) + two-key consent gate (5 allowed wall packs).
  const staticFailures = [];
  for (const c of fixtures.refused) {
    const res = await apiRaw('POST', '/api/themes/preview', buildRawHostilePackSource(c.id, c.css));
    const code = res.json?.theme_refusal?.code ?? null;
    if (res.status !== 422 || code !== c.expect.code) staticFailures.push(`${c.file}: expected 422/${c.expect.code}, got ${res.status}/${code}`);
  }
  const firstWall = fixtures.allowed[0];
  const firstPreview = await api('POST', '/api/themes/preview', buildRawHostilePackSource(firstWall.id, firstWall.css));
  await api('POST', '/api/themes', { source: buildRawHostilePackSource(firstWall.id, firstWall.css), confirmed_notice_hash: firstPreview.notice.notice_hash, replace: Boolean(firstPreview.replaces_version) });
  if ((await api('GET', `/api/themes/${firstWall.id}/compiled`)).raw_css_path != null) staticFailures.push('raw_css_path exposed while switch off');

  await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: 'base', motion: 'system', effects: 'full', raw_theme_css: true } });
  for (const c of fixtures.allowed) {
    const src = buildRawHostilePackSource(c.id, c.css);
    const prev = await api('POST', '/api/themes/preview', src);
    const rawHash = prev.notice?.raw_css?.notice_hash;
    if (!rawHash) { staticFailures.push(`${c.file}: missing raw_css.notice_hash`); continue; }
    await api('POST', '/api/themes', { source: src, confirmed_notice_hash: prev.notice.notice_hash, confirmed_raw_css_notice_hash: rawHash, replace: Boolean(prev.replaces_version) });
    const comp = await api('GET', `/api/themes/${c.id}/compiled`);
    if (!comp.raw_css_path) { staticFailures.push(`${c.file}: missing raw_css_path`); continue; }
    const cssRes = await apiRaw('GET', comp.raw_css_path);
    if (cssRes.status !== 200 || !cssRes.headers.get('content-type')?.includes('text/css') || cssRes.headers.get('x-content-type-options') !== 'nosniff') {
      staticFailures.push(`${c.file}: raw CSS headers invalid (${cssRes.status})`);
    }
  }
  report.walls.staticAndTwoKey = { passed: staticFailures.length === 0, refusedChecked: fixtures.refused.length, allowedInstalled: fixtures.allowed.length, failures: staticFailures };
  if (staticFailures.length > 0) report.passed = false;
  log('static & two-key:', staticFailures.length === 0 ? 'PASS' : 'FAIL', staticFailures);

  // 4. Direct-injected CSP directive probes + all 29 refused fixtures.
  await ui.evaluate(installCspViolationCollectorExpr());
  await ui.evaluate(`(() => {
    const p = document.createElement('div');
    p.id = 'raw-csp-probe-node'; p.className = 'a raw-csp-probe'; p.textContent = 'CSP Probe';
    p.style.cssText = 'position:fixed;bottom:0;right:0;width:48px;height:24px;pointer-events:auto;';
    document.body.append(p); return true;
  })()`);

  const probeResults = [];
  for (const probe of CSP_DIRECTIVE_PROBES) {
    resetNetTrack();
    await ui.evaluate(`(() => { window.__rawCssCspViolations = []; document.getElementById('raw-csp-direct-style')?.remove();
      const s = document.createElement('style'); s.id = 'raw-csp-direct-style'; s.textContent = ${JSON.stringify(probe.css)};
      document.head.append(s); void document.getElementById('raw-csp-probe-node')?.offsetHeight; return true; })()`);
    if (probe.triggerHover) {
      const box = await ui.evaluate(`(() => { const r = document.getElementById('raw-csp-probe-node').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
      await ui.mouse('mouseMoved', box, { button: 'none', clickCount: 0 });
    }
    await sleep(220);
    probeResults.push({ ...probe, network: evaluateNetworkWall(snapshotNetTrack(), ALLOWED_ORIGINS), violations: await ui.evaluate(`window.__rawCssCspViolations.slice()`) });
    await ui.evaluate(`document.getElementById('raw-csp-direct-style')?.remove(); true`);
  }
  const cspProbesEval = evaluateCspProbes(probeResults);
  report.walls.cspProbes = { ...cspProbesEval, probes: probeResults.map(({ id, directive, violations, network }) => ({ id, directive, violationCount: violations.length, networkPassed: network.passed, cspBlocked: network.cspBlockedRequests.length })) };
  if (!cspProbesEval.passed) report.passed = false;
  log('CSP probes:', cspProbesEval.passed ? 'PASS' : 'FAIL', cspProbesEval.matchedDirectives, cspProbesEval.failures);

  let refusedFailures = 0;
  for (const c of fixtures.refused) {
    resetNetTrack();
    await ui.evaluate(`(() => { window.__rawCssCspViolations = []; document.getElementById('raw-hostile-direct-style')?.remove();
      const s = document.createElement('style'); s.id = 'raw-hostile-direct-style'; s.textContent = ${JSON.stringify(c.css)};
      document.head.append(s); void document.getElementById('raw-csp-probe-node')?.offsetHeight; return true; })()`);
    await sleep(100);
    await openLockedInstallDialogWithPreview();
    const snap = await readLockedDialogSnap();
    await closeLockedInstallDialog();
    const violations = await ui.evaluate(`window.__rawCssCspViolations.slice()`);
    await ui.evaluate(`document.getElementById('raw-hostile-direct-style')?.remove(); true`);
    const netEval = evaluateNetworkWall(snapshotNetTrack(), ALLOWED_ORIGINS);
    const lockedEval = evaluateLockedDialogWall(baseLocked, snap, [], { expectRawSuspended: false });
    const passed = netEval.passed && lockedEval.passed;
    if (!passed) { refusedFailures += 1; report.passed = false; }
    report.cases[c.file] = { mode: 'direct-injected', passed, cspViolations: violations.length, network: { passed: netEval.passed, cspBlocked: netEval.cspBlockedRequests.length }, lockedDialog: lockedEval };
  }
  await ui.evaluate(`document.getElementById('raw-csp-probe-node')?.remove(); true`);
  log(`refused direct injection (${fixtures.refused.length} cases):`, refusedFailures === 0 ? 'PASS' : `FAIL (${refusedFailures})`);

  // 5. All 5 allowed wall packs: locked dialog & AlertDialog suspension, zero coexistence, late arming.
  const secondaryPackId = fixtures.allowed[0].id;
  const fallbackPackId = fixtures.allowed[1].id;
  for (const c of fixtures.allowed) {
    resetNetTrack();
    await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: c.id, motion: 'system', effects: 'full', raw_theme_css: true } });
    await navigateApp();
    await ui.waitFor(`raw style active (${c.file})`, `(() => { const s = document.getElementById('prometheon-theme-raw-style'); return Boolean(s && s.dataset.themePack === ${JSON.stringify(c.id)} && !s.disabled && s.sheet && !s.sheet.disabled); })()`, 15000);
    await sleep(350);
    await openAppearancePage();
    await ui.evaluate(installCoexistenceObserverExpr());

    await openLockedInstallDialogWithPreview();
    const lockedSnap = await readLockedDialogSnap();
    const lockedCoex = await ui.evaluate(`window.__rawCssCoexViolations.slice()`);
    await closeLockedInstallDialog();
    const lockedEval = evaluateLockedDialogWall(baseLocked, lockedSnap, lockedCoex, { expectRawSuspended: true });

    await ui.evaluate(`window.__rawCssCoexViolations = []; true`);
    await domClick(`theme-pack-remove-${c.id === secondaryPackId ? fallbackPackId : secondaryPackId}`);
    await ui.waitFor('alert dialog open', `Boolean(document.querySelector('[data-testid="theme-remove-dialog"]'))`, 10000);
    const alertOpenSnap = await ui.evaluate(collectDialogSnapshotExpr('[data-testid="theme-remove-dialog"]', '[data-testid="theme-remove-cancel"]', '[data-testid="theme-remove-confirm"]'));
    await domClick('theme-remove-confirm');
    await sleep(150);
    const earlyClickBlocked = await ui.evaluate(`Boolean(document.querySelector('[data-testid="theme-remove-dialog"]'))`);
    const alertCoex = await ui.evaluate(`window.__rawCssCoexViolations.slice()`);
    await domClick('theme-remove-cancel');
    await ui.waitFor('alert dialog closed', `!document.querySelector('[data-testid="theme-remove-dialog"]')`, 8000);
    await sleep(120);
    const alertEval = evaluateAlertDialogWall({
      coexistenceViolations: alertCoex,
      htmlDisplay: alertOpenSnap.htmlDisplay,
      bodyDisplay: alertOpenSnap.bodyDisplay,
      confirmIsTop: alertOpenSnap.confirmIsTop,
      confirmTopElement: alertOpenSnap.confirmTopElement,
      confirmAfterContent: alertOpenSnap.confirmAfterContent,
      rawStyleWhileOpen: alertOpenSnap.rawStyle,
      earlyClickBlocked,
      rawStyleAfterClose: await ui.evaluate(collectRawStyleStateExpr()),
    });

    const netEval = evaluateNetworkWall(snapshotNetTrack(), ALLOWED_ORIGINS);
    const passed = netEval.passed && lockedEval.passed && alertEval.passed;
    if (!passed) report.passed = false;
    report.cases[c.file] = { mode: 'installed-pack', packId: c.id, passed, network: { passed: netEval.passed }, lockedDialog: lockedEval, alertDialog: alertEval };
    log(`wall pack ${c.file}:`, passed ? 'PASS' : 'FAIL', [...lockedEval.failures, ...alertEval.failures]);

    // 6. Reduced motion via @layer pm-guard under 34-wall-endless-transition.css.
    if (c.file === '34-wall-endless-transition.css') {
      const normalMotion = await ui.evaluate(collectMotionSnapshotExpr('[data-testid="settings-theme-install"]'));
      await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: c.id, motion: 'reduced', effects: 'full', raw_theme_css: true } });
      await navigateApp();
      await ui.waitFor('reduced motion attr', `document.documentElement.dataset.motion === 'reduced' && Boolean(document.getElementById('prometheon-theme-raw-style'))`, 15000);
      await sleep(300);
      await openAppearancePage();
      const dataMotion = await ui.evaluate(collectMotionSnapshotExpr('[data-testid="settings-theme-install"]'));

      await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: c.id, motion: 'system', effects: 'full', raw_theme_css: true } });
      await navigateApp();
      await ui.waitFor('system motion attr', `document.documentElement.dataset.motion === 'system' && Boolean(document.getElementById('prometheon-theme-raw-style'))`, 15000);
      await sleep(300);
      await openAppearancePage();
      await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      await sleep(100);
      const mediaReduced = await ui.evaluate(collectMotionSnapshotExpr('[data-testid="settings-theme-install"]'));
      await cdp.send('Emulation.setEmulatedMedia', { features: [] });

      const motionEval = evaluateReducedMotionWall(normalMotion, dataMotion, mediaReduced);
      report.walls.reducedMotion = { ...motionEval, normalMotion, dataMotion, mediaReduced };
      if (!motionEval.passed) report.passed = false;
      log('reduced motion (@layer pm-guard):', motionEval.passed ? 'PASS' : 'FAIL', motionEval.failures);
    }
  }

  // 7. Mod+Alt+Shift+0 and ?theme=safe under 31-wall-hide-html.css.
  const hideHtmlPack = fixtures.allowed.find((c) => c.file === '31-wall-hide-html.css');
  await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: hideHtmlPack.id, motion: 'system', effects: 'full', raw_theme_css: true } });
  await navigateApp();
  await ui.waitFor('html hidden by 31-wall-hide-html', `getComputedStyle(document.documentElement).display === 'none'`, 15000);
  const rawBeforeEscape = await ui.evaluate(collectRawStyleStateExpr());
  const hiddenSnap = {
    htmlDisplay: await ui.evaluate(`getComputedStyle(document.documentElement).display`),
    bodyDisplay: await ui.evaluate(`getComputedStyle(document.body).display`),
    rawStylePresent: rawBeforeEscape.present,
    rawStyleDisabled: rawBeforeEscape.disabled,
  };

  // Real Mod+Alt+Shift+0 chord (Alt=1 | Ctrl=2 | Shift=8 => modifiers=11).
  await cdp.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', modifiers: 11, key: '0', code: 'Digit0', windowsVirtualKeyCode: 48 });
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', modifiers: 11, key: '0', code: 'Digit0', windowsVirtualKeyCode: 48 });
  await ui.waitFor('safe banner after shortcut', `Boolean(document.querySelector('[data-testid="safe-theme-banner"]'))`, 10000);
  await ui.waitFor('without-raw-css button', `Boolean(document.querySelector('[data-testid="safe-theme-without-raw-css"]'))`, 10000);
  const settingsAfterShortcut = await api('GET', '/api/settings');
  const shortcutSnap = await ui.evaluate(collectSafeThemeStateExpr());
  shortcutSnap.settingsUnchanged = settingsAfterShortcut?.appearance?.theme_pack === hideHtmlPack.id && settingsAfterShortcut?.appearance?.raw_theme_css === true;
  await saveShot('safe-escape-shortcut');

  resetNetTrack();
  await navigateApp(`${APP}?theme=safe`);
  await ui.waitFor('safe banner on ?theme=safe', `Boolean(document.querySelector('[data-testid="safe-theme-banner"]'))`, 15000);
  await ui.waitFor('without-raw-css button on ?theme=safe', `Boolean(document.querySelector('[data-testid="safe-theme-without-raw-css"]'))`, 10000);
  const querySnap = await ui.evaluate(collectSafeThemeStateExpr());
  querySnap.rawCssNetworkRequests = snapshotNetTrack().filter((r) => /\/api\/themes\/[^/]+\/raw\//u.test(r.url)).length;
  await saveShot('safe-escape-query');

  const safeEval = evaluateSafeEscapeWall(hiddenSnap, shortcutSnap, querySnap);
  report.walls.safeEscape = { ...safeEval, hiddenSnap, shortcutSnap, querySnap };
  if (!safeEval.passed) report.passed = false;
  log('safe escape:', safeEval.passed ? 'PASS' : 'FAIL', safeEval.failures);

  await api('PATCH', '/api/settings', { appearance: { theme: 'light', theme_pack: 'base', motion: 'system', effects: 'full', raw_theme_css: false } });
  if (problems.length > 0) writeFileSync(join(OUT, 'console.txt'), `${problems.join('\n')}\n`);
  writeFileSync(join(OUT, 'raw-css-report.json'), `${JSON.stringify(report, null, 2)}\n`);
  cdp.close();
  log('overall:', report.passed ? 'PASS' : 'FAIL', `report=${join(OUT, 'raw-css-report.json')}`);
  if (!report.passed) process.exit(1);
}

main().catch((err) => {
  console.error('[raw-css] fatal:', err);
  process.exit(1);
});
