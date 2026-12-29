#!/usr/bin/env node
/**
 * Standalone cross-platform OS app-icon sync script for Prometheon.
 *
 * Pure Node ESM with zero external dependencies.
 *
 * Usage:
 *   node scripts/os/set-app-icon.mjs --icon <path-to-png-or-icns> [--app <Prometheon.app>] [--refresh-dock] [--dry-run]
 *   node scripts/os/set-app-icon.mjs --theme <id> [--themes-dir <dir>] [--app <Prometheon.app>] [--refresh-dock] [--dry-run]
 *   node scripts/os/set-app-icon.mjs --reset [--app <Prometheon.app>] [--refresh-dock] [--dry-run]
 *   node scripts/os/set-app-icon.mjs --help
 *
 * Exit codes:
 *   0  Icon applied/reset (or dry-run plan printed).
 *   1  Runtime or validation failure (missing icon/bundle/theme, OS command failure).
 *   2  Invalid CLI usage.
 */
import { execFileSync } from 'node:child_process';
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import os from 'node:os';
import path, { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(SCRIPT_DIR, '..', '..');
export const DEFAULT_THEMES_DIR = resolve(REPO_ROOT, '..', 'themes');
export const BUILTIN_THEME_ID = 'base';
export const THEME_MANIFEST_FILENAME = 'prometheon-theme.json';
export const LINUX_ICON_BASENAME = 'dev.prometheon.flow.png';
export const MAX_ICON_BYTES = 16 * 1024 * 1024;

const THEME_ID_RE = /^[a-z][a-z0-9_-]{1,39}$/;
const PNG_SIGNATURE = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const ICNS_SIGNATURE = Uint8Array.from([0x69, 0x63, 0x6e, 0x73]); // "icns"
const IHDR_SIGNATURE = Uint8Array.from([0x49, 0x48, 0x44, 0x52]); // "IHDR"

export const USAGE = `Usage:
  node scripts/os/set-app-icon.mjs --icon <path-to-png-or-icns> [--app <Prometheon.app>] [--refresh-dock] [--dry-run]
  node scripts/os/set-app-icon.mjs --theme <id> [--themes-dir <dir>] [--app <Prometheon.app>] [--refresh-dock] [--dry-run]
  node scripts/os/set-app-icon.mjs --reset [--app <Prometheon.app>] [--refresh-dock] [--dry-run]

Applies or resets Prometheon's OS application icon on macOS, Windows, and Linux.

Options:
  --icon <path>        Path to a PNG (all platforms) or ICNS (macOS) icon file
  --theme <id>         Resolve app_icon (or preview) from <themes-dir>/<id>/prometheon-theme.json
                       ("base" resets to the built-in Prometheon icon)
  --themes-dir <dir>   Folder holding theme packs (default: ${DEFAULT_THEMES_DIR})
  --reset              Restore the built-in default Prometheon icon
  --app <path>         Target bundle/shortcut path (repeatable; macOS defaults to auto-discovery)
  --refresh-dock       macOS only (opt-in): run "killall Dock" so pinned Dock icons refresh immediately
  --dry-run            Print planned actions without writing files or invoking OS commands
  -h, --help           Show this help message`;

/**
 * Static JXA script executed via `osascript -l JavaScript -e <script> -- <mode> <appPath> [iconPath]`.
 * Never interpolates user arguments into code; all inputs arrive strictly through `argv`.
 */
export const JXA_SET_APP_ICON_SCRIPT = [
  'ObjC.import("AppKit");',
  'ObjC.import("Foundation");',
  'function run(argv) {',
  '  var mode = argv[0];',
  '  var appPath = argv[1];',
  '  var iconPath = argv.length > 2 ? argv[2] : "";',
  '  var ws = $.NSWorkspace.sharedWorkspace;',
  '  var img = $();',
  '  if (mode === "set") {',
  '    img = $.NSImage.alloc.initWithContentsOfFile($(iconPath));',
  '    if (!img || img.isNil()) {',
  '      throw new Error("Failed to load icon image: " + iconPath);',
  '    }',
  '  } else if (mode !== "reset") {',
  '    throw new Error("Unsupported mode: " + mode);',
  '  }',
  '  var ok = ws.setIconForFileOptions(img, $(appPath), 0);',
  '  if (!ok) {',
  '    throw new Error("NSWorkspace.setIconForFileOptions failed for: " + appPath);',
  '  }',
  '  var fm = $.NSFileManager.defaultManager;',
  '  var attrs = $.NSDictionary.dictionaryWithObjectForKey($.NSDate.date, $.NSFileModificationDate);',
  '  fm.setAttributesOfItemAtPathError(attrs, $(appPath), $());',
  '}',
].join('\n');

/**
 * Static PowerShell script updating existing Prometheon `.lnk` shortcuts and calling SHChangeNotify.
 * All dynamic values are supplied exclusively via environment variables (zero string interpolation).
 */
export const WINDOWS_SHORTCUT_PS = [
  '$ErrorActionPreference = "Stop"',
  '$mode = $env:PROMETHEON_ICON_MODE',
  '$icoPath = $env:PROMETHEON_ICON_ICO_PATH',
  '$explicitRaw = $env:PROMETHEON_SHORTCUT_PATHS',
  '$shortcuts = New-Object System.Collections.Generic.List[string]',
  'if ($explicitRaw) {',
  '  foreach ($line in ($explicitRaw -split "`r?`n")) {',
  '    if ($line -and (Test-Path -LiteralPath $line -PathType Leaf)) {',
  '      $shortcuts.Add($line)',
  '    }',
  '  }',
  '} else {',
  '  $roots = @(',
  '    [Environment]::GetFolderPath("Programs"),',
  '    [Environment]::GetFolderPath("CommonPrograms"),',
  '    [Environment]::GetFolderPath("Desktop"),',
  '    [Environment]::GetFolderPath("CommonDesktopDirectory")',
  '  ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Container) } | Select-Object -Unique',
  '  foreach ($root in $roots) {',
  '    Get-ChildItem -LiteralPath $root -Filter "*Prometheon*.lnk" -Recurse -ErrorAction SilentlyContinue | ForEach-Object {',
  '      $shortcuts.Add($_.FullName)',
  '    }',
  '  }',
  '}',
  'if ($shortcuts.Count -gt 0) {',
  '  $shell = New-Object -ComObject WScript.Shell',
  '  foreach ($lnk in ($shortcuts | Select-Object -Unique)) {',
  '    $sc = $shell.CreateShortcut($lnk)',
  '    if ($mode -eq "set") {',
  '      $sc.IconLocation = "$icoPath,0"',
  '    } else {',
  '      if ($sc.TargetPath) { $sc.IconLocation = "$($sc.TargetPath),0" } else { $sc.IconLocation = "" }',
  '    }',
  '    $sc.Save()',
  '  }',
  '}',
  `Add-Type -Namespace PrometheonIcon -Name ShellNotify -MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(uint wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);'`,
  '[PrometheonIcon.ShellNotify]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)',
].join('\n');

function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function hasMagicPrefix(bytes, signature) {
  if (!(bytes instanceof Uint8Array) || bytes.byteLength < signature.byteLength) return false;
  for (let i = 0; i < signature.byteLength; i += 1) {
    if (bytes[i] !== signature[i]) return false;
  }
  return true;
}

/**
 * Inspects file magic bytes and returns `'png'`, `'icns'`, or `null`.
 * @param {Uint8Array} bytes
 * @returns {'png' | 'icns' | null}
 */
export function detectIconFormat(bytes) {
  if (hasMagicPrefix(bytes, PNG_SIGNATURE)) return 'png';
  if (bytes instanceof Uint8Array && bytes.byteLength >= 8 && hasMagicPrefix(bytes, ICNS_SIGNATURE)) {
    return 'icns';
  }
  return null;
}

/**
 * Wraps raw PNG bytes inside a valid Vista+ PNG-in-ICO container (22-byte header + PNG payload).
 * @param {Uint8Array} pngBytes
 * @returns {Buffer}
 */
export function buildPngIcoBuffer(pngBytes) {
  if (!(pngBytes instanceof Uint8Array)) {
    throw new TypeError('buildPngIcoBuffer expects a Uint8Array or Buffer');
  }
  if (pngBytes.byteLength < 24 || !hasMagicPrefix(pngBytes, PNG_SIGNATURE)) {
    throw new Error('Input bytes are not a valid PNG image');
  }
  if (!hasMagicPrefix(pngBytes.subarray(12, 16), IHDR_SIGNATURE)) {
    throw new Error('PNG image is missing an IHDR header chunk');
  }
  if (pngBytes.byteLength > 0xffffffff) {
    throw new Error('PNG image exceeds maximum ICO entry size');
  }

  const view = new DataView(pngBytes.buffer, pngBytes.byteOffset, pngBytes.byteLength);
  const width = view.getUint32(16, false);
  const height = view.getUint32(20, false);
  if (width === 0 || height === 0) {
    throw new Error(`PNG image has invalid dimensions: ${width}x${height}`);
  }

  const out = Buffer.alloc(22 + pngBytes.byteLength);
  // ICONDIR (6 bytes)
  out.writeUInt16LE(0, 0); // idReserved
  out.writeUInt16LE(1, 2); // idType = 1 (ICO)
  out.writeUInt16LE(1, 4); // idCount = 1
  // ICONDIRENTRY (16 bytes)
  out.writeUInt8(width >= 256 ? 0 : width, 6); // bWidth (0 encodes 256+)
  out.writeUInt8(height >= 256 ? 0 : height, 7); // bHeight (0 encodes 256+)
  out.writeUInt8(0, 8); // bColorCount
  out.writeUInt8(0, 9); // bReserved
  out.writeUInt16LE(1, 10); // wPlanes
  out.writeUInt16LE(32, 12); // wBitCount
  out.writeUInt32LE(pngBytes.byteLength, 14); // dwBytesInRes
  out.writeUInt32LE(22, 18); // dwImageOffset
  Buffer.from(pngBytes.buffer, pngBytes.byteOffset, pngBytes.byteLength).copy(out, 22);
  return out;
}

/**
 * Builds injection-safe `osascript` argv for macOS `NSWorkspace.setIconForFileOptions`.
 * @param {'set' | 'reset'} mode
 * @param {string} appPath
 * @param {string} [iconPath]
 * @returns {string[]}
 */
export function buildMacosOsascriptArgs(mode, appPath, iconPath) {
  if (mode !== 'set' && mode !== 'reset') {
    throw new Error(`Invalid macOS icon mode: ${String(mode)}`);
  }
  if (typeof appPath !== 'string' || appPath.length === 0 || appPath.includes('\0')) {
    throw new Error('macOS app bundle path must be a non-empty string without NUL bytes');
  }
  if (mode === 'set') {
    if (typeof iconPath !== 'string' || iconPath.length === 0 || iconPath.includes('\0')) {
      throw new Error('Icon path is required when mode is "set"');
    }
    return ['-l', 'JavaScript', '-e', JXA_SET_APP_ICON_SCRIPT, '--', 'set', appPath, iconPath];
  }
  return ['-l', 'JavaScript', '-e', JXA_SET_APP_ICON_SCRIPT, '--', 'reset', appPath];
}

/**
 * Parses CLI arguments into a normalized options object. Throws on invalid usage.
 * Leaves `themesDir` as `null` when `--themes-dir` is omitted so theme resolution can check
 * `$FLOW_DATA_DIR/themes` before falling back to `DEFAULT_THEMES_DIR`.
 * @param {readonly string[]} argv
 */
export function parseArgs(argv) {
  let icon = null;
  let theme = null;
  let reset = false;
  let themesDir = null;
  const appPaths = [];
  let refreshDock = false;
  let dryRun = false;

  const readOptionValue = (flag, inlineValue, index) => {
    if (inlineValue !== undefined) {
      if (inlineValue.length === 0) throw new Error(`Missing value for ${flag}`);
      return { value: inlineValue, nextIndex: index };
    }
    const next = argv[index + 1];
    if (next === undefined || next.length === 0 || next.startsWith('--')) {
      throw new Error(`Missing value for ${flag}`);
    }
    return { value: next, nextIndex: index + 1 };
  };

  for (let i = 0; i < argv.length; i += 1) {
    const raw = argv[i];
    if (raw === '-h' || raw === '--help') {
      return { help: true };
    }
    if (raw === '--reset') {
      reset = true;
      continue;
    }
    if (raw === '--refresh-dock') {
      refreshDock = true;
      continue;
    }
    if (raw === '--dry-run') {
      dryRun = true;
      continue;
    }

    const eqIdx = raw.indexOf('=');
    const flag = eqIdx === -1 ? raw : raw.slice(0, eqIdx);
    const inlineValue = eqIdx === -1 ? undefined : raw.slice(eqIdx + 1);

    if (flag === '--icon') {
      const parsed = readOptionValue(flag, inlineValue, i);
      icon = parsed.value;
      i = parsed.nextIndex;
      continue;
    }
    if (flag === '--theme') {
      const parsed = readOptionValue(flag, inlineValue, i);
      theme = parsed.value;
      i = parsed.nextIndex;
      continue;
    }
    if (flag === '--themes-dir') {
      const parsed = readOptionValue(flag, inlineValue, i);
      themesDir = parsed.value;
      i = parsed.nextIndex;
      continue;
    }
    if (flag === '--app') {
      const parsed = readOptionValue(flag, inlineValue, i);
      appPaths.push(parsed.value);
      i = parsed.nextIndex;
      continue;
    }

    if (raw.startsWith('-')) {
      throw new Error(`Unknown argument: ${raw}`);
    }
    throw new Error(`Unexpected positional argument: ${raw}`);
  }

  const modeCount = Number(icon !== null) + Number(theme !== null) + Number(reset);
  if (modeCount === 0) {
    throw new Error('Specify one of --icon <path>, --theme <id>, or --reset');
  }
  if (modeCount > 1) {
    throw new Error('Options --icon, --theme, and --reset are mutually exclusive');
  }

  if (theme !== null && !THEME_ID_RE.test(theme)) {
    throw new Error(`Invalid --theme id "${theme}": expected /^[a-z][a-z0-9_-]{1,39}$/`);
  }

  const resolvedMode = reset || theme === BUILTIN_THEME_ID ? 'reset' : icon !== null ? 'icon' : 'theme';

  return {
    help: false,
    mode: resolvedMode,
    iconPath: icon !== null ? resolve(icon) : null,
    themeId: theme,
    themesDir: themesDir !== null ? resolve(themesDir) : null,
    appPaths: appPaths.map((p) => resolve(p)),
    refreshDock,
    dryRun,
  };
}

/**
 * Resolves a theme's icon image path from `<themesDir>/<themeId>/prometheon-theme.json`.
 * Returns `null` for `'base'` (signaling `--reset`). When `themesDir` is `null`/`undefined`,
 * checks `$FLOW_DATA_DIR/themes/<themeId>/prometheon-theme.json` before falling back to
 * `defaultThemesDir` (`DEFAULT_THEMES_DIR`). Prefers `manifest.app_icon`, falling back to
 * `manifest.preview` only when `app_icon` is absent. Refuses symlinks and path escapes.
 * @param {string} themeId
 * @param {string | null} [themesDir]
 * @param {{ env?: NodeJS.ProcessEnv, defaultThemesDir?: string }} [options]
 * @returns {string | null}
 */
export function resolveThemeIconPath(themeId, themesDir = null, options = {}) {
  if (typeof themeId !== 'string' || !THEME_ID_RE.test(themeId)) {
    throw new Error(`Invalid theme id "${themeId}"`);
  }
  if (themeId === BUILTIN_THEME_ID) {
    return null;
  }

  let resolvedThemesDir;
  if (typeof themesDir === 'string' && themesDir.length > 0) {
    resolvedThemesDir = resolve(themesDir);
  } else {
    const env = options.env ?? process.env;
    const fallbackDir = resolve(options.defaultThemesDir ?? DEFAULT_THEMES_DIR);
    const flowDataDir = env.FLOW_DATA_DIR?.trim();
    const dataThemesDir = flowDataDir && flowDataDir.length > 0 ? resolve(flowDataDir, 'themes') : null;
    resolvedThemesDir =
      dataThemesDir !== null && existsSync(join(dataThemesDir, themeId, THEME_MANIFEST_FILENAME))
        ? dataThemesDir
        : fallbackDir;
  }
  const themeDir = resolve(resolvedThemesDir, themeId);
  if (!existsSync(themeDir) || !statSync(themeDir).isDirectory()) {
    throw new Error(`Theme folder not found: ${themeDir}`);
  }

  const manifestPath = join(themeDir, THEME_MANIFEST_FILENAME);
  if (!existsSync(manifestPath)) {
    throw new Error(`Theme manifest not found: ${manifestPath}`);
  }
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  } catch (err) {
    throw new Error(
      `Failed to parse ${manifestPath}: ${err instanceof Error ? err.message : String(err)}`,
      { cause: err },
    );
  }
  if (!isRecord(manifest)) {
    throw new Error(`Invalid theme manifest object in ${manifestPath}`);
  }

  const hasAppIcon = manifest.app_icon !== undefined && manifest.app_icon !== null;
  const fieldName = hasAppIcon ? 'app_icon' : 'preview';
  const assetId = hasAppIcon ? manifest.app_icon : manifest.preview;

  if (typeof assetId !== 'string' || assetId.length === 0) {
    throw new Error(
      `Theme "${themeId}" manifest has neither "app_icon" nor "preview" image asset`,
    );
  }

  const assets = Array.isArray(manifest.assets) ? manifest.assets : [];
  const asset = assets.find(
    (entry) =>
      isRecord(entry) &&
      entry.id === assetId &&
      entry.kind === 'image' &&
      typeof entry.file === 'string' &&
      entry.file.length > 0,
  );
  if (!asset) {
    throw new Error(
      `Theme "${themeId}" declares ${fieldName} "${assetId}", which does not match an image asset in manifest.assets`,
    );
  }

  if (isAbsolute(asset.file) || asset.file.includes('\0')) {
    throw new Error(`Theme "${themeId}" asset "${assetId}" has an unsafe file path`);
  }

  const candidate = resolve(themeDir, asset.file);
  const rel = relative(themeDir, candidate);
  if (rel.length === 0 || rel.startsWith('..') || isAbsolute(rel)) {
    throw new Error(`Theme "${themeId}" asset "${assetId}" escapes the theme folder`);
  }

  let lstat;
  try {
    lstat = lstatSync(candidate);
  } catch {
    throw new Error(`Theme "${themeId}" icon asset file does not exist: ${candidate}`);
  }
  if (lstat.isSymbolicLink() || !lstat.isFile()) {
    throw new Error(`Theme "${themeId}" icon asset must be a regular file (not a symlink): ${candidate}`);
  }

  const realThemeDir = realpathSync(themeDir);
  const realCandidate = realpathSync(candidate);
  if (!realCandidate.startsWith(`${realThemeDir}${sep}`)) {
    throw new Error(`Theme "${themeId}" icon asset resolves outside the theme folder`);
  }

  return candidate;
}

/**
 * Discovers existing macOS `.app` bundle directories.
 * Explicit `--app` entries are strictly validated; otherwise checks `PROMETHEON_APP_BUNDLE_PATH`
 * (exclusive when set) or default release/Applications paths.
 * @param {{ appPaths?: readonly string[], env?: NodeJS.ProcessEnv, repoRoot?: string, homeDir?: string }} [options]
 * @returns {string[]}
 */
export function discoverMacosAppBundles(options = {}) {
  const appPaths = options.appPaths ?? [];
  const env = options.env ?? process.env;
  const repoRoot = options.repoRoot ?? REPO_ROOT;
  const homeDir = options.homeDir ?? os.homedir();

  const isExistingAppDir = (targetPath) => {
    if (!targetPath.toLowerCase().endsWith('.app')) return false;
    try {
      return statSync(targetPath).isDirectory();
    } catch {
      return false;
    }
  };

  if (appPaths.length > 0) {
    const validated = [];
    const seen = new Set();
    for (const rawPath of appPaths) {
      const resolved = resolve(rawPath);
      if (!isExistingAppDir(resolved)) {
        throw new Error(`macOS app bundle not found or not a .app directory: ${resolved}`);
      }
      const key = realpathSync(resolved);
      if (!seen.has(key)) {
        seen.add(key);
        validated.push(resolved);
      }
    }
    return validated;
  }

  const envBundle = env.PROMETHEON_APP_BUNDLE_PATH?.trim();
  const candidates =
    envBundle && envBundle.length > 0
      ? [resolve(envBundle)]
      : [
          join(repoRoot, 'target', 'release', 'bundle', 'macos', 'Prometheon.app'),
          '/Applications/Prometheon.app',
          join(homeDir, 'Applications', 'Prometheon.app'),
        ];

  const found = [];
  const seen = new Set();
  for (const candidate of candidates) {
    if (!isExistingAppDir(candidate)) continue;
    let key = candidate;
    try {
      key = realpathSync(candidate);
    } catch {
      // Keep resolved path when realpath is unavailable.
    }
    if (!seen.has(key)) {
      seen.add(key);
      found.push(candidate);
    }
  }
  return found;
}

/**
 * Resolves `%LOCALAPPDATA%\Prometheon\theme-app-icon.ico`.
 * @param {NodeJS.ProcessEnv} [env]
 * @param {string} [homeDir]
 * @returns {string}
 */
export function resolveWindowsIcoPath(env = process.env, homeDir = os.homedir()) {
  const localAppData =
    env.LOCALAPPDATA && env.LOCALAPPDATA.length > 0
      ? env.LOCALAPPDATA
      : path.win32.join(homeDir, 'AppData', 'Local');
  return path.win32.join(localAppData, 'Prometheon', 'theme-app-icon.ico');
}

/**
 * Builds an injection-safe PowerShell invocation passing all paths via environment variables.
 * @param {'set' | 'reset'} mode
 * @param {string} icoPath
 * @param {NodeJS.ProcessEnv} [env]
 * @param {readonly string[]} [explicitShortcuts]
 */
export function buildWindowsPowershellInvocation(
  mode,
  icoPath,
  env = process.env,
  explicitShortcuts = [],
) {
  if (mode !== 'set' && mode !== 'reset') {
    throw new Error(`Invalid Windows icon mode: ${String(mode)}`);
  }
  const nextEnv = {
    ...env,
    PROMETHEON_ICON_MODE: mode,
    PROMETHEON_ICON_ICO_PATH: icoPath,
  };
  if (explicitShortcuts.length > 0) {
    nextEnv.PROMETHEON_SHORTCUT_PATHS = explicitShortcuts.join('\n');
  } else {
    delete nextEnv.PROMETHEON_SHORTCUT_PATHS;
  }
  return {
    command: 'powershell.exe',
    args: ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', WINDOWS_SHORTCUT_PS],
    env: nextEnv,
  };
}

/**
 * Resolves Linux XDG hicolor icon and desktop entry paths.
 * @param {NodeJS.ProcessEnv} [env]
 * @param {string} [homeDir]
 */
export function resolveLinuxPaths(env = process.env, homeDir = os.homedir()) {
  const xdgDataHome =
    env.XDG_DATA_HOME && env.XDG_DATA_HOME.length > 0
      ? env.XDG_DATA_HOME
      : path.posix.join(homeDir, '.local', 'share');
  const hicolorDir = path.posix.join(xdgDataHome, 'icons', 'hicolor');
  const iconDest = path.posix.join(hicolorDir, '256x256', 'apps', LINUX_ICON_BASENAME);
  const desktopFiles = [
    path.posix.join(xdgDataHome, 'applications', 'prometheon.desktop'),
    path.posix.join(xdgDataHome, 'applications', 'dev.prometheon.flow.desktop'),
  ];
  return { xdgDataHome, hicolorDir, iconDest, desktopFiles };
}

function readValidatedIcon(iconPath, platform) {
  let stat;
  try {
    stat = statSync(iconPath);
  } catch {
    throw new Error(`Icon file not found: ${iconPath}`);
  }
  if (!stat.isFile()) {
    throw new Error(`Icon path is not a regular file: ${iconPath}`);
  }
  if (stat.size === 0) {
    throw new Error(`Icon file is empty: ${iconPath}`);
  }
  if (stat.size > MAX_ICON_BYTES) {
    throw new Error(`Icon file exceeds ${MAX_ICON_BYTES} byte limit: ${iconPath}`);
  }
  const bytes = readFileSync(iconPath);
  const format = detectIconFormat(bytes);
  if (format === null) {
    throw new Error(`Unsupported icon file format (expected PNG or ICNS): ${iconPath}`);
  }
  if (platform !== 'darwin' && format !== 'png') {
    throw new Error(`Platform "${platform}" requires a PNG icon (received ${format}): ${iconPath}`);
  }
  return { bytes, format };
}

/**
 * Executes (or dry-runs) an OS app-icon sync for macOS, Windows, or Linux.
 * Supports dependency injection (`platform`, `env`, `homeDir`, `repoRoot`, `execFile`, `log`) for testing.
 */
export function applyAppIcon(options) {
  const platform = options.platform ?? process.platform;
  const env = options.env ?? process.env;
  const homeDir = options.homeDir ?? os.homedir();
  const repoRoot = options.repoRoot ?? REPO_ROOT;
  const execFile = options.execFile ?? execFileSync;
  const log = options.log ?? ((line) => console.log(line));
  const dryRun = options.dryRun === true;
  const refreshDock = options.refreshDock === true;
  const appPaths = options.appPaths ?? [];

  let actionMode = options.mode === 'reset' ? 'reset' : 'set';
  let resolvedIconPath = options.iconPath ?? null;

  if (options.mode === 'theme') {
    const themeIcon = resolveThemeIconPath(options.themeId, options.themesDir ?? null, {
      env,
      defaultThemesDir: options.defaultThemesDir ?? DEFAULT_THEMES_DIR,
    });
    if (themeIcon === null) {
      actionMode = 'reset';
      resolvedIconPath = null;
    } else {
      actionMode = 'set';
      resolvedIconPath = themeIcon;
    }
  }

  let validatedIcon = null;
  if (actionMode === 'set') {
    if (!resolvedIconPath) {
      throw new Error('No icon path resolved for set mode');
    }
    validatedIcon = readValidatedIcon(resolvedIconPath, platform);
  }

  if (platform === 'darwin') {
    const bundles = discoverMacosAppBundles({ appPaths, env, repoRoot, homeDir });
    if (bundles.length === 0) {
      throw new Error(
        'No macOS Prometheon.app bundle found. Pass --app <path/to/Prometheon.app> or set PROMETHEON_APP_BUNDLE_PATH.',
      );
    }

    const actions = [];
    for (const bundlePath of bundles) {
      const args = buildMacosOsascriptArgs(actionMode, bundlePath, resolvedIconPath ?? undefined);
      actions.push({ command: 'osascript', args, target: bundlePath });
      if (dryRun) {
        log(
          `[dry-run] darwin: ${actionMode === 'set' ? `set ${resolvedIconPath}` : 'reset'} -> ${bundlePath}`,
        );
      } else {
        execFile('osascript', args, { stdio: 'pipe' });
        log(
          `darwin: ${actionMode === 'set' ? `applied ${resolvedIconPath}` : 'reset icon'} -> ${bundlePath}`,
        );
      }
    }

    if (refreshDock) {
      actions.push({ command: 'killall', args: ['Dock'], target: 'Dock' });
      if (dryRun) {
        log('[dry-run] darwin: killall Dock');
      } else {
        execFile('killall', ['Dock'], { stdio: 'pipe' });
        log('darwin: refreshed Dock');
      }
    }

    return { platform, mode: actionMode, iconPath: resolvedIconPath, targets: bundles, actions, dryRun };
  }

  if (platform === 'win32') {
    const icoPath = resolveWindowsIcoPath(env, homeDir);
    const icoBuffer = actionMode === 'set' ? buildPngIcoBuffer(validatedIcon.bytes) : null;
    const ps = buildWindowsPowershellInvocation(actionMode, icoPath, env, appPaths);

    if (dryRun) {
      log(
        `[dry-run] win32: ${actionMode === 'set' ? `write ICO (${icoBuffer.byteLength} bytes)` : 'remove ICO'} -> ${icoPath}`,
      );
      log('[dry-run] win32: update Prometheon .lnk shortcuts and invoke SHChangeNotify via powershell.exe');
    } else {
      if (actionMode === 'set') {
        mkdirSync(dirname(icoPath), { recursive: true });
        writeFileSync(icoPath, icoBuffer);
      } else {
        rmSync(icoPath, { force: true });
      }
      execFile(ps.command, ps.args, { env: ps.env, stdio: 'pipe' });
      log(`win32: ${actionMode === 'set' ? `applied ${icoPath}` : 'reset icon'}`);
    }

    return {
      platform,
      mode: actionMode,
      iconPath: resolvedIconPath,
      targets: [icoPath],
      actions: [{ command: ps.command, args: ps.args, env: ps.env }],
      dryRun,
    };
  }

  if (platform === 'linux') {
    const { hicolorDir, iconDest, desktopFiles } = resolveLinuxPaths(env, homeDir);
    const existingDesktops = desktopFiles.filter((filePath) => existsSync(filePath));
    const cacheArgs = ['-f', '-t', hicolorDir];
    const actions = [];

    if (dryRun) {
      log(
        `[dry-run] linux: ${actionMode === 'set' ? `copy ${resolvedIconPath}` : 'remove'} -> ${iconDest}`,
      );
      for (const desktopPath of existingDesktops) {
        log(`[dry-run] linux: touch ${desktopPath}`);
      }
      if (actionMode === 'set' || existsSync(hicolorDir)) {
        actions.push({ command: 'gtk-update-icon-cache', args: cacheArgs });
        log(`[dry-run] linux: gtk-update-icon-cache ${cacheArgs.join(' ')}`);
      }
    } else {
      if (actionMode === 'set') {
        mkdirSync(dirname(iconDest), { recursive: true });
        copyFileSync(resolvedIconPath, iconDest);
      } else {
        rmSync(iconDest, { force: true });
      }
      const now = new Date();
      for (const desktopPath of existingDesktops) {
        utimesSync(desktopPath, now, now);
      }
      if (existsSync(hicolorDir)) {
        actions.push({ command: 'gtk-update-icon-cache', args: cacheArgs });
        try {
          execFile('gtk-update-icon-cache', cacheArgs, { stdio: 'pipe' });
        } catch (err) {
          if (!isRecord(err) || err.code !== 'ENOENT') {
            throw err;
          }
        }
      }
      log(`linux: ${actionMode === 'set' ? `applied ${iconDest}` : 'reset icon'}`);
    }

    return {
      platform,
      mode: actionMode,
      iconPath: resolvedIconPath,
      targets: [iconDest],
      desktopFiles: existingDesktops,
      actions,
      dryRun,
    };
  }

  throw new Error(`Unsupported platform: ${platform}`);
}

export function main(argv, runtime = {}) {
  const log = runtime.log ?? ((line) => console.log(line));
  const error = runtime.error ?? ((line) => console.error(line));

  let opts;
  try {
    opts = parseArgs(argv);
  } catch (err) {
    error(err instanceof Error ? err.message : String(err));
    error(USAGE);
    return 2;
  }

  if (opts.help) {
    log(USAGE);
    return 0;
  }

  try {
    applyAppIcon({
      ...opts,
      defaultThemesDir: runtime.defaultThemesDir ?? DEFAULT_THEMES_DIR,
      platform: runtime.platform,
      env: runtime.env,
      homeDir: runtime.homeDir,
      repoRoot: runtime.repoRoot,
      execFile: runtime.execFile,
      log,
    });
    return 0;
  } catch (err) {
    error(`set-app-icon: ${err instanceof Error ? err.message : String(err)}`);
    return 1;
  }
}

const isEntrypoint =
  process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href;

if (isEntrypoint) {
  process.exitCode = main(process.argv.slice(2));
}
