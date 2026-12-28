// PLUGVIEW-03 real-browser multi-theme plugin view verification driver (Spec §9.5).
// Invoked via `scripts/orchestration/capture.sh` (directly or through `scripts/themed-views-check.mjs`).
//
// Env:
//   THEMED_VIEWS_PLUGIN       Absolute path to plugin folder (default: tests/fixtures/plugins/view-gallery)
//   THEMED_VIEWS_THEMES       Path-delimiter separated theme folders (or "base"); empty => base + 3 extreme fixtures
//   THEMED_VIEWS_MODES        Optional comma-separated modes (light, dark)
//   THEMED_VIEWS_NO_BASE      "1" to omit base when THEMED_VIEWS_THEMES is given
//   THEMED_VIEWS_NO_EXTREME   "1" to disable auto-adding extreme-topbar when no theme picks alt nav/card
//   THEMED_VIEWS_SEED_ACTION  Optional action id to run once after enabling the plugin
//   THEMED_VIEWS_ERROR_ACTION Optional action id to trigger to verify error-state display
//   THEMED_VIEWS_OUT          Output directory (auto-resolved from daemon --data-dir when omitted)
import { execFileSync } from 'node:child_process';
import { mkdirSync, realpathSync, writeFileSync } from 'node:fs';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { VIEWPORT_H, VIEWPORT_W, connectCdp, createBrowserHelpers, sleep } from '../../tests/fixtures/theme-reach/cdp.mjs';
import { isTestIdVisibleExpr } from '../../tests/fixtures/theme-reach/nav-helpers.mjs';
import { SHOWN_FOLDER, STEADY_IDS, pageClockSource } from '../../tests/fixtures/theme-screens/page-clock.mjs';
import {
  collectSurfaceSnapshotExpr,
  evaluateSurfaceSnapshot,
  readContractPartNames,
} from '../../tests/fixtures/themed-views/checks.mjs';
import {
  GALLERY_NODE_ID,
  createDaemonApi,
  installAndEnablePlugin,
  installThemeFolder,
  probeSurfaceNonEmpty,
  seedThemedViewsWorkspace,
} from '../../tests/fixtures/themed-views/seed.mjs';
import {
  groupSurfacesBySlot,
  readPluginManifest,
  resolveThemeRunList,
  resolveThemedRevealTriggers,
} from '../../tests/fixtures/themed-views/themes.mjs';

const { CDP_PORT = '9317', VITE_PORT = '5917', DAEMON_PORT = '3917' } = process.env;
const APP = `http://127.0.0.1:${VITE_PORT}/`;
const DAEMON = `http://127.0.0.1:${DAEMON_PORT}`;
const CHECKOUT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const FIXTURES_THEMES = join(CHECKOUT, 'tests/fixtures/themes');
const CONTRACT_PATH = join(CHECKOUT, 'definitions/theme-contract.json');
const DEFAULT_PLUGIN = join(CHECKOUT, 'tests/fixtures/plugins/view-gallery');
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), '[themed-views]', ...a);

function outFolder() {
  if (process.env.THEMED_VIEWS_OUT) return resolve(process.env.THEMED_VIEWS_OUT);
  const ps = execFileSync('ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
  const line = ps.split('\n').find((l) => l.includes('flow-daemon') && l.includes(`--port ${DAEMON_PORT}`));
  const dataDir = line?.match(/--data-dir (\S+)/)?.[1];
  if (!dataDir) throw new Error(`no flow-daemon on port ${DAEMON_PORT}`);
  return dirname(dirname(dataDir));
}

const api = createDaemonApi(DAEMON, APP.slice(0, -1));

async function main() {
  const seedRef = Math.floor(Date.now() / 1000) * 1000;
  const OUT = outFolder();
  const work = join(OUT, 'work');
  const shotDir = join(OUT, 'screenshots');
  mkdirSync(shotDir, { recursive: true });

  const pluginDir = resolve(process.env.THEMED_VIEWS_PLUGIN || DEFAULT_PLUGIN);
  const pluginMeta = readPluginManifest(pluginDir);
  const requestedThemes = (process.env.THEMED_VIEWS_THEMES ?? '').split(delimiter).map((s) => s.trim()).filter(Boolean);
  const requestedModes = (process.env.THEMED_VIEWS_MODES ?? '').split(',').map((s) => s.trim()).filter(Boolean);
  const themeRuns = resolveThemeRunList({
    requestedThemes,
    fixturesThemesDir: FIXTURES_THEMES,
    includeBase: process.env.THEMED_VIEWS_NO_BASE !== '1',
    autoExtreme: process.env.THEMED_VIEWS_NO_EXTREME !== '1',
    requestedModes: requestedModes.length > 0 ? requestedModes : null,
  });
  const validParts = new Set(readContractPartNames(CONTRACT_PATH));
  const surfacesBySlot = groupSurfacesBySlot(pluginMeta.surfaces);

  const cdp = await connectCdp(CDP_PORT);
  const problems = [];
  const inflight = new Map();
  const loading = () => [...inflight.values()].some((t) => Date.now() - t < 4000);
  cdp.on((method, p) => {
    if (method === 'Network.requestWillBeSent' && p.type !== 'WebSocket' && p.type !== 'EventSource') inflight.set(p.requestId, Date.now());
    if (method === 'Network.loadingFinished' || method === 'Network.loadingFailed') inflight.delete(p.requestId);
    if (method === 'Runtime.exceptionThrown') problems.push(`[exception] ${p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text}`);
    if (method === 'Runtime.consoleAPICalled' && p.type === 'error') {
      problems.push(`[console.error] ${(p.args ?? []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 260)}`);
    }
  });
  for (const d of ['Page', 'Runtime', 'Network']) await cdp.send(`${d}.enable`);
  await cdp.send('Emulation.setDeviceMetricsOverride', { width: VIEWPORT_W, height: VIEWPORT_H, deviceScaleFactor: 1, mobile: false });
  await cdp.send('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp.send('Emulation.setLocaleOverride', { locale: 'en-US' });
  await cdp.send('Page.addScriptToEvaluateOnNewDocument', {
    source: pageClockSource(seedRef, [...new Set([realpathSync(work), work])]),
  });

  const ui = createBrowserHelpers(cdp, loading);
  const revealAndClick = async (testId, ms = 15000) => {
    const triggers = resolveThemedRevealTriggers(testId);
    if (triggers.length > 0 && !(await ui.evaluate(isTestIdVisibleExpr(testId)).catch(() => false))) {
      for (const trig of triggers) {
        if (await ui.evaluate(isTestIdVisibleExpr(trig)).catch(() => false)) {
          await ui.clickRawId(trig, 6000);
          await ui.waitFor(`${testId} via ${trig}`, isTestIdVisibleExpr(testId), 6000).catch(() => undefined);
          if (await ui.evaluate(isTestIdVisibleExpr(testId)).catch(() => false)) break;
        }
      }
    }
    await ui.clickRawId(testId, ms);
  };

  const shots = [];
  const saveShot = async (name) => {
    const safe = name.replace(/[^a-zA-Z0-9._-]+/g, '_');
    await ui.settle();
    await ui.freeze();
    await ui.evaluate(STEADY_IDS);
    const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
    const file = join(shotDir, `${safe}.png`);
    writeFileSync(file, Buffer.from(data, 'base64'));
    shots.push(`screenshots/${safe}.png`);
    return `screenshots/${safe}.png`;
  };

  // Seed fixture project, agent, flow, session, install & enable plugin, and install theme packs.
  const seeded = await seedThemedViewsWorkspace({ api, work, checkout: CHECKOUT, log });
  await installAndEnablePlugin({
    api,
    pluginDir,
    project: seeded.project,
    seedAction: process.env.THEMED_VIEWS_SEED_ACTION || null,
    log,
  });

  const nonEmptyBySurface = new Map();
  for (const s of pluginMeta.surfaces) {
    nonEmptyBySurface.set(s.id, await probeSurfaceNonEmpty(api, pluginMeta.pluginId, seeded.project.id, s));
  }
  const stageRoot = join(work, 'staged-themes');
  for (const t of themeRuns) {
    if (t.dir) await installThemeFolder(api, t.dir, log, stageRoot);
  }

  const errorAction = process.env.THEMED_VIEWS_ERROR_ACTION || (pluginMeta.pluginId === 'view-gallery' ? 'trigger_error' : null);

  const applyTheme = async (packId, mode) => {
    const cur = (await api('GET', '/api/settings'))?.appearance ?? {};
    await api('PATCH', '/api/settings', { appearance: { ...cur, theme: mode, theme_pack: packId, effects: 'full' } });
    await cdp.send('Page.navigate', { url: APP });
    await ui.waitFor('workbench', `document.querySelector('[data-testid="flow-workbench"]')`, 30000);
    const flowWs = { [seeded.flowId]: `${SHOWN_FOLDER}/projects/gallery-ws` };
    await ui.evaluate(`localStorage.setItem('prometheon.theme.v1', ${JSON.stringify(mode)});
      localStorage.setItem('prometheon.notifications.asked.v1', '1');
      localStorage.setItem('prometheon.flowWorkspaces.v1', ${JSON.stringify(JSON.stringify(flowWs))}); true`);
    const loaded = new Promise((done) => {
      const timer = setTimeout(done, 8000);
      cdp.on((method) => { if (method === 'Page.loadEventFired') { clearTimeout(timer); done(); } });
    });
    await cdp.send('Page.reload', {});
    await loaded;
    await sleep(150);
    await ui.waitFor(
      `workbench (${packId}/${mode})`,
      `document.querySelector('[data-testid="flow-workbench"]') && document.documentElement.classList.contains('dark') === ${mode === 'dark'}`,
      30000,
    );
    if (packId !== 'base') {
      await ui.waitFor(`pack ${packId}`, `document.documentElement.dataset.themePack === ${JSON.stringify(packId)}`, 15000);
    } else {
      await ui.waitFor('base pack', `!document.documentElement.dataset.themePack || document.documentElement.dataset.themePack === 'base'`, 15000);
    }
    await ui.settle();
  };

  const waitSurfacesLoaded = async (surfaces) => {
    const ids = surfaces.map((s) => s.id);
    await ui.waitFor(
      `surfaces loaded (${ids.slice(0, 3).join(',')})`,
      `${JSON.stringify(ids)}.every((id) => {
        const el = document.querySelector('[data-testid="plugin-surface-' + id + '"]');
        return Boolean(el && (el.querySelector('[data-testid^="plugin-view-"]') || el.querySelector('p.text-status-error')));
      })`,
      20000,
    );
    await ui.settle();
  };

  const checkSurface = async (theme, mode, surface, extra = {}) => {
    // Prime keyboard focus modality so `:focus-visible` rings render during control focus checks.
    await ui.pressKey('Shift', 'ShiftLeft', 16);
    const snap = await ui.evaluate(collectSurfaceSnapshotExpr({
      surfaceId: surface.id,
      slot: surface.slot,
      viewKind: surface.view,
      expectNonEmpty: Boolean(nonEmptyBySurface.get(surface.id)),
      expectedPackId: theme.id,
      expectErrorNotice: Boolean(extra.expectErrorNotice),
    }));
    const ev = evaluateSurfaceSnapshot(snap, { validParts, expectedDurations: theme.expectedDurations });
    return {
      surface_id: surface.id,
      title: surface.title,
      slot: surface.slot,
      view: surface.view,
      ...(extra.errorAction ? { error_action: extra.errorAction, status_notice: snap?.statusNoticeText ?? null } : {}),
      passed: ev.passed,
      metrics: ev.metrics,
      failures: ev.failures,
    };
  };

  const openFixtureProject = async () => {
    await revealAndClick(`workspace-switcher-item-${seeded.project.id}`);
    await ui.waitFor('project workspace', `Boolean(document.querySelector('[data-testid="project-workspace-view"]'))`, 15000);
  };

  const openFixtureSession = async () => {
    await revealAndClick('nav-item-home');
    await ui.settle();
    const sid = seeded.sessionId;
    const ways = [
      `[data-testid="home-running-${sid}"] button`,
      `[data-testid="home-continue-session-${sid}"]`,
      `[data-testid="home-history-row-${sid}"]`,
      `[data-testid="sidebar-session-${sid}"]`,
    ];
    const directFound = await ui.evaluate(`${JSON.stringify(ways)}.some((sel) => Boolean(document.querySelector(sel)))`);
    if (directFound) {
      await ui.click('fixture session', `() => ${JSON.stringify(ways)}.map((sel) => document.querySelector(sel)).find(Boolean)`);
    } else {
      await revealAndClick(`sidebar-project-expand-${seeded.project.id}`);
      await ui.clickRawId(`sidebar-session-${sid}`, 10000);
    }
    await ui.waitFor('session view region', `Boolean(document.querySelector('[data-testid="session-view-region"]'))`, 15000);
  };

  const results = [];
  for (const theme of themeRuns) {
    for (const mode of theme.runModes) {
      log(`checking theme=${theme.id} (${theme.navModel}/${theme.nodeCard}) mode=${mode}`);
      await applyTheme(theme.id, mode);
      const themeResult = {
        theme: theme.id,
        mode,
        source: theme.source,
        nav_model: theme.navModel,
        node_card: theme.nodeCard,
        slots: [],
        passed: true,
      };

      // Open fixture project once (required for project_section, agent_section, and app_page).
      await openFixtureProject();

      // 1. project_section
      if (surfacesBySlot.project_section.length > 0) {
        await ui.clickRawId('workspace-tab-settings');
        await waitSurfacesLoaded(surfacesBySlot.project_section);
        const surfaceChecks = [];
        for (const s of surfacesBySlot.project_section) {
          surfaceChecks.push(await checkSurface(theme, mode, s));
        }
        const shot = await saveShot(`${theme.id}-${mode}-project_section`);
        themeResult.slots.push({
          slot: 'project_section',
          passed: surfaceChecks.every((c) => c.passed),
          screenshot: shot,
          surfaces: surfaceChecks,
        });
      }

      // 2. agent_section
      if (surfacesBySlot.agent_section.length > 0) {
        await ui.clickRawId('workspace-tab-agents');
        await ui.waitFor('agents tab', `Boolean(document.querySelector('[data-testid="agent-card-${seeded.agentId}"]'))`, 15000);
        await ui.click(
          'gallery agent card name button',
          `() => document.querySelector('[data-testid="agent-card-${seeded.agentId}"] button[data-part="link"]') || document.querySelector('[data-testid="agent-card-${seeded.agentId}"] button')`,
        );
        await ui.waitFor('agent plugins section', `Boolean(document.querySelector('[data-testid="agent-plugins-section"]'))`, 15000);
        await waitSurfacesLoaded(surfacesBySlot.agent_section);
        const surfaceChecks = [];
        for (const s of surfacesBySlot.agent_section) {
          surfaceChecks.push(await checkSurface(theme, mode, s));
        }
        const shot = await saveShot(`${theme.id}-${mode}-agent_section`);
        themeResult.slots.push({
          slot: 'agent_section',
          passed: surfaceChecks.every((c) => c.passed),
          screenshot: shot,
          surfaces: surfaceChecks,
        });
        // Close agent editor before opening app_page dialogs.
        const closeBtn = `[data-testid="agent-profile-drawer"] nav button[data-part="link"]`;
        if (await ui.evaluate(`Boolean(document.querySelector(${JSON.stringify(closeBtn)}))`)) {
          await ui.click('close agent editor', `() => document.querySelector(${JSON.stringify(closeBtn)})`);
        } else {
          await ui.pressKey('Escape', 'Escape', 27);
        }
        await sleep(150);
      }

      // 3. app_page (one dialog per surface, plus error-state check on first surface offering errorAction)
      if (surfacesBySlot.app_page.length > 0) {
        let errorChecked = false;
        const appChecks = [];
        const appShots = [];
        for (const s of surfacesBySlot.app_page) {
          await revealAndClick(`nav-item-plugin-${pluginMeta.pluginId}-${s.id}`);
          await ui.waitFor(`plugin-page ${s.id}`, `Boolean(document.querySelector('[data-testid="plugin-page"] [data-testid="plugin-surface-${s.id}"]'))`, 15000);
          await waitSurfacesLoaded([s]);
          appChecks.push(await checkSurface(theme, mode, s));
          appShots.push(await saveShot(`${theme.id}-${mode}-app_page-${s.id}`));

          if (!errorChecked && errorAction && (s.actions ?? []).includes(errorAction)) {
            errorChecked = true;
            try {
              const directBtn = `[data-testid="plugin-surface-${s.id}"] [data-testid="plugin-action-${errorAction}"]`;
              if (!(await ui.evaluate(`Boolean(document.querySelector(${JSON.stringify(directBtn)}))`))) {
                await ui.clickRawId(`plugin-actions-menu-${s.id}`, 5000);
                await ui.waitFor(`menu action ${errorAction}`, `Boolean(document.querySelector('[data-testid="plugin-action-${errorAction}"]'))`, 6000);
              }
              await ui.clickRawId(`plugin-action-${errorAction}`, 5000);
              await ui.waitFor('error notice', `Boolean(document.querySelector('[data-testid="plugin-surface-${s.id}"] [role="status"]'))`, 10000);
              await ui.settle();
              appChecks.push(await checkSurface(theme, mode, s, { expectErrorNotice: true, errorAction }));
              appShots.push(await saveShot(`${theme.id}-${mode}-error_state-${s.id}`));
            } catch (err) {
              appChecks.push({
                surface_id: s.id,
                title: s.title,
                slot: s.slot,
                view: s.view,
                error_action: errorAction,
                passed: false,
                metrics: { textChecked: 0, minContrast: null, controlsChecked: 0, partsCount: 0 },
                failures: [{ category: 'error-state', message: `could not trigger error action "${errorAction}": ${err instanceof Error ? err.message : String(err)}` }],
              });
            }
          }

          await ui.pressKey('Escape', 'Escape', 27);
          await ui.waitFor('plugin-page closed', `!document.querySelector('[data-testid="plugin-page"]')`, 8000);
        }
        themeResult.slots.push({
          slot: 'app_page',
          passed: appChecks.every((c) => c.passed),
          screenshots: appShots,
          surfaces: appChecks,
        });
      }

      // 4. session_view_section
      if (surfacesBySlot.session_view_section.size > 0) {
        await openFixtureSession();
        for (const [sessionView, surfaces] of surfacesBySlot.session_view_section.entries()) {
          await ui.clickRawId(`session-tab-${sessionView}`);
          await waitSurfacesLoaded(surfaces);
          const surfaceChecks = [];
          for (const s of surfaces) {
            surfaceChecks.push(await checkSurface(theme, mode, s));
          }
          const shot = await saveShot(`${theme.id}-${mode}-session_view_section-${sessionView}`);
          themeResult.slots.push({
            slot: `session_view_section:${sessionView}`,
            passed: surfaceChecks.every((c) => c.passed),
            screenshot: shot,
            surfaces: surfaceChecks,
          });
        }
      }

      // 5. inspector_panel
      if (surfacesBySlot.inspector_panel.length > 0) {
        await revealAndClick(`sidebar-flow-${seeded.flowId}`);
        await ui.waitFor('flow editor', `Boolean(document.querySelector('[data-testid="dedicated-flow-graph-view"]'))`, 15000);
        await ui.waitFor('run button ready', `Boolean(document.querySelector('[data-testid="toolbar-run"]:not(:disabled)'))`, 15000);
        await ui.clickRawId('toolbar-run');
        await sleep(500);
        await ui.click(
          'gallery agent node',
          `() => document.querySelector('[data-testid="node-card-${GALLERY_NODE_ID}"]') || document.querySelector('[data-testid="dedicated-flow-graph-view"] [data-node-kind="Agent"]')`,
        );
        await ui.waitFor('node inspector drawer', `Boolean(document.querySelector('[data-testid="node-inspector-drawer"]'))`, 15000);
        await waitSurfacesLoaded(surfacesBySlot.inspector_panel);
        const surfaceChecks = [];
        for (const s of surfacesBySlot.inspector_panel) {
          surfaceChecks.push(await checkSurface(theme, mode, s));
        }
        const shot = await saveShot(`${theme.id}-${mode}-inspector_panel`);
        themeResult.slots.push({
          slot: 'inspector_panel',
          passed: surfaceChecks.every((c) => c.passed),
          screenshot: shot,
          surfaces: surfaceChecks,
        });
        if (await ui.evaluate(`Boolean(document.querySelector('[data-testid="toolbar-cancel"]'))`)) {
          await ui.clickRawId('toolbar-cancel');
          await sleep(300);
        }
      }

      themeResult.passed = themeResult.slots.every((s) => s.passed);
      results.push(themeResult);
      const failCount = themeResult.slots.flatMap((s) => s.surfaces).filter((c) => !c.passed).length;
      log(`theme=${theme.id} mode=${mode}: ${themeResult.passed ? 'PASS' : `FAIL (${failCount} failing surface checks)`}`);
    }
  }

  const report = {
    plugin: { id: pluginMeta.pluginId, name: pluginMeta.name, version: pluginMeta.version, surface_count: pluginMeta.surfaces.length },
    viewport: `${VIEWPORT_W}x${VIEWPORT_H}`,
    themes: results,
    screenshots: shots,
    problems,
    passed: results.length > 0 && results.every((r) => r.passed),
  };

  writeFileSync(join(OUT, 'themed-views-report.json'), `${JSON.stringify(report, null, 2)}\n`);
  const lines = [
    `plugin: ${pluginMeta.pluginId} (${pluginMeta.surfaces.length} surfaces)`,
    `result: ${report.passed ? 'PASS' : 'FAIL'}`,
    ...results.map((r) => {
      const fails = r.slots.flatMap((s) => s.surfaces).filter((c) => !c.passed);
      return `${r.theme} (${r.mode}, ${r.nav_model}/${r.node_card}): ${r.passed ? 'PASS' : `FAIL (${fails.length})`}`;
    }),
    `screenshots: ${shots.length}`,
    `problems: ${problems.length}`,
    ...problems.slice(0, 20),
  ];
  writeFileSync(join(OUT, 'console.txt'), `${lines.join('\n')}\n`);
  log('done:', report.passed ? 'PASS' : 'FAIL', `screenshots=${shots.length} problems=${problems.length}`);
  cdp.close();
  process.exit(report.passed ? 0 : 1);
}

main().catch((err) => {
  console.error('themed-views driver failed:', err?.stack ?? err);
  process.exit(1);
});
