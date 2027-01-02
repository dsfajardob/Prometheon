// KIT-02 real-browser reach, integrity, same-boxes, pointer-ports, 200-edge pan benchmark, and
// no-change checks (Spec §9.4 THEMEKIT-01, LINE-C-THEMES-BUILD.md KIT-02, GAPS NAV-03/GRAPH-05/GRAPH-08).
//
//   [THEME_DIRS=<dir>[:<dir>...]] [THEME_REACH_CHECKS=reach,locked,integrity,boxes,ports,bench,nochange] \
//   [THEME_BASELINE=<dir>] \
//     scripts/orchestration/capture.sh <checkout> <out> scripts/orchestration/theme-reach.driver.mjs
//
// Accepts extra theme folders via THEME_DIRS (path-delimiter separated) or CLI args (`--themes <dir>...`
// or positional folders), so any theme repo can run reach & integrity against itself.
// Writes <out>/theme-reach-report.json, <out>/screenshots/*.png, and <out>/console.txt.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { prepare, seedSessions } from '../../tests/fixtures/theme-screens/seed.mjs';
import { SHOWN_FOLDER, STEADY_IDS, pageClockSource } from '../../tests/fixtures/theme-screens/page-clock.mjs';
import { SAME_LEVELS, SAME_PIXELS, decodePng, pixelDifference } from '../theme-compare.mjs';
import { VIEWPORT_H, VIEWPORT_W, connectCdp, createBrowserHelpers, sleep } from '../../tests/fixtures/theme-reach/cdp.mjs';
import { buildBench200Flow, buildPortsFlow, materializePairingPacks } from '../../tests/fixtures/theme-reach/pairings.mjs';
import {
  collectIntegrityExpr, collectLockedStylesExpr, collectPartsExpr, evaluateIntegrity,
  evaluateLockedImmunity, evaluatePanBenchmark, evaluateReach, evaluateSameBoxes, parseSentinelExpectations,
} from '../../tests/fixtures/theme-reach/checks.mjs';

const { CDP_PORT = '9317', VITE_PORT = '5917', DAEMON_PORT = '3917' } = process.env;
const APP = `http://127.0.0.1:${VITE_PORT}/`;
const DAEMON = `http://127.0.0.1:${DAEMON_PORT}`;
const CHECKOUT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const FIXTURES_THEMES = join(CHECKOUT, 'tests/fixtures/themes');
const CONTRACT_PATH = join(CHECKOUT, 'definitions/theme-contract.json');
const ALL_CHECKS = ['reach', 'locked', 'integrity', 'boxes', 'ports', 'bench', 'nochange'];
const ENABLED = new Set((process.env.THEME_REACH_CHECKS ?? ALL_CHECKS.join(',')).split(',').map((s) => s.trim()).filter(Boolean));
const BASELINE_DIR = process.env.THEME_BASELINE ? resolve(process.env.THEME_BASELINE) : null;
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), '[reach]', ...a);

function parseExtraThemeDirs() {
  const out = [];
  for (const d of (process.env.THEME_DIRS ?? '').split(delimiter).filter(Boolean)) out.push(resolve(d));
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--themes') continue;
    if (!argv[i].startsWith('-')) out.push(resolve(argv[i]));
  }
  return [...new Set(out)];
}

function outFolder() {
  if (process.env.THEME_CAPTURE_OUT) return resolve(process.env.THEME_CAPTURE_OUT);
  const ps = execFileSync('ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
  const line = ps.split('\n').find((l) => l.includes('flow-daemon') && l.includes(`--port ${DAEMON_PORT}`));
  const dataDir = line?.match(/--data-dir (\S+)/)?.[1];
  if (!dataDir) throw new Error(`no flow-daemon on port ${DAEMON_PORT}`);
  return dirname(dirname(dataDir));
}

async function api(method, path, body) {
  const res = await fetch(`${DAEMON}${path}`, {
    method,
    headers: { origin: APP.slice(0, -1), 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(60000),
  });
  const text = await res.text();
  if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${text.slice(0, 400)}`), { status: res.status });
  return text ? JSON.parse(text) : null;
}

async function installThemeFolder(folderPath) {
  const source = { kind: 'folder', path: folderPath };
  const preview = await api('POST', '/api/themes/preview', source);
  const manifest = preview.manifest ?? {};
  if (!preview.unchanged) {
    await api('POST', '/api/themes', {
      source,
      confirmed_notice_hash: preview.notice?.notice_hash ?? preview.notice_hash,
      replace: Boolean(preview.replaces_version),
    });
  }
  const id = manifest.id ?? basename(folderPath);
  log('installed theme', id, `(${preview.unchanged ? 'unchanged' : 'installed'})`);
  return id;
}

async function main() {
  const seedRef = Math.floor(Date.now() / 1000) * 1000;
  const OUT = outFolder();
  const work = join(OUT, 'work');
  const shotDir = join(OUT, 'screenshots');
  mkdirSync(shotDir, { recursive: true });
  const extraDirs = parseExtraThemeDirs();
  const cdp = await connectCdp(CDP_PORT);
  const problems = [];
  const inflight = new Map();
  const loading = () => [...inflight.values()].some((t) => Date.now() - t < 4000);
  cdp.on((method, p) => {
    if (method === 'Network.requestWillBeSent' && p.type !== 'WebSocket' && p.type !== 'EventSource') inflight.set(p.requestId, Date.now());
    if (method === 'Network.loadingFinished' || method === 'Network.loadingFailed') inflight.delete(p.requestId);
    if (method === 'Runtime.exceptionThrown') problems.push(`[exception] ${p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text}`);
    if (method === 'Runtime.consoleAPICalled' && p.type === 'error') problems.push(`[console.error] ${(p.args ?? []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 260)}`);
  });
  for (const d of ['Page', 'Runtime', 'Network']) await cdp.send(`${d}.enable`);
  const setViewport = (width = VIEWPORT_W, height = VIEWPORT_H) =>
    cdp.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  await setViewport(VIEWPORT_W, VIEWPORT_H);
  await cdp.send('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp.send('Emulation.setLocaleOverride', { locale: 'en-US' });
  await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: pageClockSource(seedRef, [...new Set([realpathSync(work), work])]) });

  const ui = createBrowserHelpers(cdp, loading);
  const shots = [];
  const saveShot = async (name) => {
    await ui.settle();
    await ui.freeze();
    await ui.evaluate(STEADY_IDS);
    const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
    const file = join(shotDir, `${name}.png`);
    writeFileSync(file, Buffer.from(data, 'base64'));
    shots.push(`screenshots/${name}.png`);
    return file;
  };

  // Seed projects, agents, flows, sessions, plus ports & 200-edge benchmark flows.
  const seeded = await prepare({ api, work, seedRef, log });
  await seedSessions({ api, log }, seeded, 1);
  await seedSessions({ api, log }, seeded, 2);
  const benchAgentId = Object.values(seeded.agentIds)[0];
  await api('POST', '/api/flows/import', buildPortsFlow(benchAgentId));
  await api('POST', '/api/flows/import', buildBench200Flow(benchAgentId));

  // Install sentinel, extreme-*, derived pairings, isolated packs, and any extra themes.
  const sentinelDir = join(FIXTURES_THEMES, 'sentinel');
  await installThemeFolder(sentinelDir);
  const { pairings, isolated } = materializePairingPacks(FIXTURES_THEMES, join(work, 'pairings'));
  for (const p of pairings) await installThemeFolder(p.dir);
  for (const dir of Object.values(isolated)) await installThemeFolder(dir);
  const extraIds = [];
  for (const dir of extraDirs) extraIds.push(await installThemeFolder(dir));

  const applyPack = async (packId, effects = 'full', mode = 'light') => {
    const cur = (await api('GET', '/api/settings'))?.appearance ?? {};
    await api('PATCH', '/api/settings', { appearance: { ...cur, theme: mode, theme_pack: packId, effects } });
    await cdp.send('Page.navigate', { url: APP });
    await ui.waitFor('app workbench', `document.querySelector('[data-testid="flow-workbench"]')`, 30000);
    const runFolder = { flw_deploy_check: `${SHOWN_FOLDER}/projects/site` };
    await ui.evaluate(`localStorage.setItem('prometheon.theme.v1', ${JSON.stringify(mode)});
      localStorage.setItem('prometheon.notifications.asked.v1', '1');
      localStorage.setItem('prometheon.flowWorkspaces.v1', ${JSON.stringify(JSON.stringify(runFolder))}); true`);
    await cdp.send('Page.reload', {});
    await ui.waitFor(`app ready (${packId ?? 'base'})`, `document.querySelector('[data-testid="flow-workbench"]') && document.documentElement.classList.contains('dark') === ${mode === 'dark'}`, 30000);
    if (packId && packId !== 'base') {
      await ui.waitFor(`pack ${packId}`, `document.documentElement.dataset.themePack === ${JSON.stringify(packId)}`, 15000);
    } else {
      await ui.waitFor('base pack', `!document.documentElement.dataset.themePack || document.documentElement.dataset.themePack === 'base'`, 15000);
    }
    await ui.waitFor(`effects ${effects}`, `document.documentElement.dataset.effects === ${JSON.stringify(effects)}`, 10000);
    await ui.settle();
  };

  const openSessionBoard = async () => {
    const id = seeded.sessions.launch;
    await ui.clickId('nav-item-home');
    const ways = [`home-running-${id}"] button`, `home-continue-session-${id}"]`, `sidebar-session-${id}"]`, `home-history-row-${id}"]`].map((w) => `[data-testid="${w}`);
    await ui.click('session launch', `() => ${JSON.stringify(ways)}.map((w) => document.querySelector(w)).find(Boolean)`);
    await ui.clickId('session-tab-board');
    await ui.waitFor('board view', `Boolean(document.querySelector('[data-testid^="board-col-"]'))`, 10000);
  };

  const openLockedDialogAndRead = async () => {
    await ui.clickId('nav-item-settings');
    await ui.clickId('settings-nav-appearance');
    await ui.waitFor('appearance install btn', `Boolean(document.querySelector('[data-testid="settings-theme-install"]'))`, 10000);
    await ui.clickId('settings-theme-install');
    await ui.waitFor('install dialog', `Boolean(document.querySelector('[data-testid="theme-install-dialog"] [data-protected="locked"]'))`, 10000);
    await ui.settle();
    const locked = await ui.evaluate(collectLockedStylesExpr('[data-testid="theme-install-dialog"] [data-protected="locked"]'));
    const cancel = await ui.evaluate(collectLockedStylesExpr('[data-testid="theme-install-cancel"]'));
    return { locked, cancel };
  };

  const closeInstallDialog = async () => {
    if (await ui.evaluate(`Boolean(document.querySelector('[data-testid="theme-install-cancel"]'))`)) {
      await ui.clickId('theme-install-cancel');
      await ui.waitFor('install dialog closed', `!document.querySelector('[data-testid="theme-install-dialog"]')`, 8000);
    }
  };

  const report = {
    viewport: `${VIEWPORT_W}x${VIEWPORT_H}`,
    extra_themes: extraIds,
    checks: {},
    screenshots: shots,
    problems,
    passed: true,
  };

  // --- 1. LOCKED BASELINE (base) ---
  let baseLocked = null;
  if (ENABLED.has('locked') || ENABLED.has('reach')) {
    log('measuring base locked surface styles...');
    await applyPack('base', 'full', 'light');
    baseLocked = await openLockedDialogAndRead();
    await closeInstallDialog();
  }

  // --- 2. REACH + LOCKED UNDER SENTINEL ---
  if (ENABLED.has('reach') || ENABLED.has('locked')) {
    log('running reach & locked immunity under sentinel...');
    await applyPack('sentinel', 'full', 'light');
    const { expectedByPart, guardedParts } = parseSentinelExpectations(CONTRACT_PATH, join(sentinelDir, 'theme.json'));
    const observations = {};
    const recordParts = async (screenLabel) => {
      await ui.settle();
      const found = await ui.evaluate(collectPartsExpr(null, true));
      for (const [partName, info] of Object.entries(found)) {
        if (!observations[partName]) observations[partName] = { count: 0, observedDurations: [], screens: [] };
        observations[partName].count += info.count;
        for (const d of info.durations) if (!observations[partName].observedDurations.includes(d)) observations[partName].observedDurations.push(d);
        if (!observations[partName].screens.includes(screenLabel)) observations[partName].screens.push(screenLabel);
      }
    };
    await recordParts('home');
    await saveShot('sentinel-home');
    await ui.clickId('nav-item-agents');
    await recordParts('agents');
    await ui.clickId('sidebar-flow-flw_trading_desk');
    await ui.waitFor('flow editor', `Boolean(document.querySelector('[data-testid="dedicated-flow-graph-view"]'))`, 10000);
    await recordParts('flow');
    await saveShot('sentinel-flow');
    await openSessionBoard();
    await recordParts('session-board');
    await ui.clickId('session-tab-summary');
    await recordParts('session-summary');
    await ui.clickId('session-tab-graph');
    await recordParts('session-graph');
    await ui.clickId('nav-item-settings');
    await ui.clickId('settings-nav-appearance');
    await recordParts('settings-appearance');

    // Open locked install dialog under sentinel: verify locked immunity AND inspect ThemeSpecimen preview.
    const sentinelLocked = await openLockedDialogAndRead();
    if (ENABLED.has('locked')) {
      const containerCheck = evaluateLockedImmunity(baseLocked.locked, sentinelLocked.locked);
      const cancelCheck = evaluateLockedImmunity(baseLocked.cancel, sentinelLocked.cancel);
      report.checks.locked = {
        passed: containerCheck.passed && cancelCheck.passed,
        container: containerCheck,
        cancelButton: cancelCheck,
      };
      log('locked immunity:', report.checks.locked.passed ? 'PASS' : 'FAIL', containerCheck.diffs, cancelCheck.diffs);
    }

    // Preview sentinel inside ThemeInstallDialog to inspect ThemeSpecimen reach.
    let specimenReport = null;
    if (ENABLED.has('reach')) {
      await ui.evaluate(`(() => {
        const input = document.querySelector('[data-testid="theme-install-path"]');
        if (!input) return false;
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(input, ${JSON.stringify(sentinelDir)});
        input.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
      })()`);
      await ui.clickId('theme-install-preview-button');
      await ui.waitFor('theme-install-specimen', `Boolean(document.querySelector('[data-testid="theme-install-specimen-light"]'))`, 15000);
      await ui.settle();
      const specFound = await ui.evaluate(collectPartsExpr('[data-testid="theme-install-specimen-light"]', false));
      const specObs = Object.fromEntries(Object.entries(specFound).map(([k, v]) => [k, { count: v.count, observedDurations: v.durations, screens: ['specimen-light'] }]));
      const specEval = evaluateReach(expectedByPart, specObs);
      const insideLocked = await ui.evaluate(`Boolean(document.querySelector('[data-testid="theme-install-specimen-light"]')?.closest('[data-protected="locked"]'))`);
      specimenReport = {
        insideLockedAncestor: insideLocked,
        observedPartCount: Object.keys(specFound).length,
        reachedCount: specEval.reachedCount,
        failedCount: specEval.failedCount,
        sampleFailed: specEval.failed.slice(0, 8),
      };
      await saveShot('sentinel-specimen');
    }
    await closeInstallDialog();

    if (ENABLED.has('reach')) {
      const reachEval = evaluateReach(expectedByPart, observations);
      report.checks.reach = { ...reachEval, guardedParts, specimen: specimenReport };
      log('reach (live app):', reachEval.passed ? 'PASS' : 'FAIL', `reached=${reachEval.reachedCount} failed=${reachEval.failedCount} unmounted=${reachEval.unmountedCount}`);
      if (specimenReport) {
        log('reach (specimen inside install dialog):', `observed=${specimenReport.observedPartCount} reached=${specimenReport.reachedCount} failed=${specimenReport.failedCount} insideLocked=${specimenReport.insideLockedAncestor}`);
      }
    }
  }

  // --- 3. INTEGRITY (all 8 nav × card pairings + custom themes, full & reduced) ---
  if (ENABLED.has('integrity')) {
    const targets = [
      ...pairings.map((p) => ({ id: p.id, nav: p.nav, card: p.card, isExtreme: p.id.startsWith('extreme-') })),
      ...extraIds.map((id) => ({ id, nav: 'custom', card: 'custom', isExtreme: true })),
    ];
    const results = [];
    for (const target of targets) {
      for (const effects of ['full', 'reduced']) {
        log(`integrity: ${target.id} (${target.nav}/${target.card}) effects=${effects}`);
        await applyPack(target.id, effects, 'light');
        const screensToCheck = [
          { name: 'home', open: () => ui.clickId('nav-item-home') },
          { name: 'settings', open: async () => { await ui.clickId('nav-item-settings'); await ui.clickId('settings-nav-appearance'); } },
          { name: 'flow', open: async () => { await ui.clickId('sidebar-flow-flw_trading_desk'); await ui.waitFor('flow', `Boolean(document.querySelector('[data-testid="dedicated-flow-graph-view"]'))`, 10000); } },
          { name: 'session', open: openSessionBoard },
        ];
        const screenResults = [];
        for (const sc of screensToCheck) {
          await sc.open();
          await ui.settle();
          // Tab once so a real keyboard focus ring is verified.
          await ui.pressKey('Tab', 'Tab', 9);
          await sleep(80);
          const snap = await ui.evaluate(collectIntegrityExpr(sc.name, effects));
          const ev = evaluateIntegrity(snap);
          screenResults.push({ screen: sc.name, passed: ev.passed, failures: ev.failures, focusTarget: snap.focusTarget, scrollWidth: snap.scrollWidth });
          if (target.isExtreme && (sc.name === 'home' || sc.name === 'flow')) {
            await saveShot(`integrity-${target.id}-${effects}-${sc.name}`);
          }
        }
        // Dock 1024px responsiveness check (NAV-04).
        if (target.id === 'extreme-dock' && effects === 'full') {
          await setViewport(1024, VIEWPORT_H);
          await ui.clickId('nav-item-home');
          await ui.settle();
          await ui.pressKey('Tab', 'Tab', 9);
          await sleep(80);
          const snap1024 = await ui.evaluate(collectIntegrityExpr('home-1024', effects));
          const ev1024 = evaluateIntegrity(snap1024);
          screenResults.push({ screen: 'home-1024', passed: ev1024.passed, failures: ev1024.failures, focusTarget: snap1024.focusTarget, scrollWidth: snap1024.scrollWidth });
          await saveShot('integrity-extreme-dock-1024-home');
          await setViewport(VIEWPORT_W, VIEWPORT_H);
        }
        // Check locked surface immunity for extreme-* and custom themes at full effects.
        let lockedEval = null;
        if (target.isExtreme && effects === 'full' && baseLocked) {
          const curLocked = await openLockedDialogAndRead();
          await closeInstallDialog();
          lockedEval = evaluateLockedImmunity(baseLocked.locked, curLocked.locked);
        }
        const passed = screenResults.every((s) => s.passed) && (lockedEval ? lockedEval.passed : true);
        results.push({ id: target.id, nav: target.nav, card: target.card, effects, passed, screens: screenResults, lockedImmunity: lockedEval });
      }
    }
    report.checks.integrity = {
      passed: results.every((r) => r.passed),
      runs: results.length,
      failedRuns: results.filter((r) => !r.passed).map((r) => ({ id: r.id, effects: r.effects, screens: r.screens.filter((s) => !s.passed) })),
      results,
    };
    log('integrity:', report.checks.integrity.passed ? 'PASS' : 'FAIL', `runs=${results.length} failed=${report.checks.integrity.failedRuns.length}`);
    for (const fr of report.checks.integrity.failedRuns.slice(0, 4)) {
      log('  integrity fail:', fr.id, fr.effects, JSON.stringify(fr.screens));
    }
  }

  // --- 4. SAME-BOXES (standard vs banner across near/middle/far zoom tiers) ---
  if (ENABLED.has('boxes')) {
    log('running same-boxes check (standard vs banner across 3 zoom tiers)...');
    const measureCardTiers = async (packId) => {
      await applyPack(packId, 'full', 'light');
      await ui.clickId('sidebar-flow-flw_trading_desk');
      await ui.waitFor('trading desk', `document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] [data-node-kind="Agent"]').length >= 3`, 15000);
      await ui.clickId('flow-canvas-fit-view');
      await ui.settle();
      const paneCenter = await ui.evaluate(`(() => {
        const p = document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__pane');
        const r = p.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
      })()`);
      const readZoom = () => ui.evaluate(`(() => {
        const vp = document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__viewport');
        const m = vp?.style.transform?.match(/scale\\(([\\d.]+)\\)/);
        return m ? Number(m[1]) : 1;
      })()`);
      const steerZoomTo = async (minZ, maxZ) => {
        for (let step = 0; step < 30; step += 1) {
          const z = await readZoom();
          if (z >= minZ && z <= maxZ) return z;
          await ui.wheel(paneCenter, z < minZ ? -180 : 180);
          await sleep(80);
        }
        return readZoom();
      };
      const measureNodes = () => ui.evaluate(`(() => {
        const vp = document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__viewport');
        const scale = Number(vp?.style.transform?.match(/scale\\(([\\d.]+)\\)/)?.[1] ?? 1);
        const out = {};
        for (const el of document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] [data-node-kind="Agent"]')) {
          const card = el.querySelector('[data-part="node-card"]') || el;
          const id = card.dataset?.testid || el.dataset?.id || el.getAttribute('data-id');
          const r = card.getBoundingClientRect();
          out[id] = { width: r.width / scale, height: r.height / scale, tier: card.getAttribute('data-zoom-tier') || 'unknown', scale };
        }
        return out;
      })()`);
      const tiers = {};
      await steerZoomTo(0.95, 1.35);
      await ui.settle();
      tiers.near = await measureNodes();
      await steerZoomTo(0.62, 0.84);
      await ui.settle();
      tiers.middle = await measureNodes();
      await steerZoomTo(0.32, 0.5);
      await ui.settle();
      tiers.far = await measureNodes();
      return tiers;
    };
    const stdBoxes = await measureCardTiers('base');
    const banBoxes = await measureCardTiers('reach-banner-only');
    report.checks.same_boxes = { ...evaluateSameBoxes(stdBoxes, banBoxes), standard: stdBoxes, banner: banBoxes };
    log('same-boxes:', report.checks.same_boxes.passed ? 'PASS' : 'FAIL', report.checks.same_boxes.failures);
  }

  // --- 5. POINTER CONNECT / DELETE / REDRAG UNDER SIDES & FOOT (GRAPH-05 #278) ---
  if (ENABLED.has('ports')) {
    log('running pointer connect/delete/redrag verification under sides & foot...');
    const testPortModel = async (packId, expectedModel) => {
      await applyPack(packId, 'full', 'light');
      await ui.clickId('sidebar-flow-flw_reach_ports');
      await ui.waitFor('ports flow', `Boolean(document.querySelector('[data-testid="node-card-agent-left"]')) && Boolean(document.querySelector('[data-testid="node-card-agent-right"]'))`, 15000);
      await ui.clickId('flow-canvas-fit-view');
      await ui.settle();
      await sleep(350);
      const measureHandles = () => ui.evaluate(`(() => {
        const vp = document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__viewport');
        const scale = Number(vp?.style.transform?.match(/scale\\(([\\d.]+)\\)/)?.[1] ?? 1);
        const leftOut = document.querySelector('[data-testid="node-card-agent-left"] .react-flow__handle.source[data-handleid="workspace"]')
          || document.querySelector('[data-testid="node-card-agent-left"] .react-flow__handle.source');
        const rightIn = document.querySelector('[data-testid="node-card-agent-right"] .react-flow__handle.target[data-handleid="workspace"]')
          || document.querySelector('[data-testid="node-card-agent-right"] .react-flow__handle.target');
        if (!leftOut || !rightIn) return null;
        const lr = leftOut.getBoundingClientRect();
        const rr = rightIn.getBoundingClientRect();
        return {
          scale,
          source: { x: lr.left + lr.width / 2, y: lr.top + lr.height / 2, w: lr.width / scale, h: lr.height / scale, classes: leftOut.className },
          target: { x: rr.left + rr.width / 2, y: rr.top + rr.height / 2, w: rr.width / scale, h: rr.height / scale, classes: rightIn.className },
        };
      })()`);
      const handleGeom = await measureHandles();
      const countAgentEdges = () => ui.evaluate(`(() => {
        return [...document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge')]
          .filter((e) => {
            const id = e.getAttribute('data-id') || '';
            return !id.startsWith('__visual_') && !/start|end/i.test(id);
          }).length;
      })()`);
      const deleteSelectedOrFirstAgentEdge = async () => {
        const pt = await ui.evaluate(`(() => {
          const edge = [...document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge')]
            .find((e) => {
              const id = e.getAttribute('data-id') || '';
              return !id.startsWith('__visual_') && !/start|end/i.test(id);
            });
          if (!edge) return null;
          const p = edge.querySelector('.react-flow__edge-interaction') || edge.querySelector('path');
          if (!p) return null;
          const len = p.getTotalLength();
          const mid = p.getPointAtLength(len / 2);
          const svg = p.ownerSVGElement;
          const pt = svg.createSVGPoint();
          pt.x = mid.x; pt.y = mid.y;
          const screen = pt.matrixTransform(p.getScreenCTM());
          return { x: screen.x, y: screen.y };
        })()`);
        if (!pt) throw new Error('no agent-to-agent edge found to select');
        await ui.mouse('mouseMoved', pt, { button: 'none', clickCount: 0 });
        await ui.mouse('mousePressed', pt, { buttons: 1 });
        await ui.mouse('mouseReleased', pt);
        await ui.waitFor('edge-quick-delete', `Boolean(document.querySelector('[data-testid="edge-quick-delete"]'))`, 6000);
        await ui.clickId('edge-quick-delete');
        await sleep(300);
      };

      const initialEdges = await countAgentEdges();
      await deleteSelectedOrFirstAgentEdge();
      const afterFirstDelete = await countAgentEdges();
      const h1 = await measureHandles();
      await ui.drag(h1.source, h1.target, 16);
      await ui.waitFor('connected edge', `[...document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge')].filter((e) => { const id = e.getAttribute('data-id') || ''; return !id.startsWith('__visual_') && !/start|end/i.test(id); }).length >= 1`, 6000).catch(() => undefined);
      const afterConnect = await countAgentEdges();
      await deleteSelectedOrFirstAgentEdge();
      const afterSecondDelete = await countAgentEdges();
      const h2 = await measureHandles();
      await ui.drag(h2.source, h2.target, 16);
      await ui.waitFor('redragged edge', `[...document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge')].filter((e) => { const id = e.getAttribute('data-id') || ''; return !id.startsWith('__visual_') && !/start|end/i.test(id); }).length >= 1`, 6000).catch(() => undefined);
      const afterRedrag = await countAgentEdges();
      await saveShot(`ports-${expectedModel}`);

      const expectedClass = expectedModel === 'foot' ? 'react-flow__handle-bottom' : 'react-flow__handle-right';
      const classOk = Boolean(handleGeom?.source.classes.includes(expectedClass));
      const sizeOk = Boolean(handleGeom && handleGeom.source.w >= 13 && handleGeom.source.h >= 13 && handleGeom.target.w >= 13 && handleGeom.target.h >= 13);
      const flowOk = initialEdges === 1 && afterFirstDelete === 0 && afterConnect === 1 && afterSecondDelete === 0 && afterRedrag === 1;
      return {
        model: expectedModel,
        passed: classOk && sizeOk && flowOk,
        classOk,
        sizeOk,
        counts: { initialEdges, afterFirstDelete, afterConnect, afterSecondDelete, afterRedrag },
        sourceClasses: handleGeom?.source.classes ?? '',
        targetClasses: handleGeom?.target.classes ?? '',
      };
    };
    const sides = await testPortModel('base', 'sides');
    const foot = await testPortModel('reach-foot-ports', 'foot');
    report.checks.ports_pointer = { passed: sides.passed && foot.passed, sides, foot };
    log('ports pointer:', report.checks.ports_pointer.passed ? 'PASS' : 'FAIL', { sides: sides.counts, foot: foot.counts });
  }

  // --- 6. 200-EDGE PANNING BENCHMARK (GRAPH-08 #189) ---
  if (ENABLED.has('bench')) {
    log('running 200-edge panning frame-time benchmark...');
    const measurePan = async (packId) => {
      await applyPack(packId, 'full', 'light');
      await ui.clickId('sidebar-flow-flw_reach_bench_200');
      await ui.waitFor('200 edges rendered', `document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge').length >= 200`, 20000);
      await ui.clickId('flow-canvas-fit-view');
      await ui.settle();
      const edgeCount = await ui.evaluate(`document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge').length`);
      const pane = await ui.evaluate(`(() => {
        const r = document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__pane').getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
      })()`);
      // Warm-up pan.
      await ui.drag({ x: pane.x - 80, y: pane.y }, { x: pane.x + 80, y: pane.y }, 10);
      await sleep(120);
      // Start rAF sampler inside the page while performing 3 steady pan sweeps.
      await ui.evaluate(`(() => {
        window.__panDeltas = [];
        window.__panRunning = true;
        let last = performance.now();
        const tick = (now) => {
          if (!window.__panRunning) return;
          window.__panDeltas.push(now - last);
          last = now;
          requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
        return true;
      })()`);
      for (let sweep = 0; sweep < 3; sweep += 1) {
        const dir = sweep % 2 === 0 ? 1 : -1;
        await ui.drag({ x: pane.x - 140 * dir, y: pane.y - 40 }, { x: pane.x + 140 * dir, y: pane.y + 40 }, 16);
      }
      const deltas = await ui.evaluate(`(() => { window.__panRunning = false; return window.__panDeltas.slice(1); })()`);
      return { edgeCount, deltas };
    };
    const baseRun = await measurePan('base');
    const themedPacks = ['extreme-dock', 'extreme-rail', ...extraIds];
    const comparisons = [];
    for (const packId of themedPacks) {
      const run = await measurePan(packId);
      const ev = evaluatePanBenchmark(baseRun.deltas, run.deltas);
      comparisons.push({ pack: packId, edgeCount: run.edgeCount, ...ev });
      log('pan bench', packId, ev.passed ? 'PASS' : 'FAIL', `base=${ev.baseMedianMs}ms themed=${ev.themedMedianMs}ms (${ev.deltaPct}%)`);
    }
    report.checks.pan_benchmark = {
      passed: baseRun.edgeCount >= 200 && comparisons.every((c) => c.passed),
      baseEdgeCount: baseRun.edgeCount,
      comparisons,
    };
  }

  // --- 7. NO-CHANGE CHECK (SAME_LEVELS=4, SAME_PIXELS=100) ---
  if (ENABLED.has('nochange')) {
    log(`running no-change check (SAME_LEVELS=${SAME_LEVELS}, SAME_PIXELS=${SAME_PIXELS})...`);
    const captureBaseSet = async (dir) => {
      mkdirSync(dir, { recursive: true });
      await applyPack('base', 'full', 'light');
      const items = [
        { name: 'home', open: () => ui.clickId('nav-item-home') },
        { name: 'settings', open: async () => { await ui.clickId('nav-item-settings'); await ui.clickId('settings-nav-appearance'); } },
        { name: 'flow', open: async () => { await ui.clickId('sidebar-flow-flw_trading_desk'); await ui.waitFor('flow', `Boolean(document.querySelector('[data-testid="dedicated-flow-graph-view"]'))`, 10000); await ui.clickId('flow-canvas-fit-view'); } },
        { name: 'session', open: openSessionBoard },
      ];
      const files = [];
      for (const { name, open } of items) {
        await open();
        await ui.settle();
        await ui.freeze();
        await ui.evaluate(STEADY_IDS);
        const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
        const file = join(dir, `${name}.png`);
        writeFileSync(file, Buffer.from(data, 'base64'));
        files.push(`${name}.png`);
      }
      return files;
    };
    const curDir = join(work, 'nochange-a');
    const files = await captureBaseSet(curDir);
    const refDir = BASELINE_DIR && existsSync(BASELINE_DIR) ? BASELINE_DIR : join(work, 'nochange-b');
    if (refDir !== BASELINE_DIR) await captureBaseSet(refDir);
    const diffs = [];
    for (const f of files) {
      const aPath = join(curDir, f);
      const bPath = join(refDir, f);
      if (!existsSync(bPath)) { diffs.push({ file: f, error: 'missing in reference' }); continue; }
      const pa = decodePng(readFileSync(aPath));
      const pb = decodePng(readFileSync(bPath));
      const d = pa.width === pb.width && pa.height === pb.height ? pixelDifference(pa, pb) : { pixels: -1, max: 255 };
      const ok = d.pixels >= 0 && d.max <= SAME_LEVELS && d.pixels <= SAME_PIXELS;
      diffs.push({ file: f, pixels: d.pixels, max: d.max, ok });
    }
    report.checks.no_change = {
      passed: diffs.every((d) => d.ok),
      mode: BASELINE_DIR ? 'baseline' : 'repeat-determinism',
      same_levels: SAME_LEVELS,
      same_pixels: SAME_PIXELS,
      files: diffs,
    };
    log('no-change:', report.checks.no_change.passed ? 'PASS' : 'FAIL', diffs);
  }

  report.passed = Object.values(report.checks).every((c) => c.passed === true);
  writeFileSync(join(OUT, 'theme-reach-report.json'), `${JSON.stringify(report, null, 2)}\n`);
  const summaryLines = [
    `result: ${report.passed ? 'PASS' : 'FAIL'}`,
    ...Object.entries(report.checks).map(([k, v]) => `${k}: ${v.passed ? 'PASS' : 'FAIL'}`),
    `screenshots: ${shots.length}`,
    `problems: ${problems.length}`,
    ...problems.slice(0, 20),
  ];
  writeFileSync(join(OUT, 'console.txt'), `${summaryLines.join('\n')}\n`);
  log('done:', report.passed ? 'PASS' : 'FAIL', `screenshots=${shots.length} problems=${problems.length}`);
  cdp.close();
  process.exit(report.passed ? 0 : 1);
}

main().catch((err) => {
  console.error('theme-reach driver failed:', err?.stack ?? err);
  process.exit(1);
});
