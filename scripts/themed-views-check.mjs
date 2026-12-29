#!/usr/bin/env node
// PLUGVIEW-03: Multi-theme plugin-view verification CLI (Spec §9.5).
// Usage: node scripts/themed-views-check.mjs [--themes <dir>...] [--plugin <dir>] [--out <dir>] [--modes light|dark|both]
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseCliArgs, readPluginManifest, resolveThemeRunList } from '../tests/fixtures/themed-views/themes.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const CORE_ROOT = resolve(HERE, '..');

function usage() {
  console.log([
    'Usage: node scripts/themed-views-check.mjs [options]',
    '  --themes <dir>...       Theme pack folders (or "base"). Default: base + 3 extreme fixtures.',
    '  --plugin <dir>          Plugin folder to check. Default: tests/fixtures/plugins/view-gallery',
    '  --out <dir>             Directory for themed-views-report.json and screenshots.',
    '  --checkout <dir>        Prometheon checkout to launch (default: enclosing core repo).',
    '  --modes <list>          light, dark, or both (comma-separated). Default: primary mode per theme.',
    '  --seed-action <id>      Action id to run once after enabling the plugin.',
    '  --error-action <id>     Action id to click to verify error-state display.',
    '  --no-base               Do not automatically prepend base when --themes is given.',
    '  --no-auto-extreme       Do not auto-add extreme-topbar when no theme picks alt nav/card.',
    '  -h, --help              Show this help text.',
  ].join('\n'));
}

function main() {
  let opts;
  try {
    opts = parseCliArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`themed-views-check: ${err instanceof Error ? err.message : String(err)}`);
    usage();
    process.exit(2);
  }

  if (opts.help) {
    usage();
    process.exit(0);
  }

  const checkout = opts.checkout ? resolve(opts.checkout) : CORE_ROOT;
  const captureScript = join(checkout, 'scripts/orchestration/capture.sh');
  const driverScript = join(checkout, 'scripts/orchestration/themed-views.driver.mjs');
  const fixturesThemesDir = join(checkout, 'tests/fixtures/themes');

  if (!existsSync(captureScript)) {
    console.error(`themed-views-check: missing capture.sh at ${captureScript}`);
    process.exit(2);
  }
  if (!existsSync(driverScript)) {
    console.error(`themed-views-check: missing driver at ${driverScript}`);
    process.exit(2);
  }

  const pluginDir = resolve(opts.plugin ?? join(checkout, 'tests/fixtures/plugins/view-gallery'));
  let pluginMeta;
  let themeRuns;
  try {
    pluginMeta = readPluginManifest(pluginDir);
    themeRuns = resolveThemeRunList({
      requestedThemes: opts.themes,
      fixturesThemesDir,
      includeBase: opts.includeBase,
      autoExtreme: opts.autoExtreme,
      requestedModes: opts.modes,
    });
  } catch (err) {
    console.error(`themed-views-check: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(2);
  }

  if (pluginMeta.surfaces.length === 0) {
    console.error(`themed-views-check: plugin "${pluginMeta.pluginId}" declares no surfaces in contributes.surfaces`);
    process.exit(2);
  }

  const outDir = opts.out ? resolve(opts.out) : mkdtempSync(join(tmpdir(), 'prometheon-themed-views-'));
  mkdirSync(outDir, { recursive: true });

  console.log(`themed-views-check: plugin=${pluginMeta.pluginId} (${pluginMeta.surfaces.length} surfaces)`);
  console.log(`themed-views-check: themes=${themeRuns.map((t) => `${t.id}[${t.runModes.join('+')}]`).join(', ')}`);
  console.log(`themed-views-check: out=${outDir}`);

  const env = {
    ...process.env,
    THEMED_VIEWS_PLUGIN: pluginDir,
    THEMED_VIEWS_OUT: outDir,
    THEMED_VIEWS_NO_BASE: opts.includeBase ? '0' : '1',
    THEMED_VIEWS_NO_EXTREME: opts.autoExtreme ? '0' : '1',
  };
  if (opts.themes.length > 0) {
    env.THEMED_VIEWS_THEMES = opts.themes.map((t) => (t === 'base' ? 'base' : resolve(t))).join(delimiter);
  } else {
    delete env.THEMED_VIEWS_THEMES;
  }
  if (opts.modes && opts.modes.length > 0) {
    env.THEMED_VIEWS_MODES = opts.modes.join(',');
  } else {
    delete env.THEMED_VIEWS_MODES;
  }
  if (opts.seedAction) env.THEMED_VIEWS_SEED_ACTION = opts.seedAction;
  if (opts.errorAction) env.THEMED_VIEWS_ERROR_ACTION = opts.errorAction;

  const run = spawnSync('bash', [captureScript, checkout, outDir, driverScript], {
    env,
    stdio: 'inherit',
  });

  const reportPath = join(outDir, 'themed-views-report.json');
  if (existsSync(reportPath)) {
    const report = JSON.parse(readFileSync(reportPath, 'utf8'));
    console.log(`\nthemed-views-check: report -> ${reportPath}`);
    for (const t of report.themes ?? []) {
      const checks = (t.slots ?? []).flatMap((s) => s.surfaces ?? []);
      const failed = checks.filter((c) => !c.passed);
      console.log(`  ${t.theme} (${t.mode}, ${t.nav_model}/${t.node_card}): ${t.passed ? 'PASS' : `FAIL (${failed.length}/${checks.length})`}`);
      for (const f of failed.slice(0, 6)) {
        const reason = (f.failures ?? []).slice(0, 3).map((x) => `[${x.category}] ${x.message}`).join('; ');
        console.log(`    - ${f.slot}/${f.surface_id}: ${reason}`);
      }
    }
    process.exit(report.passed && run.status === 0 ? 0 : 1);
  }

  process.exit(run.status ?? 1);
}

main();
