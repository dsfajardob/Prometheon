// The ten-screen capture of the themes epic (KIT-01, docs/plan/LINE-C-THEMES-BUILD.md §F.3, §F.6).
//
//   [THEME_DIRS=<dir>[:<dir>...]] [THEME_PACK=<id>] [CAPTURE_PORTS="3967 5967 9367"] \
//     scripts/orchestration/capture.sh <checkout> <out> scripts/orchestration/theme-screens.driver.mjs
//
// capture.sh must give the daemon the stand-in Git identity Capture <capture@example.com> (export
// GIT_CONFIG_GLOBAL=<a file naming it> and GIT_CONFIG_NOSYSTEM=1 where its own setup does not);
// the driver stops when Home shows any other identity.
//
// Seeds the app capture.sh started with tests/fixtures/theme-screens (public API, fake CLIs only),
// installs the theme folders of THEME_DIRS through the public theme routes and applies THEME_PACK,
// then takes the ten screens of the theme proposals in dark and in light at 1440x900:
// <out>/<pack>/<nn>-<name>-<mode>.png and a full-page twin <nn>-<name>-<mode>-full.png, beside
// manifest.json (what was captured, of which look, and what failed). <pack> is "builtin" while no
// pack is applied. The page clock is fixed and the daemon's times are moved to it
// (tests/fixtures/theme-screens/page-clock.mjs), as is the out folder in paths, and ids made
// anew on every run read as stand-ins; infinite animations are taken off and finite ones finished,
// fonts and pictures are loaded, and the pointer rests in a corner, so a
// second run gives the same pictures.
import { execFileSync } from 'node:child_process';
import { mkdirSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { seed } from '../../tests/fixtures/theme-screens/seed.mjs';
import { STEADY_IDS, pageClockSource } from '../../tests/fixtures/theme-screens/page-clock.mjs';

const { CDP_PORT = '9317', VITE_PORT = '5917', DAEMON_PORT = '3917' } = process.env;
const APP = `http://127.0.0.1:${VITE_PORT}/`;
const DAEMON = `http://127.0.0.1:${DAEMON_PORT}`;
const W = 1440;
const H = 900;
const REST = { x: W - 1, y: H - 1 };
const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);

/** capture.sh hands the driver its ports only: the out folder is the parent of the daemon's work folder. */
function outFolder() {
  if (process.env.THEME_CAPTURE_OUT) return process.env.THEME_CAPTURE_OUT;
  const ps = execFileSync('ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
  const line = ps.split('\n').find((l) => l.includes('flow-daemon') && l.includes(`--port ${DAEMON_PORT}`));
  const dataDir = line?.match(/--data-dir (\S+)/)?.[1];
  if (!dataDir) throw new Error(`no flow-daemon on port ${DAEMON_PORT}`);
  return dirname(dirname(dataDir));
}

async function api(method, path, body) {
  const res = await fetch(`${DAEMON}${path}`, {
    method, headers: { origin: APP.slice(0, -1), 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${text.slice(0, 400)}`), { status: res.status });
  return text ? JSON.parse(text) : null;
}

async function connect() {
  const page = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/new?about:blank`, { method: 'PUT' })).json();
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let next = 1;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(msg.error.message)); else resolve(msg.result ?? {});
    } else if (msg.method) for (const l of listeners) l(msg.method, msg.params ?? {});
  };
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = next++;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
  return { send, on: (fn) => listeners.push(fn), close: () => ws.close() };
}

async function main() {
  const seedRef = Math.floor(Date.now() / 1000) * 1000;
  const OUT = outFolder();
  const work = join(OUT, 'work');
  const cdp = await connect();
  const problems = [];
  // Requests in flight, by when they started; one open longer than a few seconds is a long poll
  // or a stream, which never ends and says nothing about the page being ready.
  const inflight = new Map();
  const loading = () => [...inflight.values()].some((t) => Date.now() - t < 4000);
  cdp.on((method, p) => {
    if (method === 'Network.requestWillBeSent' && p.type !== 'WebSocket' && p.type !== 'EventSource') inflight.set(p.requestId, Date.now());
    if (method === 'Network.loadingFinished' || method === 'Network.loadingFailed') inflight.delete(p.requestId);
    if (method === 'Runtime.exceptionThrown') problems.push(`[exception] ${p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text}`);
    if (method === 'Runtime.consoleAPICalled' && p.type === 'error') problems.push(`[console.error] ${(p.args ?? []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 300)}`);
    if (method === 'Network.responseReceived' && p.response.status >= 400) problems.push(`[HTTP ${p.response.status}] ${p.response.url}`);
  });
  for (const d of ['Page', 'Runtime', 'Network']) await cdp.send(`${d}.enable`);
  await cdp.send('Emulation.setDeviceMetricsOverride', { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await cdp.send('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp.send('Emulation.setLocaleOverride', { locale: 'en-US' });
  await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: pageClockSource(seedRef, [...new Set([realpathSync(work), work])]) });

  const evaluate = async (expression) => {
    const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result?.value;
  };
  const waitFor = async (label, expression, ms = 15000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      const v = await evaluate(expression).catch(() => null);
      if (v) return v;
      await sleep(150);
    }
    throw new Error(`timed out waiting for ${label}`);
  };
  const mouse = async (type, { x, y }, extra = {}) => cdp.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1, ...extra });
  /** Clicks the first element `finder` (a function source) returns once it stops moving, then rests the pointer. */
  const click = async (label, finder, ms) => {
    const at = await waitFor(label, `(async () => { const where = () => { const el = (${finder})(); if (!el) return null; el.scrollIntoView({ block: 'center' });
      const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0 ? { x: r.left + r.width / 2, y: r.top + r.height / 2 } : null; };
      const a = where(); await new Promise((r) => setTimeout(r, 250)); const b = where();
      return a && b && a.x === b.x && a.y === b.y ? b : null; })()`, ms);
    await mouse('mouseMoved', at, { button: 'none', clickCount: 0 });
    await mouse('mousePressed', at, { buttons: 1 });
    await mouse('mouseReleased', at);
    await mouse('mouseMoved', REST, { button: 'none', clickCount: 0 });
  };
  const byId = (id, inner = '') => `() => document.querySelector(${JSON.stringify(`[data-testid="${id}"]${inner}`)})`;
  const clickId = (id, inner) => click(id, byId(id, inner));

  /** Waits until nothing loads and nothing changes on the page, the fonts and pictures included. */
  const settle = async () => {
    const end = Date.now() + 8000;
    let quietSince = Date.now();
    await evaluate(`window.__mutations = 0; window.__observer ??= new MutationObserver((m) => { window.__mutations += m.length; });
      window.__observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true }); true`);
    while (Date.now() < end) {
      const busy = loading() || (await evaluate(`(() => { const n = window.__mutations; window.__mutations = 0;
        return n > 0 || document.fonts.status !== 'loaded' || [...document.images].some((i) => !i.complete); })()`));
      if (busy) quietSince = Date.now();
      else if (Date.now() - quietSince > 600) break;
      await sleep(100);
    }
  };
  /** Takes infinite animations off (the page shows its resting look) and finishes the others, also those started since. */
  const freeze = () => evaluate(`(async () => { await document.fonts.ready;
    for (let pass = 0; pass < 2; pass += 1) {
      for (const a of document.getAnimations()) {
        if (a.effect?.getTiming?.().iterations === Infinity) a.cancel(); else { try { a.finish(); } catch { a.cancel(); } }
      }
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    } return true; })()`);

  const seeded = await seed({ api, work, seedRef, log });
  log('seeded', JSON.stringify(seeded.sessions));

  // The look: install the theme folders and apply THEME_PACK, or say why the built-in look is shown.
  let pack = 'builtin';
  let note = 'the built-in look';
  const dirs = (process.env.THEME_DIRS ?? '').split(':').filter(Boolean);
  const wanted = process.env.THEME_PACK ?? '';
  const themesRoute = await api('GET', '/api/themes').then(() => true, (e) => (e.status === 404 || e.status === 405 ? false : Promise.reject(e)));
  if (!themesRoute) {
    note = `the built-in look: this core has no theme routes yet (GET /api/themes answers 404)${dirs.length > 0 || wanted ? `, so ${wanted || dirs.join(', ')} was not installed` : ''}`;
  } else {
    for (const path of dirs) {
      const source = { kind: 'folder', path };
      const preview = await api('POST', '/api/themes/preview', source);
      if (preview.unchanged) continue;
      const done = await api('POST', '/api/themes', { source, confirmed_notice_hash: preview.notice_hash ?? preview.notice?.hash, replace: Boolean(preview.replaces_version) });
      log('installed', basename(path), done?.id ?? '', done?.version ?? '', done?.author ?? '');
    }
    if (wanted) { pack = wanted; note = `the pack ${wanted}`; }
  }
  log('capturing', note);
  const settings = await api('GET', '/api/settings');
  const appearance = (mode) => ({ ...(settings?.appearance ?? {}), theme: mode, ...(pack !== 'builtin' ? { theme_pack: pack } : {}) });

  const session = (key) => seeded.sessions[key];
  const openSession = async (key, tab) => {
    const id = session(key);
    await clickId('nav-item-home');
    const ways = [`home-running-${id}"] button`, `home-continue-session-${id}"]`, `sidebar-session-${id}"]`, `home-history-row-${id}"]`].map((w) => `[data-testid="${w}`);
    await click(`a way into session ${key}`, `() => ${JSON.stringify(ways)}.map((w) => document.querySelector(w)).find(Boolean)`);
    await clickId(`session-tab-${tab}`);
    await waitFor(`session ${key} ${tab}`, `Boolean(document.querySelector('[data-testid="session-tab-${tab}"][aria-selected="true"], [data-testid="session-tab-${tab}"][data-state="active"], [data-testid="session-tab-${tab}"][aria-current]'))`, 8000).catch(() => null);
  };
  const SCREENS = [
    ['01', 'home', async () => { await clickId('nav-item-home'); await waitFor('home', byId('home-overview-page')); }],
    ['02', 'agents', async () => {
      await clickId('nav-item-agents');
      await waitFor('agents and the CLI pills', `document.querySelectorAll('[data-testid^="provider-pill-"]').length >= 6 && !document.querySelector('[data-testid="refresh-clis-button"]:disabled')`);
    }],
    ['03', 'harness', async () => {
      await click('the Antigravity pill', `() => [...document.querySelectorAll('[data-testid^="provider-pill-"]')].find((el) => /antigravity/i.test(el.textContent + el.getAttribute('data-testid')))`);
      await waitFor('harness screen', byId('harness-screen-shell'));
      await clickId('harness-command-run-/usage');
      await waitFor('quota meters', `document.querySelectorAll('[data-testid="usage-window-meter"]').length >= 4`);
    }],
    ['04', 'flow', async () => {
      await clickId('nav-item-flows');
      await clickId('open-created-flow-flw_trading_desk');
      await waitFor('flow editor', `document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] [data-node-kind="Agent"]').length >= 3
        && document.querySelectorAll('[data-testid="dedicated-flow-graph-view"] .react-flow__edge').length >= 4`);
    }],
    ['05', 'live', () => openSession('level', 'turn')],
    ['06', 'graph', async () => { await openSession('level', 'graph'); await waitFor('the graph lines', `document.querySelectorAll('.react-flow__edge').length >= 3`); }],
    ['07', 'question', () => openSession('headline', 'turn')],
    ['08', 'board', () => openSession('launch', 'board')],
    ['09', 'summary', () => openSession('launch', 'summary')],
    ['10', 'settings', async () => { await clickId('nav-item-settings'); await clickId('settings-nav-orchestrator'); }],
  ];

  const dir = join(OUT, pack);
  mkdirSync(dir, { recursive: true });
  const shots = [];
  const shoot = async (file) => {
    await freeze();
    await evaluate(STEADY_IDS);
    const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
    writeFileSync(join(dir, file), Buffer.from(data, 'base64'));
  };
  for (const mode of ['dark', 'light']) {
    await api('PATCH', '/api/settings', { appearance: appearance(mode) });
    await cdp.send('Page.navigate', { url: APP });
    await waitFor('the app', `Boolean(document.querySelector('[data-testid="flow-workbench"]'))`, 30000);
    // The mode, and the notification question answered once already: it would otherwise come up
    // a minute after a session starts, over whichever screen is open then.
    await evaluate(`localStorage.setItem('prometheon.theme.v1', '${mode}'); localStorage.setItem('prometheon.notifications.asked.v1', '1'); true`);
    await cdp.send('Page.reload', {});
    await waitFor(`the app in ${mode}`, `Boolean(document.querySelector('[data-testid="flow-workbench"]')) && document.documentElement.classList.contains('dark') === ${mode === 'dark'}`, 30000);
    // capture.sh gives the daemon a stand-in Git identity; never keep pictures of a real one.
    const who = await waitFor('the commit identity', `document.querySelector('[data-testid="home-commit-identity-label"]')?.textContent`, 8000).catch(() => '');
    if (who && !String(who).includes('capture@example.com')) throw new Error(`Home shows the Git identity "${who}", not the stand-in Capture <capture@example.com>: give capture.sh GIT_CONFIG_GLOBAL naming it`);
    if (!who) problems.push('[identity] Home shows no commit identity to check');
    const active = await evaluate(`document.documentElement.dataset.themePack ?? null`);
    if (pack !== 'builtin' && active !== pack) problems.push(`[look] ${pack} was asked for, the page wears ${active ?? 'no pack'} (${mode})`);
    for (const [nn, name, open] of SCREENS) {
      const file = `${nn}-${name}-${mode}`;
      try {
        await open();
        await settle();
        await shoot(`${file}.png`);
        // The twin: the window grown to the height of the tallest scrolled area, so nothing is cut.
        const extra = await evaluate(`Math.max(0, ...[...document.querySelectorAll('*')].filter((el) => el.clientWidth > 400
          && /(auto|scroll)/.test(getComputedStyle(el).overflowY)).map((el) => el.scrollHeight - el.clientHeight))`);
        if (extra > 1) {
          await cdp.send('Emulation.setDeviceMetricsOverride', { width: W, height: Math.min(H + extra, 6000), deviceScaleFactor: 1, mobile: false });
          await settle();
        }
        await shoot(`${file}-full.png`);
        if (extra > 1) await cdp.send('Emulation.setDeviceMetricsOverride', { width: W, height: H, deviceScaleFactor: 1, mobile: false });
        shots.push({ file, full_height: H + Math.min(extra, 6000 - H) });
        log('saved', file, extra > 1 ? `(full ${H + extra}px)` : '');
      } catch (err) {
        const ids = await evaluate(`[...document.querySelectorAll('[data-testid]')].map((e) => e.dataset.testid).filter((t) => /page|view|tab|shell/.test(t)).slice(0, 30).join(' ')`).catch(() => '');
        problems.push(`[screen] ${file}: ${err.message} (on screen: ${ids})`);
        log('FAILED', file, err.message);
        await cdp.send('Emulation.setDeviceMetricsOverride', { width: W, height: H, deviceScaleFactor: 1, mobile: false });
      }
    }
  }
  const manifest = { look: note, pack, seed: seeded, captured: shots, problems };
  writeFileSync(join(dir, 'manifest.json'), JSON.stringify(manifest, null, 2));
  writeFileSync(join(OUT, 'console.txt'), [`look: ${note}`, `pictures: ${shots.length * 2} in ${dir}`, `problems: ${problems.length}`, ...problems].join('\n'));
  log(`done: ${shots.length}/20 screens, ${problems.length} problems; ${note}`);
  cdp.close();
  process.exit(0);
}

main().catch((err) => { console.error('theme-screens driver failed:', err?.stack ?? err); process.exit(1); });
