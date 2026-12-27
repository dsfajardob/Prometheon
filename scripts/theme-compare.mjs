#!/usr/bin/env node
// The comparison sheet of the themes epic (KIT-01, docs/plan/LINE-C-THEMES-BUILD.md §F.3, §F.6).
//
//   node scripts/theme-compare.mjs <captures> <proposal folder> <out.html>
//
// One page with each proposal picture (<proposal>/screens/<nn>-<name>-<mode>.jpg) beside the
// capture of the same screen and mode taken by theme-screens.driver.mjs, at the same width. A
// proposal taller than 900 px is set beside the full-page twin. Each pair carries a coarse
// difference number (mean colour distance of 16 px blocks over the shared height, 0 to 100) and
// a heat grid over the capture: hints for where to look, never a pass or a fail. Also writes
// <out>.json with the numbers. Plain Node; JPEG pictures are read through macOS `sips`, and
// without it the sheet is written without numbers.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { inflateSync } from 'node:zlib';

const BLOCK = 16;
const CELL = 120;

/** Decodes an 8 or 16 bit PNG (grey, grey+alpha, RGB, RGBA; not interlaced) to RGB rows. */
function decodePng(buf) {
  let pos = 8;
  let width = 0, height = 0, depth = 8, type = 6;
  const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos);
    const kind = buf.toString('latin1', pos + 4, pos + 8);
    const data = buf.subarray(pos + 8, pos + 8 + len);
    if (kind === 'IHDR') {
      width = data.readUInt32BE(0); height = data.readUInt32BE(4); depth = data[8]; type = data[9];
      if (data[12] !== 0 || (depth !== 8 && depth !== 16) || ![0, 2, 4, 6].includes(type)) throw new Error('unsupported PNG');
    } else if (kind === 'IDAT') idat.push(data);
    else if (kind === 'IEND') break;
    pos += 12 + len;
  }
  const channels = { 0: 1, 2: 3, 4: 2, 6: 4 }[type];
  const bpp = channels * (depth / 8);
  const stride = width * bpp;
  const raw = inflateSync(Buffer.concat(idat));
  const px = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let i = 0; i < stride; i += 1) {
      const a = i >= bpp ? px[y * stride + i - bpp] : 0;
      const b = y > 0 ? px[(y - 1) * stride + i] : 0;
      const c = i >= bpp && y > 0 ? px[(y - 1) * stride + i - bpp] : 0;
      const p = a + b - c;
      const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
      const pred = [0, a, b, (a + b) >> 1, pa <= pb && pa <= pc ? a : pb <= pc ? b : c][filter];
      px[y * stride + i] = (line[i] + pred) & 255;
    }
  }
  const step = depth / 8;
  const rgb = (x, y, ch) => px[y * stride + x * bpp + (channels < 3 ? 0 : ch) * step];
  return { width, height, rgb };
}

/** Width and height from the file's header (PNG IHDR or a JPEG start-of-frame). */
function pictureSize(buf) {
  if (buf.readUInt32BE(0) === 0x89504e47) return [buf.readUInt32BE(16), buf.readUInt32BE(20)];
  for (let i = 2; i < buf.length - 9;) {
    const marker = buf[i + 1];
    if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) return [buf.readUInt16BE(i + 7), buf.readUInt16BE(i + 5)];
    i += 2 + buf.readUInt16BE(i + 2);
  }
  return [0, 0];
}

function readPicture(file, scratch) {
  if (/\.png$/i.test(file)) return decodePng(readFileSync(file));
  const out = join(scratch, `${basename(file)}.png`);
  execFileSync('sips', ['-s', 'format', 'png', file, '--out', out], { stdio: 'ignore' });
  return decodePng(readFileSync(out));
}

/** Mean colour of each BLOCK x BLOCK square. */
function blocks(pic, rows, cols) {
  const out = new Float32Array(rows * cols * 3);
  for (let by = 0; by < rows; by += 1) {
    for (let bx = 0; bx < cols; bx += 1) {
      const sum = [0, 0, 0];
      for (let y = by * BLOCK; y < (by + 1) * BLOCK; y += 4) {
        for (let x = bx * BLOCK; x < (bx + 1) * BLOCK; x += 4) for (let ch = 0; ch < 3; ch += 1) sum[ch] += pic.rgb(x, y, ch);
      }
      for (let ch = 0; ch < 3; ch += 1) out[(by * cols + bx) * 3 + ch] = sum[ch] / 16;
    }
  }
  return out;
}

/** The difference number and the heat grid (CELL px cells) over the shared height. */
function difference(a, b) {
  const width = Math.min(a.width, b.width);
  const height = Math.min(a.height, b.height);
  const cols = Math.floor(width / BLOCK), rows = Math.floor(height / BLOCK);
  const ba = blocks(a, rows, cols), bb = blocks(b, rows, cols);
  const per = CELL / BLOCK;
  const grid = Array.from({ length: Math.ceil(rows / per) }, () => new Array(Math.ceil(cols / per)).fill(0));
  let total = 0;
  for (let i = 0; i < rows * cols; i += 1) {
    const d = (Math.abs(ba[i * 3] - bb[i * 3]) + Math.abs(ba[i * 3 + 1] - bb[i * 3 + 1]) + Math.abs(ba[i * 3 + 2] - bb[i * 3 + 2])) / 7.65;
    total += d;
    grid[Math.floor(Math.floor(i / cols) / per)][Math.floor((i % cols) / per)] += d / (per * per);
  }
  return { score: Math.round(total / (rows * cols)), shared_height: height, grid: grid.map((r) => r.map((v) => Math.round(v))) };
}

const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function main() {
  const [capArg, propArg, outArg] = process.argv.slice(2);
  if (!capArg || !propArg || !outArg) {
    console.error('usage: node scripts/theme-compare.mjs <captures> <proposal folder> <out.html>');
    process.exit(2);
  }
  const captures = resolve(capArg), out = resolve(outArg);
  const screens = existsSync(join(resolve(propArg), 'screens')) ? join(resolve(propArg), 'screens') : resolve(propArg);
  const canDecode = (() => { try { execFileSync('sips', ['--help'], { stdio: 'ignore' }); return true; } catch { return false; } })();
  const scratch = mkdtempSync(join(tmpdir(), 'theme-compare-'));
  const pairs = [];
  for (const file of readdirSync(screens).sort()) {
    const m = file.match(/^(\d\d)-([a-z0-9]+)-(dark|light)\.(jpe?g|png)$/i);
    if (!m || m[1] === '00') continue;
    const [, nn, name, mode] = m;
    const proposal = join(screens, file);
    const [pw, ph] = pictureSize(readFileSync(proposal));
    const tall = ph > 900;
    const twin = join(captures, `${nn}-${name}-${mode}-full.png`);
    const capture = tall && existsSync(twin) ? twin : join(captures, `${nn}-${name}-${mode}.png`);
    const pair = { screen: `${nn} ${name}`, mode, proposal, proposal_size: `${pw}x${ph}`, capture: existsSync(capture) ? capture : null };
    if (pair.capture && canDecode) {
      try { Object.assign(pair, difference(readPicture(proposal, scratch), readPicture(pair.capture, scratch))); } catch (err) { pair.error = err.message; }
    }
    pairs.push(pair);
  }
  rmSync(scratch, { recursive: true, force: true });

  const rel = (p) => relative(dirname(out), p).split('\\').join('/');
  const heat = (p) => (p.grid ?? []).flatMap((row, y) => row.map((v, x) => (v < 8 ? '' : `<i style="left:${x * CELL}px;top:${y * CELL}px;width:${CELL}px;height:${CELL}px;opacity:${Math.min(0.5, v / 80).toFixed(2)}"></i>`))).join('');
  const rows = pairs.map((p) => `<section><h2>${esc(p.screen)} · ${p.mode} <small>${p.score === undefined ? (p.error ? `no number: ${esc(p.error)}` : 'no number') : `difference ${p.score} over ${p.shared_height}px`} · proposal ${p.proposal_size}</small></h2>
<div class="pair"><figure><figcaption>Proposal: ${esc(basename(p.proposal))}</figcaption><img src="${esc(rel(p.proposal))}" alt="proposal ${esc(p.screen)} ${p.mode}"></figure>
<figure><figcaption>Capture: ${p.capture ? esc(basename(p.capture)) : 'missing'}</figcaption>${p.capture ? `<div class="cap"><img src="${esc(rel(p.capture))}" alt="capture ${esc(p.screen)} ${p.mode}"><div class="heat">${heat(p)}</div></div>` : '<p class="missing">No capture of this screen and mode.</p>'}</figure></div></section>`).join('\n');
  const html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Theme comparison: ${esc(basename(dirname(screens)))}</title>
<style>body{font:14px system-ui,sans-serif;margin:24px;background:#f4f4f2;color:#1c1c1c}h1{font-size:20px}h2{font-size:15px;margin:28px 0 8px}small{font-weight:400;color:#666}
.pair{display:grid;grid-template-columns:1fr 1fr;gap:16px;align-items:start}figure{margin:0}figcaption{color:#666;margin-bottom:4px}img{width:100%;display:block;border:1px solid #ccc}
.cap{position:relative;overflow:hidden}.heat{position:absolute;left:0;top:0;width:1440px;transform-origin:0 0;pointer-events:none}.heat i{position:absolute;background:#e5484d;box-shadow:inset 0 0 0 1px #fff}
body.noheat .heat{display:none}.missing{padding:40px;border:1px dashed #aaa;text-align:center;color:#666}</style></head><body>
<h1>Proposal ${esc(basename(dirname(screens)))} beside the captures</h1>
<p>Captures: ${esc(captures)}<br>Proposal pictures: ${esc(screens)}<br>The numbers and the red cells only show where the pictures differ most; they decide nothing. Accepted differences: docs/plan/LINE-C-THEMES-BUILD.md §F.6.</p>
<label><input type="checkbox" checked onchange="document.body.classList.toggle('noheat', !this.checked)"> Show the heat grid</label>
${rows}
<script>for (const c of document.querySelectorAll('.cap')) { const img = c.querySelector('img'); const fit = () => { c.querySelector('.heat').style.transform = 'scale(' + img.clientWidth / 1440 + ')'; }; img.complete ? fit() : img.addEventListener('load', fit); addEventListener('resize', fit); }</script>
</body></html>
`;
  writeFileSync(out, html);
  writeFileSync(out.replace(/\.html?$/i, '') + '.json', JSON.stringify(pairs.map(({ grid, ...p }) => p), null, 2));
  console.log(`wrote ${out}: ${pairs.length} pairs, ${pairs.filter((p) => !p.capture).length} without a capture`);
}

main();
