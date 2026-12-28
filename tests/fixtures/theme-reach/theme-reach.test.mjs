// Unit tests for KIT-02 fixtures, NAV-03 #165 reveal helpers, sentinel reach, integrity,
// same-boxes, pointer-ports flow, and 200-edge benchmark evaluators.
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import { resolveRevealTriggers, ensureRevealed } from './nav-helpers.mjs';
import { NAV_CARD_PAIRINGS, buildBench200Flow, buildPortsFlow, materializePairingPacks } from './pairings.mjs';
import {
  evaluateIntegrity, evaluateLockedImmunity, evaluatePanBenchmark,
  evaluateReach, evaluateSameBoxes, parseCssDurationMs, parseSentinelExpectations,
} from './checks.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, '../../..');
const CONTRACT_PATH = join(ROOT, 'definitions/theme-contract.json');
const THEMES_DIR = join(ROOT, 'tests/fixtures/themes');

void describe('KIT-02 extreme-* fixtures coverage of contract slots (§B.1)', () => {
  void it('provides valid extreme-topbar, extreme-dock, and extreme-rail fixtures covering all non-default slot values', () => {
    const contract = JSON.parse(readFileSync(CONTRACT_PATH, 'utf8'));
    const fixtureIds = ['extreme-topbar', 'extreme-dock', 'extreme-rail'];
    const packs = fixtureIds.map((id) => {
      const dir = join(THEMES_DIR, id);
      assert.equal(existsSync(join(dir, 'prometheon-theme.json')), true, `${id} manifest missing`);
      assert.equal(existsSync(join(dir, 'theme.json')), true, `${id} theme.json missing`);
      const manifest = JSON.parse(readFileSync(join(dir, 'prometheon-theme.json'), 'utf8'));
      const theme = JSON.parse(readFileSync(join(dir, 'theme.json'), 'utf8'));
      assert.equal(manifest.id, id);
      for (const asset of manifest.assets ?? []) {
        assert.equal(existsSync(join(dir, asset.file)), true, `${id} missing asset ${asset.file}`);
      }
      return { id, manifest, theme };
    });

    // Also include derived pairings for slots with >3 non-default values (toast.corner has 4).
    const tmp = mkdtempSync(join(tmpdir(), 'kit02-pairings-'));
    try {
      const { pairings } = materializePairingPacks(THEMES_DIR, tmp);
      assert.equal(pairings.length, 8);
      const navSet = new Set(pairings.map((p) => `${p.nav}:${p.card}`));
      for (const nav of ['sidebar', 'topbar', 'dock', 'rail']) {
        for (const card of ['standard', 'banner']) {
          assert.equal(navSet.has(`${nav}:${card}`), true, `missing pairing ${nav}:${card}`);
        }
      }
      const allThemes = [
        ...packs.map((p) => p.theme),
        ...pairings.map((p) => JSON.parse(readFileSync(join(p.dir, 'theme.json'), 'utf8'))),
      ];

      for (const [slotName, def] of Object.entries(contract.slots)) {
        if (!Array.isArray(def.values)) continue;
        const nonDefaults = def.values.slice(1);
        const picked = new Set(allThemes.map((t) => t.slots?.[slotName]).filter((v) => v !== undefined));
        for (const val of nonDefaults) {
          assert.equal(
            picked.has(val),
            true,
            `non-default slot value ${slotName}=${JSON.stringify(val)} not picked by extreme-* fixtures/pairings`,
          );
        }
      }
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});

void describe('NAV-03 #165 reveal trigger resolution', () => {
  void it('resolves popover triggers for sidebar-flow-* and overflow triggers for nav-item-*', () => {
    assert.deepEqual(resolveRevealTriggers('sidebar-flow-flw_trading_desk'), [
      'context-bar-flows-trigger',
      'topbar-project-trigger',
    ]);
    assert.deepEqual(resolveRevealTriggers('nav-item-settings'), [
      'topbar-more-trigger',
      'dock-more-trigger',
      'rail-more-trigger',
    ]);
    assert.deepEqual(resolveRevealTriggers('toolbar-run'), []);
  });

  void it('clicks the matching reveal trigger when a flow or nav item is not yet visible', async () => {
    const clicked = [];
    let revealed = false;
    const ui = {
      evaluate: async (expr) => {
        if (expr.includes('sidebar-flow-flw_demo')) return revealed;
        if (expr.includes('context-bar-flows-trigger')) return true;
        return false;
      },
      clickRawId: async (id) => {
        clicked.push(id);
        if (id === 'context-bar-flows-trigger') revealed = true;
      },
      waitFor: async () => undefined,
    };
    const used = await ensureRevealed(ui, 'sidebar-flow-flw_demo');
    assert.equal(used, 'context-bar-flows-trigger');
    assert.deepEqual(clicked, ['context-bar-flows-trigger']);
  });
});

void describe('Sentinel reach & locked-surface immunity evaluators', () => {
  void it('parses all 110 non-guarded parts with unique transition durations from sentinel', () => {
    const { expectedByPart, guardedParts, allParts } = parseSentinelExpectations(
      CONTRACT_PATH,
      join(THEMES_DIR, 'sentinel/theme.json'),
    );
    assert.equal(allParts.length, 112);
    assert.deepEqual(guardedParts.sort(), ['answer-key', 'question-title']);
    assert.equal(Object.keys(expectedByPart).length, 110);
    const durations = new Set(Object.values(expectedByPart).map((e) => e.durationMs));
    assert.equal(durations.size, 110, 'every sentinel part must carry a distinct duration');
  });

  void it('fails by exact part name when a rendered part does not receive its sentinel value', () => {
    assert.equal(parseCssDurationMs('0.145s'), 145);
    assert.equal(parseCssDurationMs('145ms, 200ms'), 145);
    const expected = { button: { durationMs: 112 }, card: { durationMs: 114 }, badge: { durationMs: 105 } };
    const obs = {
      button: { count: 4, observedDurations: ['0.112s'], screens: ['home'] },
      card: { count: 2, observedDurations: ['0.15s'], screens: ['home'] },
    };
    const res = evaluateReach(expected, obs);
    assert.equal(res.passed, false);
    assert.equal(res.reachedCount, 1);
    assert.equal(res.failedCount, 1);
    assert.equal(res.failed[0].part, 'card');
    assert.match(res.failed[0].reason, /part "card"/);
    assert.deepEqual(res.unmounted, ['badge']);
  });

  void it('detects any computed-style drift on a locked surface', () => {
    const base = { color: 'rgb(10, 10, 10)', backgroundColor: 'rgb(250, 250, 250)' };
    assert.equal(evaluateLockedImmunity(base, { ...base }).passed, true);
    const drifted = evaluateLockedImmunity(base, { ...base, color: 'rgb(200, 0, 0)' });
    assert.equal(drifted.passed, false);
    assert.equal(drifted.diffs[0].property, 'color');
  });
});

void describe('Integrity, same-boxes, GRAPH-05 flow & GRAPH-08 200-edge benchmark', () => {
  void it('catches overflow, clipped controls, overlap, missing focus ring, and reduced-effects backdrop-filter', () => {
    const clean = evaluateIntegrity({
      screen: 'home', effects: 'reduced', viewportWidth: 1440, viewportHeight: 900, scrollWidth: 1440,
      clippedControls: [], undersizedControls: [], overlappingPairs: [], backdropElements: [],
      focusRingVisible: true, focusTarget: 'nav-item-home', htmlEffectsAttr: 'reduced',
    });
    assert.equal(clean.passed, true);

    const broken = evaluateIntegrity({
      screen: 'home', effects: 'reduced', viewportWidth: 1440, viewportHeight: 900, scrollWidth: 1520,
      clippedControls: [{ label: 'btn-a', rect: {} }],
      undersizedControls: [{ label: 'tiny', width: 16, height: 16 }],
      overlappingPairs: [{ a: 'nav-1', b: 'nav-2', area: 40 }],
      backdropElements: [{ label: 'dock', filter: 'blur(20px)' }],
      focusRingVisible: false, focusTarget: null, htmlEffectsAttr: 'full',
    });
    assert.equal(broken.passed, false);
    assert.equal(broken.failures.length, 7);
  });

  void it('verifies same-boxes width parity and height tolerance across near/middle/far tiers', () => {
    const std = {
      near: { 'node-1': { width: 240, height: 120, tier: 'near' } },
      middle: { 'node-1': { width: 240, height: 112, tier: 'middle' } },
      far: { 'node-1': { width: 240, height: 96, tier: 'far' } },
    };
    const okBan = {
      near: { 'node-1': { width: 240.5, height: 124, tier: 'near' } },
      middle: { 'node-1': { width: 240, height: 116, tier: 'middle' } },
      far: { 'node-1': { width: 240, height: 98, tier: 'far' } },
    };
    assert.equal(evaluateSameBoxes(std, okBan).passed, true);

    const wideBan = { ...okBan, far: { 'node-1': { width: 270, height: 98, tier: 'far' } } };
    assert.equal(evaluateSameBoxes(std, wideBan).passed, false);
  });

  void it('builds a valid 200-edge acyclic benchmark flow and 2-agent pointer-ports flow', () => {
    const bench = buildBench200Flow('agt_test');
    assert.equal(bench.connections.length, 201);
    assert.equal(bench.connections.filter((c) => c.from_node !== 'node-start').length, 200);
    assert.equal(bench.agents.length, 30);
    assert.equal(bench.turns.length, 1);
    assert.equal(new Set(bench.connections.map((c) => c.id)).size, 201);

    const ports = buildPortsFlow('agt_test');
    assert.equal(ports.agents.length, 2);
    assert.equal(ports.connections.length, 2);
    assert.equal(NAV_CARD_PAIRINGS.length, 8);
  });

  void it('evaluates GRAPH-08 panning frame-time benchmark within <= +10% budget', () => {
    const base = Array(20).fill(16.6);
    const fast = Array(20).fill(17.5);
    const slow = Array(20).fill(24.0);
    assert.equal(evaluatePanBenchmark(base, fast).passed, true);
    assert.equal(evaluatePanBenchmark(base, slow).passed, false);
  });
});
