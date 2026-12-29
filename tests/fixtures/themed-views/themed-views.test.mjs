// Unit tests for PLUGVIEW-03 CLI resolution, WCAG 2.1 contrast math, CSS Color 4 parsing,
// surface evaluator (drawn, overflow/clipping, readability, controls, contract, error states),
// and view-gallery manifest slot coverage.
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  compositeOver,
  contrastRatio,
  evaluateSurfaceSnapshot,
  oklchToSrgb,
  parseCssColor,
  parseCssDurationMs,
  readContractPartNames,
  resolvePaintedBackground,
} from './checks.mjs';
import { buildThemedViewsFlow, stageThemePackIfGitRepo } from './seed.mjs';
import {
  groupSurfacesBySlot,
  parseCliArgs,
  readPluginManifest,
  resolveThemeRunList,
  resolveThemedRevealTriggers,
} from './themes.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../../..');
const FIXTURES_THEMES = join(ROOT, 'tests/fixtures/themes');
const GALLERY_DIR = join(ROOT, 'tests/fixtures/plugins/view-gallery');
const CONTRACT_PATH = join(ROOT, 'definitions/theme-contract.json');

void describe('PLUGVIEW-03 CLI args and theme run-list resolution', () => {
  void it('parses --themes, --plugin, --out, --modes, --seed-action, --error-action', () => {
    const parsed = parseCliArgs([
      '--themes', '/tmp/a', '/tmp/b',
      '--plugin', '.',
      '--out', '/tmp/out',
      '--modes', 'both',
      '--seed-action', 'seed_gallery',
      '--error-action', 'trigger_error',
    ]);
    assert.deepEqual(parsed.themes, ['/tmp/a', '/tmp/b']);
    assert.equal(parsed.plugin, '.');
    assert.equal(parsed.out, '/tmp/out');
    assert.deepEqual(parsed.modes, ['light', 'dark']);
    assert.equal(parsed.seedAction, 'seed_gallery');
    assert.equal(parsed.errorAction, 'trigger_error');
    assert.equal(parsed.includeBase, true);
    assert.equal(parsed.autoExtreme, true);
  });

  void it('defaults to base plus all three extreme fixtures covering all four nav models and banner cards', () => {
    const list = resolveThemeRunList({ requestedThemes: [], fixturesThemesDir: FIXTURES_THEMES });
    assert.deepEqual(list.map((t) => t.id), ['base', 'extreme-topbar', 'extreme-dock', 'extreme-rail']);
    assert.deepEqual(list.map((t) => t.navModel), ['sidebar', 'topbar', 'dock', 'rail']);
    assert.equal(list.some((t) => t.nodeCard === 'banner'), true);
  });

  void it('auto-adds extreme-topbar when given themes pick no alt nav.model or node.card', () => {
    const list = resolveThemeRunList({
      requestedThemes: [join(FIXTURES_THEMES, 'sentinel')],
      fixturesThemesDir: FIXTURES_THEMES,
    });
    assert.deepEqual(list.map((t) => t.id), ['base', 'sentinel', 'extreme-topbar']);
    assert.equal(list[2].source, 'auto-extreme');
  });

  void it('does not add auto-extreme when given themes already pick alt nav.model and banner node.card', () => {
    const list = resolveThemeRunList({
      requestedThemes: [join(FIXTURES_THEMES, 'extreme-dock')],
      fixturesThemesDir: FIXTURES_THEMES,
    });
    assert.deepEqual(list.map((t) => t.id), ['base', 'extreme-dock']);
  });

  void it('resolves view-gallery manifest across all five plugin slots', () => {
    const meta = readPluginManifest(GALLERY_DIR);
    assert.equal(meta.pluginId, 'view-gallery');
    assert.equal(meta.surfaces.length, 61);
    const grouped = groupSurfacesBySlot(meta.surfaces);
    assert.equal(grouped.app_page.length, 13);
    assert.equal(grouped.project_section.length, 12);
    assert.equal(grouped.agent_section.length, 12);
    assert.equal(grouped.inspector_panel.length, 12);
    assert.deepEqual([...grouped.session_view_section.keys()], ['summary']);
    assert.equal(grouped.session_view_section.get('summary')?.length, 12);
  });

  void it('resolves reveal triggers for projects, flows, and nav items', () => {
    assert.deepEqual(resolveThemedRevealTriggers('workspace-switcher-item-prj_1'), [
      'context-bar-project-trigger',
      'topbar-project-trigger',
    ]);
    assert.deepEqual(resolveThemedRevealTriggers('sidebar-flow-flw_themed_views'), [
      'context-bar-flows-trigger',
      'topbar-project-trigger',
    ]);
    assert.deepEqual(resolveThemedRevealTriggers('nav-item-plugin-view-gallery-app_table'), [
      'topbar-more-trigger',
      'dock-more-trigger',
      'rail-more-trigger',
    ]);
  });
});

void describe('PLUGVIEW-03 CSS Color 4 parsing, alpha compositing, and WCAG 2.1 contrast', () => {
  void it('parses rgb, rgba, color(srgb), oklch, and transparent accurately', () => {
    assert.deepEqual(parseCssColor('rgb(255, 128, 0)'), { r: 255, g: 128, b: 0, a: 1 });
    assert.deepEqual(parseCssColor('rgba(10, 20, 30, 0.5)'), { r: 10, g: 20, b: 30, a: 0.5 });
    assert.deepEqual(parseCssColor('color(srgb 1 0.5 0 / 0.25)'), { r: 255, g: 127.5, b: 0, a: 0.25 });
    assert.deepEqual(parseCssColor('transparent'), { r: 0, g: 0, b: 0, a: 0 });

    const white = parseCssColor('oklch(1 0 0)');
    assert.deepEqual(white, { r: 255, g: 255, b: 255, a: 1 });
    const black = parseCssColor('oklch(0 0 0)');
    assert.deepEqual(black, { r: 0, g: 0, b: 0, a: 1 });
    assert.deepEqual(oklchToSrgb(1, 0, 0), [255, 255, 255]);
  });

  void it('computes exact WCAG 2.1 contrast ratios including alpha-composited translucent layers', () => {
    const black = { r: 0, g: 0, b: 0, a: 1 };
    const white = { r: 255, g: 255, b: 255, a: 1 };
    assert.equal(Number(contrastRatio(black, white).toFixed(2)), 21);
    assert.equal(Number(contrastRatio(white, white).toFixed(2)), 1);

    // 50% black translucent panel over white yields rgb(127.5, 127.5, 127.5)
    const painted = resolvePaintedBackground([{ r: 0, g: 0, b: 0, a: 0.5 }], white);
    assert.equal(Math.round(painted.r), 128);
    // White text on mid-gray (~#808080) has ~3.95:1 contrast (< 4.5:1)
    assert.equal(contrastRatio(white, painted) < 4.5, true);
    // Darker 80% black glass panel over white gives white text > 10:1 contrast
    const darkGlass = compositeOver({ r: 0, g: 0, b: 0, a: 0.8 }, white);
    assert.equal(contrastRatio(white, darkGlass) > 10, true);
  });
});

void describe('PLUGVIEW-03 surface evaluator (drawn, fits, reads, works, contract, error-state)', () => {
  const validParts = new Set(readContractPartNames(CONTRACT_PATH));

  const cleanSnapshot = (overrides = {}) => ({
    surfaceId: 'app_table',
    slot: 'app_page',
    viewKind: 'table',
    found: true,
    expectNonEmpty: true,
    expectErrorNotice: false,
    expectedPackId: 'sentinel',
    htmlThemePack: 'sentinel',
    insideLocked: false,
    errorBoundaries: [],
    viewportWidth: 1440,
    viewportHeight: 900,
    docScrollWidth: 1440,
    surfaceRect: { width: 800, height: 420 },
    viewBodyFound: true,
    viewBodyRect: { width: 780, height: 360 },
    loadErrorText: null,
    statusNoticeText: null,
    slotOverflow: [],
    clippedText: [],
    textSamples: [
      { label: 'td', text: 'Baseline fixture row', fg: { r: 15, g: 15, b: 18, a: 1 }, bg: { r: 250, g: 250, b: 252, a: 1 }, fontSizePx: 14 },
    ],
    controls: [
      { label: 'plugin-action-seed_gallery', width: 120, height: 32, isTop: true, coveredBy: null, tookFocus: true, showsFocus: true },
    ],
    partsObserved: {
      'plugin-surface': { count: 1, durations: ['0.145s'] },
      table: { count: 1, durations: ['0.162s'] },
    },
    tokenMismatches: [],
    ...overrides,
  });

  void it('passes a clean surface matching all five §9.5 guarantees', () => {
    const res = evaluateSurfaceSnapshot(cleanSnapshot(), {
      validParts,
      expectedDurations: { 'plugin-surface': 145, table: 162 },
    });
    assert.equal(res.passed, true);
    assert.equal(res.failures.length, 0);
    assert.equal(res.metrics.minContrast > 15, true);
  });

  void it('catches error boundaries, empty boxes, overflow, cut text, low contrast, bad controls, and contract drift', () => {
    const broken = cleanSnapshot({
      errorBoundaries: ['Something went wrong'],
      viewBodyRect: { width: 0, height: 0 },
      expectErrorNotice: true,
      statusNoticeText: null,
      docScrollWidth: 1580,
      slotOverflow: [{ label: 'table', right: 1520, slotRight: 900, text: 'Wide' }],
      clippedText: [{ label: 'p', scrollWidth: 600, clientWidth: 300, text: 'Cut' }],
      textSamples: [
        { label: 'p', text: 'Faint', fg: { r: 170, g: 170, b: 170, a: 1 }, bg: { r: 245, g: 245, b: 245, a: 1 }, fontSizePx: 14 },
      ],
      controls: [
        { label: 'tiny-btn', width: 18, height: 18, isTop: false, coveredBy: 'div#overlay', tookFocus: true, showsFocus: false },
      ],
      insideLocked: true,
      partsObserved: {
        'plugin-surface': { count: 1, durations: ['0.2s'] },
        'not-a-real-part': { count: 1, durations: ['0s'] },
      },
      tokenMismatches: [{ token: '--foreground', root: 'oklch(0.2 0 0)', surface: 'oklch(0.5 0 0)' }],
    });

    const res = evaluateSurfaceSnapshot(broken, {
      validParts,
      expectedDurations: { 'plugin-surface': 145 },
    });
    assert.equal(res.passed, false);
    const categories = new Set(res.failures.map((f) => f.category));
    assert.deepEqual([...categories].sort(), ['contract', 'drawn', 'error-state', 'fits', 'reads', 'works']);
  });

  void it('parses CSS duration values and builds a valid 1-step inspector flow', () => {
    assert.equal(parseCssDurationMs('0.145s'), 145);
    assert.equal(parseCssDurationMs('120ms, 200ms'), 120);
    const flow = buildThemedViewsFlow('agt_test');
    assert.equal(flow.agents.length, 1);
    assert.equal(flow.connections.length, 1);
  });

  void it('stages only manifest-declared files when given a theme Git repository', () => {
    const tmp = mkdtempSync(join(tmpdir(), 'plugview03-stage-'));
    try {
      const repoDir = join(tmp, 'sample-theme');
      const stageRoot = join(tmp, 'staged');
      mkdirSync(join(repoDir, '.git'), { recursive: true });
      mkdirSync(join(repoDir, 'assets'), { recursive: true });
      mkdirSync(join(repoDir, 'tools'), { recursive: true });
      writeFileSync(join(repoDir, '.git', 'HEAD'), 'ref: refs/heads/dev\n');
      writeFileSync(join(repoDir, 'tools', 'build.mjs'), '// excluded\n');
      writeFileSync(join(repoDir, 'assets', 'bg.png'), 'png');
      writeFileSync(join(repoDir, 'theme.json'), '{}\n');
      writeFileSync(join(repoDir, 'prometheon-theme.json'), JSON.stringify({
        id: 'sample-theme',
        theme: 'theme.json',
        assets: [{ id: 'bg', file: 'assets/bg.png' }],
      }));
      const staged = stageThemePackIfGitRepo(repoDir, stageRoot);
      assert.equal(existsSync(join(staged, 'prometheon-theme.json')), true);
      assert.equal(existsSync(join(staged, 'theme.json')), true);
      assert.equal(existsSync(join(staged, 'assets', 'bg.png')), true);
      assert.equal(existsSync(join(staged, '.git')), false);
      assert.equal(existsSync(join(staged, 'tools')), false);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
