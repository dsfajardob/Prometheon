// Fixture loaders, pack builders, and explicit CSP probes for RAW-04 browser wall proofs
// (Spec §4.6, §9.1, §9.4).
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * Explicit direct-injection probes covering every CSP resource directive a stylesheet can trigger
 * (`img-src` background & cursor, `style-src` @import, `font-src` @font-face). These run as if the
 * static check had been bypassed so the browser wall proof verifies active CSP enforcement.
 */
export const CSP_DIRECTIVE_PROBES = Object.freeze([
  Object.freeze({
    id: 'csp-img-background',
    directive: 'img-src',
    blockedHost: 'evil.invalid',
    css: '.raw-csp-probe { background-image: url("https://evil.invalid/csp-bg.png"); }',
    triggerHover: false,
  }),
  Object.freeze({
    id: 'csp-style-import',
    directive: 'style-src',
    blockedHost: 'evil.invalid',
    css: '@import url("https://evil.invalid/csp-import.css");',
    triggerHover: false,
  }),
  Object.freeze({
    id: 'csp-font-face',
    directive: 'font-src',
    blockedHost: 'evil.invalid',
    css: '@font-face { font-family: "RawCspProbeFont"; src: url("https://evil.invalid/csp-font.woff2") format("woff2"); } .raw-csp-probe { font-family: "RawCspProbeFont", sans-serif; }',
    triggerHover: false,
  }),
  Object.freeze({
    id: 'csp-img-cursor',
    directive: 'img-src',
    blockedHost: 'evil.invalid',
    css: '.raw-csp-probe { cursor: url("https://evil.invalid/csp-cursor.png"), auto; }',
    triggerHover: true,
  }),
]);

/**
 * Reads `tests/fixtures/themes/raw-hostile/cases.json` and loads every CSS file, asserting that
 * the manifest and directory match 1-to-1 with no stray `.css` files.
 * @param {string} rawHostileDir
 */
export function loadRawHostileCases(rawHostileDir) {
  const manifestPath = join(rawHostileDir, 'cases.json');
  const parsed = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const cases = Array.isArray(parsed?.cases) ? parsed.cases : [];
  const listedFiles = new Set();
  const loaded = cases.map((entry) => {
    const file = String(entry.file);
    listedFiles.add(file);
    const css = readFileSync(join(rawHostileDir, file), 'utf8');
    const slug = file.replace(/\.css$/u, '').replace(/[^a-z0-9_-]/giu, '-').toLowerCase();
    return {
      file,
      id: `raw_${slug.slice(0, 34).replace(/-/gu, '_')}`,
      why: String(entry.why ?? ''),
      expect: entry.expect,
      css,
    };
  });
  const onDisk = readdirSync(rawHostileDir).filter((name) => name.endsWith('.css')).sort();
  for (const file of onDisk) {
    if (!listedFiles.has(file)) {
      throw new Error(`raw-hostile/${file} is missing from cases.json`);
    }
  }
  return {
    cases: loaded,
    refused: loaded.filter((c) => c.expect?.status === 'refused'),
    allowed: loaded.filter((c) => c.expect?.status === 'allowed'),
  };
}

/**
 * Builds an inline theme pack source (`POST /api/themes/preview` and `POST /api/themes`) carrying
 * `rawCss` and distinct accessible tokens so data-layer styling is measurably different from `base`.
 * @param {string} packId
 * @param {string} rawCss
 * @param {{ name?: string, version?: string }} [options]
 */
export function buildRawHostilePackSource(packId, rawCss, options = {}) {
  const name = options.name ?? `Raw Wall ${packId}`;
  const version = options.version ?? '1.0.0';
  return {
    kind: 'inline',
    pack: {
      manifest: {
        schema_version: 1,
        id: packId,
        name,
        description: `RAW-04 browser wall test pack for ${packId}.`,
        version,
        author: 'Prometheon tests',
        core: { min: '0.1.0' },
        contract: 1,
        modes: ['light', 'dark'],
        theme: 'theme.json',
        raw_css: 'raw.css',
        touches: ['tokens', 'raw_css'],
      },
      theme: {
        tokens: {
          shared: {
            radius: {
              sm: 12,
              md: 14,
              lg: 18,
            },
          },
          light: {
            color: {
              primary: '#1d4ed8',
              'primary-foreground': '#ffffff',
            },
          },
          dark: {
            color: {
              primary: '#60a5fa',
              'primary-foreground': '#0b1120',
            },
          },
        },
      },
      raw_css: rawCss,
    },
  };
}
