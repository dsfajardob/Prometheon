// The ten-screen capture of the themes epic (KIT-01, docs/plan/LINE-C-THEMES-BUILD.md §F.3, §F.6;
// the screens and their states: tests/fixtures/theme-screens/screens.mjs).
//
//   [THEME_DIRS=<dir>[<path delimiter><dir>...]] [THEME_PACK=<id>] [THEME_EFFECTS=full|reduced] \
//   [THEME_PROPOSAL=<proposal folder>] [THEME_SCREENS=01,05] [CAPTURE_PORTS="3967 5967 9367"] \
//     scripts/orchestration/capture.sh <checkout> <out> scripts/orchestration/theme-screens.driver.mjs
//
// capture.sh gives the daemon the stand-in Git identity Capture <capture@example.com> and makes its
// work folder a repository of its own, so the data-folder line names the stand-in folder.
//
// Seeds the app capture.sh started (tests/fixtures/theme-screens: public API, fake CLIs only) in
// two steps, so Home is taken while nothing waits; installs the theme folders of THEME_DIRS and
// applies THEME_PACK and THEME_EFFECTS through the public routes; then takes each screen in dark
// and in light at 1440x900: <out>/<look>/<nn>-<name>-<mode>.png and a twin <nn>-<name>-<mode>-full.png,
// as tall as the proposal picture of THEME_PROPOSAL, or else as the screen's content. <look> is the
// pack ("builtin" while none is worn), with "-<effects>" when THEME_EFFECTS is set. Beside them,
// manifest.json, and console.txt in <out>; every path in them is relative.
//
// A THEME_DIRS, THEME_PACK or THEME_EFFECTS that cannot be shown stops the run before any picture.
// No picture is kept unless its screen reached its state: each screen waits for its own landmark,
// for the page to settle and for the look, and the page text is checked for the home folder, the
// account name, the checkout path and the real Git identity. A screen that fails leaves no file
// beside the pictures (what it showed goes to <out>/work/failed/ when it holds nothing private),
// the pictures of earlier runs are removed first, and any failure makes the exit code 1. The page
// clock, the out folder and ids made anew on every run read as stand-ins (page-clock.mjs);
// animations are taken off and the pointer rests in a corner, so a second run gives the same
// pictures (check with `node scripts/theme-compare.mjs --same <a> <b>`).
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, userInfo } from 'node:os';
import { delimiter, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { STAND_IN, prepare, seedSessions } from '../../tests/fixtures/theme-screens/seed.mjs';
import { SCREENS } from '../../tests/fixtures/theme-screens/screens.mjs';
import { SHOWN_FOLDER, STEADY_IDS, pageClockSource } from '../../tests/fixtures/theme-screens/page-clock.mjs';
import { ensureRevealed } from '../../tests/fixtures/theme-reach/nav-helpers.mjs';
import { pictureSize } from '../theme-compare.mjs';

const { CDP_PORT = '9317', VITE_PORT = '5917', DAEMON_PORT = '3917' } = process.env;
const APP = `http://127.0.0.1:${VITE_PORT}/`;
const DAEMON = `http://127.0.0.1:${DAEMON_PORT}`;
const CHECKOUT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const W = 1440;
const H = 900;
const REST = { x: W - 1, y: H - 1 };
const STRIP = '[data-testid="startup-warning-strip"]';
const sleep = (ms) => new Promise((done) => { setTimeout(done, ms); });
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
/** Stops the whole run: the look is not the one asked for, or the app is not safe to picture. */
class Stop extends Error {}

const EFFECTS = process.env.THEME_EFFECTS ?? '';
if (EFFECTS !== '' && EFFECTS !== 'full' && EFFECTS !== 'reduced') {
  console.error(`THEME_EFFECTS is full or reduced, not "${EFFECTS}"`);
  process.exit(2);
}
const ONLY = (process.env.THEME_SCREENS ?? '').split(',').filter(Boolean);
const PROPOSAL = process.env.THEME_PROPOSAL ? resolve(process.env.THEME_PROPOSAL) : null;

/** capture.sh hands the driver its ports only: the out folder is the parent of the daemon's work folder. */
function outFolder() {
  if (process.env.THEME_CAPTURE_OUT) return resolve(process.env.THEME_CAPTURE_OUT);
  const ps = execFileSync('ps', ['-axww', '-o', 'command='], { encoding: 'utf8' });
  const line = ps.split('\n').find((l) => l.includes('flow-daemon') && l.includes(`--port ${DAEMON_PORT}`));
  const dataDir = line?.match(/--data-dir (\S+)/)?.[1];
  if (!dataDir) throw new Stop(`no flow-daemon on port ${DAEMON_PORT}`);
  return dirname(dirname(dataDir));
}

/** What must never be on screen. The values stay in this process: a hit names what it was, never the value. */
function forbiddenText() {
  const ownGit = (key) => {
    const env = { ...process.env };
    delete env.GIT_CONFIG_GLOBAL;
    delete env.GIT_CONFIG_NOSYSTEM;
    try { return execFileSync('git', ['config', '--global', key], { env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim(); } catch { return ''; }
  };
  const word = (v) => new RegExp(`(?<![\\w.-])${v.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?![\\w-])`, 'g');
  const plain = (v) => ({ test: (s) => s.includes(v), replace: (s, label) => s.split(v).join(label) });
  const words = (v) => ({ test: (s) => s.search(word(v)) >= 0, replace: (s, label) => s.replace(word(v), label) });
  const list = [['the home folder', homedir(), plain], ['the account name', userInfo().username, words],
    ['the checkout path', CHECKOUT, plain], ['the checkout path', realpathSync(CHECKOUT), plain],
    ['the real Git user name', ownGit('user.name'), words], ['the real Git email', ownGit('user.email'), plain]];
  // Longest first, so a checkout path inside the home folder is masked as the checkout path.
  return list.filter(([, v]) => v.length >= 3 && v !== STAND_IN.name && v !== STAND_IN.email)
    .sort(([, a], [, b]) => b.length - a.length).map(([label, v, m]) => ({ label, match: m(v) }));
}

/** Text with each forbidden value written as <its label>, for what the run writes or prints. */
const masker = (forbidden) => (text) => forbidden.reduce((t, f) => f.match.replace(t, `<${f.label}>`), String(text));

async function api(method, path, body) {
  const res = await fetch(`${DAEMON}${path}`, {
    method, headers: { origin: APP.slice(0, -1), 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(60000),
  });
  const text = await res.text();
  if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${text.slice(0, 400)}`), { status: res.status });
  return text ? JSON.parse(text) : null;
}

async function connect() {
  const page = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/new?about:blank`, { method: 'PUT' })).json();
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((done, fail) => { ws.onopen = done; ws.onerror = fail; });
  let next = 1;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const { done, fail } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) fail(new Error(msg.error.message)); else done(msg.result ?? {});
    } else if (msg.method) for (const l of listeners) l(msg.method, msg.params ?? {});
  };
  // A call the browser never answers fails the run instead of waiting for capture.sh to kill it.
  const send = (method, params = {}) => new Promise((done, fail) => {
    const id = next++;
    const timer = setTimeout(() => { pending.delete(id); fail(new Error(`${method} got no answer in 60 s`)); }, 60000);
    pending.set(id, { done: (v) => { clearTimeout(timer); done(v); }, fail: (e) => { clearTimeout(timer); fail(e); } });
    ws.send(JSON.stringify({ id, method, params }));
  });
  return { send, on: (fn) => listeners.push(fn), close: () => ws.close() };
}

/** The look: install the theme folders and apply THEME_PACK and THEME_EFFECTS, or say why the built-in look is shown. */
async function chooseLook() {
  const dirs = (process.env.THEME_DIRS ?? '').split(delimiter).filter(Boolean);
  const wanted = process.env.THEME_PACK ?? '';
  /** @type {{ pack: string | null, effects: string | null, notes: string[] }} */
  const look = { pack: wanted || null, effects: null, notes: [] };
  const routes = await api('GET', '/api/themes').then(() => true, (e) => (e.status === 404 || e.status === 405 ? false : Promise.reject(e)));
  if (!routes) {
    if (dirs.length > 0 || wanted) throw new Stop(`${wanted ? `THEME_PACK=${wanted}` : 'THEME_DIRS'} cannot be shown: this core has no theme routes yet (GET /api/themes answers 404)`);
    look.notes.push('the built-in look: this core has no theme routes yet (GET /api/themes answers 404)');
  } else {
    for (const path of dirs) {
      const source = { kind: 'folder', path };
      const preview = await api('POST', '/api/themes/preview', source);
      if (preview.unchanged) continue;
      const done = await api('POST', '/api/themes', { source, confirmed_notice_hash: preview.notice?.notice_hash ?? preview.notice_hash, replace: Boolean(preview.replaces_version) });
      const m = done?.manifest ?? done ?? {};
      log('installed', m.id ?? '?', m.version ?? '?', 'by', m.author ?? '?');
    }
  }
  if (EFFECTS) {
    const before = (await api('GET', '/api/settings'))?.appearance ?? {};
    const kept = await api('PATCH', '/api/settings', { appearance: { ...before, effects: EFFECTS } })
      .then(() => api('GET', '/api/settings')).then((s) => s?.appearance?.effects === EFFECTS, () => false);
    if (!kept) throw new Stop(`THEME_EFFECTS=${EFFECTS} cannot be shown: this core does not keep appearance.effects`);
    look.effects = EFFECTS;
  }
  return look;
}

async function main() {
  const seedRef = Math.floor(Date.now() / 1000) * 1000;
  const OUT = outFolder();
  const work = join(OUT, 'work');
  rmSync(join(OUT, 'console.txt'), { force: true });
  const forbidden = forbiddenText();
  const mask = masker(forbidden);
  const screens = SCREENS.filter((s) => ONLY.length === 0 || ONLY.includes(s.nn));
  const cdp = await connect();
  const problems = [];
  const failed = [];
  const shots = [];
  let folder = null;
  /** @type {{ pack: string | null, effects: string | null, notes: string[] }} */
  let look = { pack: null, effects: null, notes: ['the look was not reached'] };
  // Requests in flight, by when they started; one open longer than a few seconds is a long poll
  // or a stream, which never ends and says nothing about the page being ready.
  const inflight = new Map();
  const loading = () => [...inflight.values()].some((t) => Date.now() - t < 4000);
  cdp.on((method, p) => {
    if (method === 'Network.requestWillBeSent' && p.type !== 'WebSocket' && p.type !== 'EventSource') inflight.set(p.requestId, Date.now());
    if (method === 'Network.loadingFinished' || method === 'Network.loadingFailed') inflight.delete(p.requestId);
    // Masked as they come: a stack or a dev-server address (/@fs/<absolute path>) can name the home folder.
    if (method === 'Runtime.exceptionThrown') problems.push(mask(`[exception] ${p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text}`));
    if (method === 'Runtime.consoleAPICalled' && p.type === 'error') problems.push(mask(`[console.error] ${(p.args ?? []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 300)}`));
    if (method === 'Network.responseReceived' && p.response.status >= 400 && !p.response.url.endsWith('/favicon.ico')) problems.push(mask(`[HTTP ${p.response.status}] ${p.response.url}`));
  });
  for (const d of ['Page', 'Runtime', 'Network']) await cdp.send(`${d}.enable`);
  const viewport = (height) => cdp.send('Emulation.setDeviceMetricsOverride', { width: W, height, deviceScaleFactor: 1, mobile: false });
  await viewport(H);
  await cdp.send('Emulation.setTimezoneOverride', { timezoneId: 'UTC' });
  await cdp.send('Emulation.setLocaleOverride', { locale: 'en-US' });
  await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: pageClockSource(seedRef, [...new Set([realpathSync(work), work])]) });

  const evaluate = async (expression) => {
    const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result?.value;
  };
  /** Waits until the page expression `expression` (never a function) is true. */
  const waitFor = async (label, expression, ms = 15000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if ((await evaluate(`Boolean(${expression})`).catch(() => false)) === true) return;
      await sleep(150);
    }
    throw new Error(`timed out waiting for ${label}`);
  };
  const mouse = (type, { x, y }, extra = {}) => cdp.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1, ...extra });
  /** Clicks the element `finder` (a function source) returns once it stops moving and nothing covers it, then rests the pointer. */
  const click = async (label, finder, ms = 15000) => {
    const where = `(async () => { const at = () => { const el = (${finder})(); if (!el) return null; el.scrollIntoView({ block: 'nearest' });
      const r = el.getBoundingClientRect(); if (r.width === 0 || r.height === 0) return null;
      const p = { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }; const top = document.elementFromPoint(p.x, p.y);
      return { ...p, covered: el.contains(top) ? null : (top ? top.tagName.toLowerCase() + (top.dataset.testid ? '#' + top.dataset.testid : '') : 'nothing') }; };
      const a = at(); await new Promise((r) => setTimeout(r, 250)); const b = at(); return a && b && a.x === b.x && a.y === b.y ? b : null; })()`;
    const end = Date.now() + ms;
    let at = null;
    let seen = null;
    while (!at && Date.now() < end) {
      seen = await evaluate(where).catch(() => null);
      if (seen && seen.covered === null) at = seen; else await sleep(100);
    }
    if (!at) throw new Error(`timed out waiting for ${label}${seen?.covered ? ` (covered by ${seen.covered})` : ''}`);
    await mouse('mouseMoved', at, { button: 'none', clickCount: 0 });
    await mouse('mousePressed', at, { buttons: 1 });
    await mouse('mouseReleased', at);
    await mouse('mouseMoved', REST, { button: 'none', clickCount: 0 });
  };
  const clickRawId = (id, ms = 15000) => click(id, `() => document.querySelector(${JSON.stringify(`[data-testid="${id}"]`)})`, ms);
  // NAV-03 #165: under topbar/dock/rail, sidebar-flow-* sits inside context-bar-flows-trigger or
  // topbar-project-trigger, and overflowed nav-item-* sit inside *-more-trigger.
  const clickId = async (id) => {
    await ensureRevealed({ evaluate, clickRawId, waitFor }, id);
    await clickRawId(id);
  };

  /** Waits until nothing loads and nothing changes on the page, the fonts and pictures included; throws when it never does. */
  const settle = async (ms = 10000) => {
    const end = Date.now() + ms;
    let quietSince = Date.now();
    await evaluate(`window.__mutations = 0; window.__observer ??= new MutationObserver((m) => { window.__mutations += m.length; });
      window.__observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true }); true`);
    while (Date.now() < end) {
      const busy = loading() || (await evaluate(`(() => { const n = window.__mutations; window.__mutations = 0;
        return n > 0 || document.fonts.status !== 'loaded' || [...document.images].some((i) => !i.complete); })()`));
      if (busy) quietSince = Date.now();
      else if (Date.now() - quietSince > 600) return;
      await sleep(100);
    }
    throw new Error(`the page did not settle in ${ms / 1000} s`);
  };
  /** Takes infinite animations off (the page shows its resting look) and finishes the others, also those started since. */
  const freeze = () => evaluate(`(async () => { await document.fonts.ready;
    for (let pass = 0; pass < 2; pass += 1) {
      for (const a of document.getAnimations()) {
        if (a.effect?.getTiming?.().iterations === Infinity) a.cancel(); else { try { a.finish(); } catch { a.cancel(); } }
      }
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    } return true; })()`);
  const worn = () => evaluate(`({ pack: document.documentElement.dataset.themePack || null, effects: document.documentElement.dataset.effects || null })`);
  /** The page wears the look the pictures are filed under, or the run stops. */
  const checkLook = async () => {
    const now = await worn();
    if (now.pack !== look.pack) throw new Stop(`the page wears ${now.pack ?? 'the built-in look'}, not ${look.pack ?? 'the built-in look'}`);
    if (look.effects && now.effects !== look.effects) throw new Stop(`the page shows effects ${now.effects ?? 'unset'}, not ${look.effects}`);
  };
  /** No home folder, account name, checkout path or real Git identity in what the page shows, or the run stops. */
  const checkPrivacy = async () => {
    const shown = await evaluate(`[document.title, document.body.innerText, ...[...document.querySelectorAll('input, textarea')].map((e) => e.value)].join('\\n')`);
    const hit = forbidden.find((f) => f.match.test(shown));
    if (hit) throw new Stop(`the page shows ${String(hit.label)}; no picture is kept`);
  };

  const seedCtx = { api, work, seedRef, log };
  const seeded = { sessions: {} };
  const states = {};
  let lineShown = false;
  const appearance = (mode) => ({ theme: mode, ...(look.pack ? { theme_pack: look.pack } : {}), ...(look.effects ? { effects: look.effects } : {}) });
  const loaded = async (mode) => {
    await waitFor(`the app in ${mode}`, `document.querySelector('[data-testid="flow-workbench"]') && document.documentElement.classList.contains('dark') === ${mode === 'dark'}`, 30000);
    if (look.pack) await waitFor(`the pack ${look.pack}`, `document.documentElement.dataset.themePack === ${JSON.stringify(look.pack)}`).catch(() => { throw new Stop(`the page never wore ${look.pack}`); });
    // The data-folder line: the daemon's data folder is inside capture.sh's work repository.
    await waitFor('the data-folder line', `document.querySelector(${JSON.stringify(STRIP)})`).catch(() => { throw new Stop('the data-folder line never showed: capture.sh must make its work folder a Git repository'); });
    lineShown = true;
  };
  /** Opens the app in `mode`: the setting, the page's own memory of the mode, and what it must not ask. */
  const start = async (mode) => {
    await api('PATCH', '/api/settings', { appearance: { ...((await api('GET', '/api/settings'))?.appearance ?? {}), ...appearance(mode) } });
    await cdp.send('Page.navigate', { url: APP });
    await waitFor('the app', `document.querySelector('[data-testid="flow-workbench"]')`, 30000);
    // The notification question is answered once already (it would come up over any screen), and
    // Deploy check remembers the folder it runs in (the editor would ask for one).
    const runFolder = { flw_deploy_check: `${SHOWN_FOLDER}/projects/site` };
    await evaluate(`localStorage.setItem('prometheon.theme.v1', '${mode}'); localStorage.setItem('prometheon.notifications.asked.v1', '1');
      localStorage.setItem('prometheon.flowWorkspaces.v1', ${JSON.stringify(JSON.stringify(runFolder))}); true`);
    await cdp.send('Page.reload', {});
    await loaded(mode);
    const who = await waitFor('the commit identity on Home', `document.querySelector('[data-testid="home-commit-identity-label"]')?.textContent`, 10000)
      .then(() => evaluate(`document.querySelector('[data-testid="home-commit-identity-label"]').textContent`), () => null);
    if (!who) throw new Stop('Home shows no commit identity to check');
    if (!who.includes(STAND_IN.email)) throw new Stop('Home shows another Git identity than the stand-in Capture <capture@example.com>');
    if (folder === null) {
      // Without THEME_PACK the pictures are filed under the pack the page wears by itself.
      await settle();
      if (!look.pack) look.pack = (await worn()).pack;
      folder = join(OUT, `${look.pack ?? 'builtin'}${look.effects ? `-${look.effects}` : ''}`);
      mkdirSync(folder, { recursive: true });
      for (const f of readdirSync(folder)) if (/\.png$|^manifest\.json$/.test(f)) rmSync(join(folder, f));
    }
  };

  const ui = {
    click, clickId, waitFor, evaluate, settle: () => settle(), session: (key) => seeded.sessions[key],
    openSession: async (key, tab) => {
      const id = seeded.sessions[key];
      await clickId('nav-item-home');
      const ways = [`home-running-${id}"] button`, `home-continue-session-${id}"]`, `sidebar-session-${id}"]`, `home-history-row-${id}"]`].map((w) => `[data-testid="${w}`);
      await click(`a way into session ${key}`, `() => ${JSON.stringify(ways)}.map((w) => document.querySelector(w)).find(Boolean)`);
      await clickId(`session-tab-${tab}`);
      await waitFor(`the ${tab} view of ${key}`, `document.querySelector('[data-testid="session-tab-${tab}"]:is([aria-selected="true"], [data-state="active"], [aria-current])')`, 10000);
    },
  };
  const twinHeight = async (screen, mode) => {
    if (!PROPOSAL) {
      // As tall as the tallest scrolled area, so nothing is cut.
      const extra = await evaluate(`Math.max(0, ...[...document.querySelectorAll('*')].filter((el) => el.clientWidth > 400
        && /(auto|scroll)/.test(getComputedStyle(el).overflowY)).map((el) => el.scrollHeight - el.clientHeight))`);
      return Math.min(H + Math.max(0, Math.round(extra)), 6000);
    }
    const dir = existsSync(join(PROPOSAL, 'screens')) ? join(PROPOSAL, 'screens') : PROPOSAL;
    const pic = ['jpg', 'jpeg', 'png'].map((x) => join(dir, `${screen.nn}-${screen.name}-${mode}.${x}`)).find(existsSync);
    if (!pic) throw new Error(`THEME_PROPOSAL has no picture of ${screen.nn}-${screen.name}-${mode}`);
    return Math.max(H, pictureSize(readFileSync(pic))[1]);
  };
  /** Takes one screen in one mode; any failure leaves no file of it. */
  const take = async (screen, mode) => {
    const file = `${screen.nn}-${screen.name}-${mode}`;
    const files = [`${file}.png`, `${file}-full.png`].map((f) => join(folder, f));
    try {
      if (screen.line === 'shown' && !lineShown) { await cdp.send('Page.reload', {}); await loaded(mode); }
      if (screen.line === 'hidden' && lineShown) {
        await clickId('startup-warning-dismiss');
        await waitFor('the data-folder line to go', `!document.querySelector(${JSON.stringify(STRIP)})`);
        lineShown = false;
      }
      await screen.open(ui);
      const parts = [...screen.ready(ui), `${screen.line === 'shown' ? '' : '!'}document.querySelector(${JSON.stringify(STRIP)})`];
      const ready = parts.map((x) => `(${x})`).join(' && ');
      await waitFor(`${file} to be in its state`, ready, 30000).catch(async (err) => {
        const missing = [];
        for (const x of parts) if ((await evaluate(`Boolean(${x})`).catch(() => false)) !== true) missing.push(x);
        throw new Error(`${err.message}; not true: ${missing.join(' | ')}`);
      });
      const shoot = async (target) => {
        await settle();
        if (!(await evaluate(`Boolean(${ready})`))) throw new Error('the screen left its state while it settled');
        await checkLook();
        await checkPrivacy();
        await freeze();
        await evaluate(STEADY_IDS);
        const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
        writeFileSync(target, Buffer.from(data, 'base64'));
      };
      // A layer that was zoomed (the editor's Fit) can stay drawn at a scale of its own until the
      // window changes size; a one-pixel change draws every layer again at its final scale.
      await viewport(H + 1);
      await settle();
      await viewport(H);
      await shoot(files[0]);
      const tall = await twinHeight(screen, mode);
      if (tall > H) await viewport(tall);
      try { await shoot(files[1]); } finally { if (tall > H) await viewport(H); }
      // The editor's zoom and offset, so a difference between two runs can be told from the layout.
      const view = await evaluate(`document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__viewport')?.style.transform ?? null`);
      const zoom = view === null ? null : Math.round(Number(view.match(/scale\(([\d.]+)\)/)?.[1] ?? 0) * 100);
      shots.push({ file, full_height: tall, ...(view === null ? {} : { zoom_percent: zoom, viewport: view }) });
      log('saved', file, tall > H ? `(twin ${tall}px)` : '', zoom === null ? '' : `zoom ${zoom}%`);
    } catch (err) {
      for (const f of files) rmSync(f, { force: true });
      // What the screen looked like, for whoever reads the failure: in the work folder, never beside
      // the pictures, and only when the page holds nothing private.
      if (!(err instanceof Stop) && (await checkPrivacy().then(() => true, () => false))) {
        mkdirSync(join(work, 'failed'), { recursive: true });
        await cdp.send('Page.captureScreenshot', { format: 'png' }).then(({ data }) => writeFileSync(join(work, 'failed', `${file}.png`), Buffer.from(data, 'base64')), () => undefined);
      }
      await viewport(H).catch(() => undefined);
      if (err instanceof Stop) throw err;
      const ids = await evaluate(`[...document.querySelectorAll('[data-testid]')].map((e) => e.dataset.testid).filter((t) => /page|view|tab|shell|drawer|panel/.test(t)).slice(0, 30).join(' ')`).catch(() => '');
      failed.push(mask(`${file}: ${err.message} (on screen: ${ids})`));
      log('FAILED', file, mask(err.message));
      return;
    }
    if (screen.after) await screen.after(ui).catch((err) => { throw new Stop(`after ${file}: ${err.message}`); });
  };

  let stopped = null;
  try {
    Object.assign(seeded, await prepare(seedCtx));
    // capture.sh gives the daemon a stand-in Git identity; never take pictures under a real one.
    const identity = (await api('POST', '/api/git/identity/read'))?.global?.identity;
    if (identity?.name !== STAND_IN.name || identity?.email !== STAND_IN.email) {
      throw new Stop('the daemon commits under another Git identity than the stand-in Capture <capture@example.com>: give capture.sh GIT_CONFIG_GLOBAL naming it');
    }
    look = await chooseLook();
    Object.assign(states, await seedSessions(seedCtx, seeded, 1));
    for (const mode of ['dark', 'light']) {
      await start(mode);
      for (const s of screens.filter((x) => x.step === 1)) await take(s, mode);
    }
    if (screens.some((s) => s.step === 2)) {
      Object.assign(states, await seedSessions(seedCtx, seeded, 2));
      for (const mode of ['dark', 'light']) {
        await start(mode);
        for (const s of screens.filter((x) => x.step === 2)) await take(s, mode);
      }
    }
  } catch (err) {
    stopped = mask(err.message);
    log('STOPPED', stopped);
  }
  const where = (p) => relative(OUT, p).split('\\').join('/') || '.';
  const note = look.notes.length > 0 ? look.notes.join('; ') : `the look ${look.pack ?? 'built-in'}${look.effects ? ` at ${look.effects}` : ''}`;
  const expected = screens.length * 2;
  if (folder) {
    const manifest = { look: note, pack: look.pack ?? 'builtin', effects: look.effects, proposal_heights: PROPOSAL !== null, screens: screens.map((s) => s.nn),
      seed: { sessions: seeded.sessions, states, flows: seeded.flows }, captured: shots, failed, stopped, problems };
    writeFileSync(join(folder, 'manifest.json'), JSON.stringify(manifest, null, 2));
  }
  const ok = !stopped && failed.length === 0 && shots.length === expected;
  writeFileSync(join(OUT, 'console.txt'), [`look: ${note}`, `pictures: ${shots.length * 2} of ${expected * 2} in ${folder ? where(folder) : '(none)'}`,
    `result: ${ok ? 'complete' : 'FAILED'}`, ...(stopped ? [`stopped: ${stopped}`] : []), ...failed.map((f) => `failed: ${f}`),
    `problems: ${problems.length}`, ...problems].join('\n'));
  log(`done: ${shots.length}/${expected} screens, ${failed.length} failed${stopped ? ', stopped' : ''}, ${problems.length} problems; ${note}`);
  cdp.close();
  process.exit(ok ? 0 : 1);
}

main().catch((err) => { console.error('theme-screens driver failed:', err?.stack ?? err); process.exit(1); });
