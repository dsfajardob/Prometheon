// The page side of the ten-screen capture's fixed look (KIT-01). Injected before the app's own
// scripts, it gives what changes from one run to the next a stand-in, and changes nothing else:
// - the page clock stands still at ANCHOR + PIN_AFTER_MS;
// - times in the daemon's JSON answers and socket events (/api and /ws) move from the capture's
//   real start (seedRef) to ANCHOR. Times within HUSH of the start (everything the seed and the
//   capture make) all become ANCHOR itself, so a second run, seconds faster or slower, shows the
//   same "less than a minute ago"; times further away (quota resets) keep their offset, to the
//   minute;
// - measured run times under HUSH (duration_ms and the like) read as one second;
// - the capture's folder (`folders`, where the projects and the fake CLIs live) reads as
//   SHOWN_FOLDER, so the out folder a capture writes to never shows;
// What the page sends back (its /api addresses and bodies, its socket messages) gets the real
// folder again, so the daemon answers as usual; a time it sends back inside the first HUSH maps to
// the capture's start, so a `before=now` cursor would cut what was made later (none of the ten
// screens sends one). Only numbers within 400 days of seedRef (epoch
// milliseconds or seconds), ISO dates and those paths are touched. Also hides the text caret,
// which blinks. STEADY_IDS, run in the page right before a picture, gives the ids made anew on
// every run a stand-in on screen only.

/** The clock the pictures show: 24 December 2026, 11:10 UTC. */
export const ANCHOR = Date.UTC(2026, 11, 24, 11, 10, 0);
export const PIN_AFTER_MS = 40_000;
export const SHOWN_FOLDER = '/Users/capture/work';

/** @param {number} seedRef @param {string[]} folders the real spellings of the capture's folder, longest first */
export function pageClockSource(seedRef, folders = []) {
  return `(() => {
  const SEED = ${seedRef}, ANCHOR = ${ANCHOR}, PIN = ${ANCHOR + PIN_AFTER_MS};
  const FOLDERS = ${JSON.stringify(folders)}, SHOWN = ${JSON.stringify(SHOWN_FOLDER)};
  const HUSH = 15 * 60000, SPAN = 400 * 86400000, DAY = 86400000;
  const snap = (d) => (Math.abs(d) < HUSH ? 0 : Math.round(d / 60000) * 60000);
  const toPage = (ms) => ANCHOR + snap(ms - SEED);
  // A measured run time of the seed (a fake run takes a few hundred milliseconds, more under
  // load) reads as one second.
  const MEASURED = /^(duration_ms|elapsed_ms|mean_duration_ms|duration_secs)$/;
  const measured = (k, v) => (k.endsWith('_secs') ? (v < HUSH / 1000 ? 1 : v) : (v < HUSH ? 1000 : v));
  const ISO = /^\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}(:\\d{2}(\\.\\d+)?)?(Z|[+-]\\d{2}:?\\d{2})$/;
  const DATE = /^\\d{4}-\\d{2}-\\d{2}$/;
  const RealDate = Date;
  const dayOf = (ms) => Math.floor(ms / DAY) * DAY;
  const swap = (v, from, to) => from.reduce((acc, f) => acc.split(f).join(to), v);
  const mapString = (v) => (FOLDERS.some((f) => v.includes(f)) ? swap(v, FOLDERS, SHOWN) : v);
  const back = (text) => swap(text, [SHOWN], FOLDERS[0] ?? SHOWN);

  function mapValue(v) {
    if (typeof v === 'number' && Number.isFinite(v)) {
      if (Math.abs(v - SEED) < SPAN) return toPage(v);
      if (Number.isInteger(v) && Math.abs(v * 1000 - SEED) < SPAN) return Math.round(toPage(v * 1000) / 1000);
      return v;
    }
    if (typeof v === 'string') {
      if (v.length <= 35 && ISO.test(v)) {
        const ms = RealDate.parse(v);
        if (Number.isFinite(ms) && Math.abs(ms - SEED) < SPAN) {
          const out = new RealDate(toPage(ms)).toISOString();
          return v.includes('.') ? out : out.replace('.000Z', 'Z');
        }
      } else if (DATE.test(v)) {
        const ms = RealDate.parse(v + 'T00:00:00Z');
        if (Number.isFinite(ms) && Math.abs(ms - SEED) < SPAN) return new RealDate(dayOf(ANCHOR) + ms - dayOf(SEED)).toISOString().slice(0, 10);
      }
      return mapString(v);
    }
    if (Array.isArray(v)) return v.map(mapValue);
    if (v !== null && typeof v === 'object') {
      const out = {};
      for (const k of Object.keys(v)) out[mapString(k)] = typeof v[k] === 'number' && MEASURED.test(k) ? measured(k, v[k]) : mapValue(v[k]);
      return out;
    }
    return v;
  }
  const mapText = (text) => { try { return JSON.stringify(mapValue(JSON.parse(text))); } catch { return text; } };
  const isApi = (url) => { try { return /^\\/(api|ws)\\//.test(new URL(url, location.href).pathname); } catch { return false; } };

  // \`new Date()\`, \`Date()\` and \`Date.now()\` all read the pinned time; everything else is the real Date.
  globalThis.Date = new Proxy(RealDate, {
    construct: (target, args, newTarget) => Reflect.construct(target, args.length === 0 ? [PIN] : args, newTarget),
    apply: () => new RealDate(PIN).toString(),
    get: (target, key, receiver) => (key === 'now' ? () => PIN : Reflect.get(target, key, receiver)),
  });

  const realFetch = globalThis.fetch.bind(globalThis);
  const outUrl = (url) => {
    const u = new URL(back(new URL(url, location.href).href));
    for (const [k, v] of u.searchParams) {
      const n = Number(v);
      if (v !== '' && Number.isFinite(n) && Math.abs(n - ANCHOR) < SPAN) u.searchParams.set(k, String(SEED + n - ANCHOR));
    }
    return u.toString();
  };
  globalThis.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    if (!isApi(url)) return realFetch(input, init);
    const req = typeof input === 'string' || input instanceof URL ? outUrl(url) : new Request(outUrl(url), input);
    const res = await realFetch(req, typeof init?.body === 'string' ? { ...init, body: back(init.body) } : init);
    const type = res.headers.get('content-type') ?? '';
    if (!type.includes('application/json') || [101, 204, 205, 304].includes(res.status)) return res;
    const text = await res.text();
    return new Response(mapText(text), { status: res.status, statusText: res.statusText, headers: res.headers });
  };

  const RealWS = globalThis.WebSocket;
  const wrapped = new WeakMap();
  const mapEvent = (ev) => (typeof ev.data === 'string' ? new MessageEvent('message', { data: mapText(ev.data), origin: ev.origin, lastEventId: ev.lastEventId }) : ev);
  class MappedWebSocket extends RealWS {
    constructor(url, protocols) {
      const api = isApi(String(url).replace(/^ws/, 'http'));
      super(api ? back(String(url)) : url, protocols);
      this.__map = api;
    }
    send(data) { return super.send(this.__map && typeof data === 'string' ? back(data) : data); }
    addEventListener(type, fn, opts) {
      if (type !== 'message' || !this.__map || typeof fn !== 'function') return super.addEventListener(type, fn, opts);
      const w = (ev) => fn.call(this, mapEvent(ev));
      wrapped.set(fn, w);
      return super.addEventListener(type, w, opts);
    }
    removeEventListener(type, fn, opts) { return super.removeEventListener(type, wrapped.get(fn) ?? fn, opts); }
    set onmessage(fn) { super.onmessage = this.__map && typeof fn === 'function' ? (ev) => fn.call(this, mapEvent(ev)) : fn; }
    get onmessage() { return super.onmessage; }
  }
  globalThis.WebSocket = MappedWebSocket;

  const hideCaret = () => {
    const style = document.createElement('style');
    style.textContent = '*, *::before, *::after { caret-color: transparent !important; }';
    document.documentElement.appendChild(style);
  };
  if (document.documentElement) hideCaret(); else document.addEventListener('DOMContentLoaded', hideCaret);
})();`;
}

/**
 * An expression for the page: commit hashes, run and invocation ids (a UUID, or 7 to 40 lowercase
 * hex digits with a letter and a digit among them, after `inv_` or alone) in the text on screen
 * (never inside style, script, noscript or template) take
 * stand-ins of the same length, numbered in the order they stand on the page, so one picture
 * of the same content is the same picture. Only the text on screen changes; the app keeps its ids.
 */
export const STEADY_IDS = `(() => {
  const seen = new Map();
  const hex = (len, n) => {
    let x = (n * 2654435761 + 1013904223) >>> 0, out = '';
    while (out.length < len) { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; x >>>= 0; out += x.toString(16).padStart(8, '0'); }
    return out.slice(0, len);
  };
  const ID = /\\b(inv_)?([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?=[0-9a-f]*[a-f])(?=[0-9a-f]*\\d)[0-9a-f]{7,40})\\b/g;
  // Text on screen only: a style (xterm writes its palette as #rrggbbaa into one in the body),
  // a script or a template is not shown, and its hex digits are colors, not ids.
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
    acceptNode: (t) => (t.parentElement?.closest('style, script, noscript, template') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  for (let t = walker.nextNode(); t; t = walker.nextNode()) {
    const v = t.nodeValue;
    const w = v.replace(ID, (m, prefix, id) => {
      if (!seen.has(id)) { const h = hex(id.length, seen.size + 1); seen.set(id, [...id].map((c, i) => (c === '-' ? c : h[i])).join('')); }
      return (prefix ?? '') + seen.get(id);
    });
    if (w !== v) t.nodeValue = w;
  }
  return seen.size;
})()`;
