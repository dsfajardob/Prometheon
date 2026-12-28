// Minimal Chrome DevTools Protocol + UI helper client for KIT-02 browser checks.
import { ensureRevealed } from './nav-helpers.mjs';

export const VIEWPORT_W = 1440;
export const VIEWPORT_H = 900;
const REST = { x: VIEWPORT_W - 1, y: VIEWPORT_H - 1 };
export const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

export async function connectCdp(cdpPort) {
  const page = await (await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' })).json();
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
    } else if (msg.method) {
      for (const l of listeners) l(msg.method, msg.params ?? {});
    }
  };
  const send = (method, params = {}) => new Promise((done, fail) => {
    const id = next++;
    const timer = setTimeout(() => { pending.delete(id); fail(new Error(`${method} timed out`)); }, 60000);
    pending.set(id, { done: (v) => { clearTimeout(timer); done(v); }, fail: (e) => { clearTimeout(timer); fail(e); } });
    ws.send(JSON.stringify({ id, method, params }));
  });
  return { send, on: (fn) => listeners.push(fn), close: () => ws.close() };
}

export function createBrowserHelpers(cdp, loading) {
  const evaluate = async (expression) => {
    const r = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result?.value;
  };

  const waitFor = async (label, expression, ms = 15000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if ((await evaluate(`Boolean(${expression})`).catch(() => false)) === true) return;
      await sleep(120);
    }
    throw new Error(`timed out waiting for ${label}`);
  };

  const mouse = (type, { x, y }, extra = {}) =>
    cdp.send('Input.dispatchMouseEvent', { type, x: Math.round(x), y: Math.round(y), button: 'left', clickCount: 1, ...extra });

  const click = async (label, finder, ms = 15000) => {
    const where = `(async () => {
      const at = () => {
        const el = (${finder})();
        if (!el) return null;
        el.scrollIntoView({ block: 'nearest' });
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) return null;
        const p = { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
        const top = document.elementFromPoint(p.x, p.y);
        return { ...p, covered: el.contains(top) ? null : (top ? top.tagName.toLowerCase() + (top.dataset?.testid ? '#' + top.dataset.testid : '') : 'nothing') };
      };
      const a = at();
      await new Promise((r) => setTimeout(r, 120));
      const b = at();
      return a && b && Math.abs(a.x - b.x) <= 1 && Math.abs(a.y - b.y) <= 1 ? b : null;
    })()`;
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

  const clickRawId = (id, ms = 15000) =>
    click(id, `() => document.querySelector(${JSON.stringify(`[data-testid="${id}"]`)})`, ms);

  const clickId = async (id, ms = 15000) => {
    await ensureRevealed({ evaluate, clickRawId, waitFor }, id);
    await clickRawId(id, ms);
  };

  const drag = async (from, to, steps = 12) => {
    await mouse('mouseMoved', from, { button: 'none', clickCount: 0 });
    await sleep(40);
    await mouse('mousePressed', from, { buttons: 1 });
    await sleep(40);
    for (let i = 1; i <= steps; i += 1) {
      const t = i / steps;
      const x = from.x + (to.x - from.x) * t;
      const y = from.y + (to.y - from.y) * t;
      await mouse('mouseMoved', { x, y }, { button: 'left', buttons: 1, clickCount: 0 });
      await sleep(18);
    }
    await mouse('mouseReleased', to, { buttons: 0 });
    await sleep(80);
  };

  const wheel = async (at, deltaY) => {
    await cdp.send('Input.dispatchMouseEvent', {
      type: 'mouseWheel', x: Math.round(at.x), y: Math.round(at.y), deltaX: 0, deltaY,
    });
  };

  const pressKey = async (key, code, windowsVirtualKeyCode) => {
    await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key, code, windowsVirtualKeyCode });
    await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode });
  };

  const settle = async (ms = 8000) => {
    const end = Date.now() + ms;
    let quietSince = Date.now();
    await evaluate(`window.__reachMut = 0; window.__reachObs ??= new MutationObserver((m) => { window.__reachMut += m.length; });
      window.__reachObs.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true }); true`);
    while (Date.now() < end) {
      const busy = loading() || (await evaluate(`(() => { const n = window.__reachMut; window.__reachMut = 0;
        return n > 0 || document.fonts.status !== 'loaded'; })()`));
      if (busy) quietSince = Date.now();
      else if (Date.now() - quietSince > 400) return;
      await sleep(80);
    }
  };

  const freeze = () => evaluate(`(async () => { await document.fonts.ready;
    for (const a of document.getAnimations()) {
      if (a.effect?.getTiming?.().iterations === Infinity) a.cancel(); else { try { a.finish(); } catch { a.cancel(); } }
    }
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    return true; })()`);

  return { evaluate, waitFor, mouse, click, clickRawId, clickId, drag, wheel, pressKey, settle, freeze };
}
