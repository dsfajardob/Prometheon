// Pure CLI argument parsing, theme run-list resolution, plugin manifest slot grouping,
// and navigation reveal-trigger helpers for PLUGVIEW-03 (Spec §9.5).
import { existsSync, readFileSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';

export const PLUGIN_SLOTS = [
  'project_section',
  'agent_section',
  'app_page',
  'session_view_section',
  'inspector_panel',
];

export const DEFAULT_EXTREME_FIXTURES = [
  'extreme-topbar',
  'extreme-dock',
  'extreme-rail',
];

/**
 * Reads `prometheon-theme.json` and `theme.json` from a theme pack directory.
 * @param {string} themeDir
 */
export function readThemeMeta(themeDir) {
  const dir = resolve(themeDir);
  const manifestPath = join(dir, 'prometheon-theme.json');
  if (!existsSync(manifestPath)) {
    throw new Error(`Theme folder is missing prometheon-theme.json: ${dir}`);
  }
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const themeFile = join(dir, manifest.theme ?? 'theme.json');
  const theme = existsSync(themeFile) ? JSON.parse(readFileSync(themeFile, 'utf8')) : {};
  const id = typeof manifest.id === 'string' && manifest.id.trim() !== '' ? manifest.id.trim() : basename(dir);
  const rawModes = Array.isArray(manifest.modes) && manifest.modes.length > 0 ? manifest.modes : ['light', 'dark'];
  const modes = rawModes.filter((m) => m === 'light' || m === 'dark');
  const navModel = typeof theme?.slots?.['nav.model'] === 'string' ? theme.slots['nav.model'] : 'sidebar';
  const nodeCard = typeof theme?.slots?.['node.card'] === 'string' ? theme.slots['node.card'] : 'standard';
  const expectedDurations = {};
  for (const [partName, def] of Object.entries(theme?.parts ?? {})) {
    const dur = def?.base?.transition?.duration;
    if (typeof dur === 'number' && Number.isFinite(dur)) {
      expectedDurations[partName] = dur;
    }
  }
  return {
    id,
    dir,
    modes: modes.length > 0 ? modes : ['light'],
    navModel,
    nodeCard,
    expectedDurations,
  };
}

/**
 * Builds the ordered list of themes to check (Spec §9.5 & LINE-C-THEMES-BUILD.md PLUGVIEW-03).
 *
 * - When `requestedThemes` is empty, runs `base` + `extreme-topbar` + `extreme-dock` + `extreme-rail`.
 * - When `requestedThemes` is non-empty, includes `base` (unless `includeBase: false` or already
 *   listed), each requested theme folder, and automatically appends `extreme-topbar` if `autoExtreme`
 *   is true and no given theme picks a non-default `nav.model` or `node.card: banner`.
 *
 * @param {{
 *   requestedThemes?: readonly string[],
 *   fixturesThemesDir: string,
 *   includeBase?: boolean,
 *   autoExtreme?: boolean,
 *   requestedModes?: readonly ('light' | 'dark')[] | null,
 * }} options
 */
export function resolveThemeRunList(options) {
  const {
    requestedThemes = [],
    fixturesThemesDir,
    includeBase = true,
    autoExtreme = true,
    requestedModes = null,
  } = options;

  const baseEntry = {
    id: 'base',
    dir: null,
    modes: ['light', 'dark'],
    navModel: 'sidebar',
    nodeCard: 'standard',
    expectedDurations: {},
    source: 'base',
  };

  const applyModes = (entry) => {
    if (!requestedModes || requestedModes.length === 0) {
      // Default to each theme's primary supported mode (light if available, else dark) to stay
      // fast while still verifying dark-only packs in dark mode; `--modes light,dark` tests both.
      const primary = entry.modes.includes('light') ? ['light'] : [entry.modes[0]];
      return { ...entry, runModes: primary };
    }
    const matching = requestedModes.filter((m) => entry.modes.includes(m));
    return { ...entry, runModes: matching.length > 0 ? matching : [entry.modes[0]] };
  };

  const list = [];
  const seenIds = new Set();
  const pushUnique = (entry) => {
    if (seenIds.has(entry.id)) return;
    seenIds.add(entry.id);
    list.push(applyModes(entry));
  };

  if (requestedThemes.length === 0) {
    if (includeBase) pushUnique(baseEntry);
    for (const fixtureId of DEFAULT_EXTREME_FIXTURES) {
      const dir = join(fixturesThemesDir, fixtureId);
      const meta = readThemeMeta(dir);
      pushUnique({ ...meta, source: 'default-extreme' });
    }
    return list;
  }

  const normalized = requestedThemes.map((t) => t.trim()).filter(Boolean);
  if (includeBase && !normalized.includes('base')) {
    pushUnique(baseEntry);
  }

  const givenMetas = [];
  for (const item of normalized) {
    if (item === 'base') {
      pushUnique(baseEntry);
      continue;
    }
    const meta = readThemeMeta(item);
    givenMetas.push(meta);
    pushUnique({ ...meta, source: 'given' });
  }

  if (autoExtreme) {
    const hasAltNav = givenMetas.some((m) => m.navModel !== 'sidebar');
    const hasAltCard = givenMetas.some((m) => m.nodeCard !== 'standard');
    if (!hasAltNav || !hasAltCard) {
      const extDir = join(fixturesThemesDir, 'extreme-topbar');
      const meta = readThemeMeta(extDir);
      pushUnique({ ...meta, source: 'auto-extreme' });
    }
  }

  return list;
}

/**
 * Reads a plugin's `prometheon-plugin.json` manifest and extracts its declared surfaces and actions.
 * @param {string} pluginDir
 */
export function readPluginManifest(pluginDir) {
  const dir = resolve(pluginDir);
  const manifestPath = join(dir, 'prometheon-plugin.json');
  if (!existsSync(manifestPath)) {
    throw new Error(`Plugin folder is missing prometheon-plugin.json: ${dir}`);
  }
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const pluginId = manifest.plugin_id;
  if (typeof pluginId !== 'string' || pluginId.trim() === '') {
    throw new Error(`Plugin manifest is missing plugin_id: ${manifestPath}`);
  }
  const surfaces = Array.isArray(manifest.contributes?.surfaces) ? manifest.contributes.surfaces : [];
  const actions = Array.isArray(manifest.contributes?.actions) ? manifest.contributes.actions : [];
  return {
    dir,
    pluginId,
    name: manifest.name ?? pluginId,
    version: manifest.version ?? '0.0.0',
    surfaces,
    actions,
    manifest,
  };
}

/**
 * Groups declared plugin surfaces by slot (and by `session_view` for `session_view_section`).
 * @param {readonly { id: string, title: string, slot: string, view: string, data_file: string, session_view?: string | null, actions?: readonly string[] }[]} surfaces
 */
export function groupSurfacesBySlot(surfaces) {
  const bySlot = {
    project_section: [],
    agent_section: [],
    app_page: [],
    session_view_section: new Map(),
    inspector_panel: [],
  };
  for (const s of surfaces) {
    if (s.slot === 'session_view_section') {
      const view = typeof s.session_view === 'string' && s.session_view.length > 0 ? s.session_view : 'summary';
      const arr = bySlot.session_view_section.get(view) ?? [];
      arr.push(s);
      bySlot.session_view_section.set(view, arr);
    } else if (Array.isArray(bySlot[s.slot])) {
      bySlot[s.slot].push(s);
    }
  }
  return bySlot;
}

/**
 * Parses CLI arguments for `scripts/themed-views-check.mjs`.
 * Supports:
 *   --themes <dir>...
 *   --plugin <dir>
 *   --out <dir>
 *   --checkout <dir>
 *   --modes light|dark|light,dark
 *   --seed-action <action_id>
 *   --error-action <action_id>
 *   --no-base
 *   --no-auto-extreme
 *   --help
 * @param {readonly string[]} argv
 */
export function parseCliArgs(argv) {
  const opts = {
    themes: [],
    plugin: null,
    out: null,
    checkout: null,
    modes: null,
    seedAction: null,
    errorAction: null,
    includeBase: true,
    autoExtreme: true,
    help: false,
  };

  let i = 0;
  while (i < argv.length) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      opts.help = true;
      i += 1;
    } else if (arg === '--themes' || arg === '--theme') {
      i += 1;
      let count = 0;
      while (i < argv.length && !argv[i].startsWith('-')) {
        for (const piece of argv[i].split(',').map((s) => s.trim()).filter(Boolean)) {
          opts.themes.push(piece);
          count += 1;
        }
        i += 1;
      }
      if (count === 0) throw new Error(`${arg} requires at least one theme folder or "base"`);
    } else if (arg === '--plugin') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error('--plugin requires a folder path');
      opts.plugin = next;
      i += 2;
    } else if (arg === '--out') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error('--out requires a folder path');
      opts.out = next;
      i += 2;
    } else if (arg === '--checkout') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error('--checkout requires a core repo path');
      opts.checkout = next;
      i += 2;
    } else if (arg === '--modes' || arg === '--mode') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error(`${arg} requires light, dark, or light,dark`);
      const parsed = next.split(',').map((s) => s.trim().toLowerCase()).filter(Boolean);
      const modes = [];
      for (const m of parsed) {
        if (m === 'both') {
          if (!modes.includes('light')) modes.push('light');
          if (!modes.includes('dark')) modes.push('dark');
        } else if (m === 'light' || m === 'dark') {
          if (!modes.includes(m)) modes.push(m);
        } else {
          throw new Error(`Unsupported mode "${m}" (expected light, dark, or both)`);
        }
      }
      opts.modes = modes;
      i += 2;
    } else if (arg === '--seed-action') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error('--seed-action requires an action id');
      opts.seedAction = next;
      i += 2;
    } else if (arg === '--error-action') {
      const next = argv[i + 1];
      if (!next || next.startsWith('-')) throw new Error('--error-action requires an action id');
      opts.errorAction = next;
      i += 2;
    } else if (arg === '--no-base') {
      opts.includeBase = false;
      i += 1;
    } else if (arg === '--no-auto-extreme') {
      opts.autoExtreme = false;
      i += 1;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return opts;
}

/**
 * Returns the reveal trigger `data-testid`s for targets hidden inside non-sidebar navigation
 * popovers (`topbar`, `dock`, `rail`).
 * @param {string} testId
 * @returns {readonly string[]}
 */
export function resolveThemedRevealTriggers(testId) {
  if (testId.startsWith('workspace-switcher-item-') || testId.startsWith('sidebar-project-expand-')) {
    return ['context-bar-project-trigger', 'topbar-project-trigger'];
  }
  if (testId.startsWith('sidebar-flow-')) {
    return ['context-bar-flows-trigger', 'topbar-project-trigger'];
  }
  if (testId.startsWith('nav-item-')) {
    return ['topbar-more-trigger', 'dock-more-trigger', 'rail-more-trigger'];
  }
  return [];
}
