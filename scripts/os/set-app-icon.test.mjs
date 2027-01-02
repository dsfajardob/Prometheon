import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import path, { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  JXA_SET_APP_ICON_SCRIPT,
  LINUX_ICON_BASENAME,
  WINDOWS_SHORTCUT_PS,
  applyAppIcon,
  buildMacosOsascriptArgs,
  buildPngIcoBuffer,
  buildWindowsPowershellInvocation,
  detectIconFormat,
  discoverMacosAppBundles,
  main,
  parseArgs,
  resolveLinuxPaths,
  resolveThemeIconPath,
  resolveWindowsIcoPath,
} from './set-app-icon.mjs';

const SCRIPT_PATH = fileURLToPath(new URL('./set-app-icon.mjs', import.meta.url));
const REPO_ICON_PNG = fileURLToPath(new URL('../../crates/flow-tauri/icons/128x128@2x.png', import.meta.url));

/** Builds a minimal synthetic PNG header + IHDR chunk with arbitrary width/height. */
function makeSyntheticPng(width, height) {
  const buf = Buffer.alloc(33);
  // 8-byte PNG signature
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  // IHDR chunk length (13) + type "IHDR"
  buf.writeUInt32BE(13, 8);
  buf.write('IHDR', 12, 'ascii');
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  buf.writeUInt8(8, 24); // bit depth
  buf.writeUInt8(6, 25); // RGBA
  // trailing dummy bytes
  buf.writeUInt32BE(0x12345678, 29);
  return buf;
}

function makeSyntheticIcns() {
  const buf = Buffer.alloc(16);
  buf.write('icns', 0, 'ascii');
  buf.writeUInt32BE(16, 4);
  return buf;
}

function withTempDir(fn) {
  const dir = mkdtempSync(join(tmpdir(), 'set-app-icon-test-'));
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

void test('parseArgs handles --icon, --theme, --theme base, --reset, --app, --refresh-dock, --dry-run and --help', () => {
  assert.deepEqual(parseArgs(['--help']), { help: true });
  assert.deepEqual(parseArgs(['-h']), { help: true });

  const iconOpts = parseArgs([
    '--icon',
    '/tmp/a.png',
    '--app',
    '/tmp/One.app',
    '--app=/tmp/Two.app',
    '--refresh-dock',
    '--dry-run',
  ]);
  assert.equal(iconOpts.help, false);
  assert.equal(iconOpts.mode, 'icon');
  assert.equal(iconOpts.iconPath, path.resolve('/tmp/a.png'));
  assert.deepEqual(iconOpts.appPaths, [path.resolve('/tmp/One.app'), path.resolve('/tmp/Two.app')]);
  assert.equal(iconOpts.refreshDock, true);
  assert.equal(iconOpts.dryRun, true);

  const themeOpts = parseArgs(['--theme=kiln', '--themes-dir', '/tmp/themes']);
  assert.equal(themeOpts.mode, 'theme');
  assert.equal(themeOpts.themeId, 'kiln');
  assert.equal(themeOpts.themesDir, path.resolve('/tmp/themes'));
  assert.equal(themeOpts.refreshDock, false);
  assert.equal(themeOpts.dryRun, false);

  const implicitDirThemeOpts = parseArgs(['--theme', 'kiln']);
  assert.equal(implicitDirThemeOpts.mode, 'theme');
  assert.equal(implicitDirThemeOpts.themesDir, null);

  const baseThemeOpts = parseArgs(['--theme', 'base']);
  assert.equal(baseThemeOpts.mode, 'reset');
  assert.equal(baseThemeOpts.themeId, 'base');

  const resetOpts = parseArgs(['--reset']);
  assert.equal(resetOpts.mode, 'reset');
  assert.equal(resetOpts.iconPath, null);
  assert.equal(resetOpts.themeId, null);
});

void test('parseArgs rejects missing, conflicting, malformed, or unknown arguments', () => {
  assert.throws(() => parseArgs([]), /Specify one of/);
  assert.throws(() => parseArgs(['--icon', '/a.png', '--reset']), /mutually exclusive/);
  assert.throws(() => parseArgs(['--icon', '/a.png', '--theme', 'kiln']), /mutually exclusive/);
  assert.throws(() => parseArgs(['--theme', 'kiln', '--reset']), /mutually exclusive/);
  assert.throws(() => parseArgs(['--icon']), /Missing value for --icon/);
  assert.throws(() => parseArgs(['--icon', '--dry-run']), /Missing value for --icon/);
  assert.throws(() => parseArgs(['--theme=']), /Missing value for --theme/);
  assert.throws(() => parseArgs(['--theme', '../evil']), /Invalid --theme id/);
  assert.throws(() => parseArgs(['--theme', 'Kiln']), /Invalid --theme id/);
  assert.throws(() => parseArgs(['--unknown']), /Unknown argument/);
  assert.throws(() => parseArgs(['--reset', 'extra']), /Unexpected positional argument/);
});

void test('buildPngIcoBuffer writes a valid 22-byte Vista+ PNG-in-ICO header followed by verbatim PNG bytes', () => {
  const png256 = makeSyntheticPng(256, 256);
  const ico256 = buildPngIcoBuffer(png256);
  assert.equal(ico256.byteLength, 22 + png256.byteLength);
  // ICONDIR
  assert.equal(ico256.readUInt16LE(0), 0); // reserved
  assert.equal(ico256.readUInt16LE(2), 1); // type = ICO
  assert.equal(ico256.readUInt16LE(4), 1); // count = 1
  // ICONDIRENTRY
  assert.equal(ico256.readUInt8(6), 0); // 256 -> 0
  assert.equal(ico256.readUInt8(7), 0); // 256 -> 0
  assert.equal(ico256.readUInt8(8), 0); // colorCount
  assert.equal(ico256.readUInt8(9), 0); // reserved
  assert.equal(ico256.readUInt16LE(10), 1); // planes
  assert.equal(ico256.readUInt16LE(12), 32); // bitCount
  assert.equal(ico256.readUInt32LE(14), png256.byteLength); // bytesInRes
  assert.equal(ico256.readUInt32LE(18), 22); // imageOffset
  assert.deepEqual(ico256.subarray(22), png256);

  // 1024x1024 encodes 0x0 per ICO spec; smaller sizes encode exact dimensions.
  const ico1024 = buildPngIcoBuffer(makeSyntheticPng(1024, 1024));
  assert.equal(ico1024.readUInt8(6), 0);
  assert.equal(ico1024.readUInt8(7), 0);

  const icoSmall = buildPngIcoBuffer(makeSyntheticPng(64, 32));
  assert.equal(icoSmall.readUInt8(6), 64);
  assert.equal(icoSmall.readUInt8(7), 32);

  // Real PNG fixture from the repo works too.
  const realPng = readFileSync(REPO_ICON_PNG);
  const realIco = buildPngIcoBuffer(realPng);
  assert.equal(realIco.byteLength, 22 + realPng.byteLength);
  assert.equal(realIco.readUInt32LE(14), realPng.byteLength);
  assert.deepEqual(realIco.subarray(22), realPng);

  // Rejects invalid inputs.
  assert.throws(() => buildPngIcoBuffer('not-bytes'), TypeError);
  assert.throws(() => buildPngIcoBuffer(Buffer.from('hello')), /valid PNG/);
  assert.throws(() => buildPngIcoBuffer(makeSyntheticIcns()), /valid PNG/);
  const badIhdr = makeSyntheticPng(256, 256);
  badIhdr.write('XXXX', 12, 'ascii');
  assert.throws(() => buildPngIcoBuffer(badIhdr), /IHDR/);
  assert.throws(() => buildPngIcoBuffer(makeSyntheticPng(0, 256)), /invalid dimensions/);
});

void test('detectIconFormat identifies PNG and ICNS magic bytes and rejects unknown data', () => {
  assert.equal(detectIconFormat(makeSyntheticPng(256, 256)), 'png');
  assert.equal(detectIconFormat(makeSyntheticIcns()), 'icns');
  assert.equal(detectIconFormat(Buffer.from('<svg></svg>')), null);
});

void test('buildMacosOsascriptArgs passes dynamic paths exclusively after -- with zero JXA code interpolation', () => {
  const maliciousApp = `/tmp/$(touch /tmp/pwn); '"; \`id\`/Prometheon.app`;
  const maliciousIcon = `/tmp/a'b"c$(whoami)\nicon.png`;

  const setArgs = buildMacosOsascriptArgs('set', maliciousApp, maliciousIcon);
  assert.equal(setArgs[0], '-l');
  assert.equal(setArgs[1], 'JavaScript');
  assert.equal(setArgs[2], '-e');
  assert.equal(setArgs[3], JXA_SET_APP_ICON_SCRIPT);
  assert.equal(setArgs[4], '--');
  assert.equal(setArgs[5], 'set');
  assert.equal(setArgs[6], maliciousApp);
  assert.equal(setArgs[7], maliciousIcon);
  assert.ok(!setArgs[3].includes(maliciousApp));
  assert.ok(!setArgs[3].includes(maliciousIcon));
  assert.ok(setArgs[3].includes('NSWorkspace.sharedWorkspace'));
  assert.ok(setArgs[3].includes('setIconForFileOptions'));
  assert.ok(setArgs[3].includes('NSFileModificationDate'));

  const resetArgs = buildMacosOsascriptArgs('reset', maliciousApp);
  assert.deepEqual(resetArgs, ['-l', 'JavaScript', '-e', JXA_SET_APP_ICON_SCRIPT, '--', 'reset', maliciousApp]);

  assert.throws(() => buildMacosOsascriptArgs('bogus', '/Applications/Prometheon.app'), /Invalid macOS icon mode/);
  assert.throws(() => buildMacosOsascriptArgs('set', '/Applications/Prometheon.app'), /Icon path is required/);
  assert.throws(() => buildMacosOsascriptArgs('reset', '/bad\0/Prometheon.app'), /NUL/);
});

void test('resolveThemeIconPath handles base, prefers app_icon over preview, falls back to preview, and blocks escapes/symlinks', () => {
  withTempDir((dir) => {
    assert.equal(resolveThemeIconPath('base', dir), null);

    // Theme with both app_icon and preview -> picks app_icon.
    const kilnDir = join(dir, 'kiln');
    mkdirSync(join(kilnDir, 'assets'), { recursive: true });
    writeFileSync(join(kilnDir, 'assets', 'app-icon.png'), makeSyntheticPng(1024, 1024));
    writeFileSync(join(kilnDir, 'assets', 'preview.png'), makeSyntheticPng(512, 512));
    writeFileSync(
      join(kilnDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'kiln',
        app_icon: 'app-icon',
        preview: 'preview-img',
        assets: [
          { id: 'app-icon', kind: 'image', file: 'assets/app-icon.png' },
          { id: 'preview-img', kind: 'image', file: 'assets/preview.png' },
        ],
      }),
    );
    assert.equal(resolveThemeIconPath('kiln', dir), join(kilnDir, 'assets', 'app-icon.png'));

    // Theme with only preview -> falls back to preview image asset.
    const previewOnlyDir = join(dir, 'preview_only');
    mkdirSync(join(previewOnlyDir, 'assets'), { recursive: true });
    writeFileSync(join(previewOnlyDir, 'assets', 'card.png'), makeSyntheticPng(256, 256));
    writeFileSync(
      join(previewOnlyDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'preview_only',
        preview: 'card',
        assets: [{ id: 'card', kind: 'image', file: 'assets/card.png' }],
      }),
    );
    assert.equal(resolveThemeIconPath('preview_only', dir), join(previewOnlyDir, 'assets', 'card.png'));

    // Theme with neither app_icon nor preview -> throws.
    const noIconDir = join(dir, 'no_icon');
    mkdirSync(noIconDir, { recursive: true });
    writeFileSync(join(noIconDir, 'prometheon-theme.json'), JSON.stringify({ id: 'no_icon', assets: [] }));
    assert.throws(() => resolveThemeIconPath('no_icon', dir), /neither "app_icon" nor "preview"/);

    // Theme whose app_icon points to a non-image asset -> throws.
    const badKindDir = join(dir, 'bad_kind');
    mkdirSync(join(badKindDir, 'assets'), { recursive: true });
    writeFileSync(join(badKindDir, 'assets', 'font.woff2'), 'dummy');
    writeFileSync(
      join(badKindDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'bad_kind',
        app_icon: 'f1',
        assets: [{ id: 'f1', kind: 'font', file: 'assets/font.woff2' }],
      }),
    );
    assert.throws(() => resolveThemeIconPath('bad_kind', dir), /does not match an image asset/);

    // Path traversal inside manifest asset -> refused.
    const escapeDir = join(dir, 'escape_pack');
    mkdirSync(escapeDir, { recursive: true });
    writeFileSync(join(dir, 'outside.png'), makeSyntheticPng(64, 64));
    writeFileSync(
      join(escapeDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'escape_pack',
        app_icon: 'bad',
        assets: [{ id: 'bad', kind: 'image', file: '../outside.png' }],
      }),
    );
    assert.throws(() => resolveThemeIconPath('escape_pack', dir), /escapes the theme folder/);

    // Symlinked asset -> refused.
    const linkDir = join(dir, 'symlink_pack');
    mkdirSync(join(linkDir, 'assets'), { recursive: true });
    symlinkSync(join(dir, 'outside.png'), join(linkDir, 'assets', 'icon.png'));
    writeFileSync(
      join(linkDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'symlink_pack',
        app_icon: 'sym',
        assets: [{ id: 'sym', kind: 'image', file: 'assets/icon.png' }],
      }),
    );
    assert.throws(() => resolveThemeIconPath('symlink_pack', dir), /not a symlink/);

    // Invalid theme id -> refused.
    assert.throws(() => resolveThemeIconPath('../kiln', dir), /Invalid theme id/);

    // When themesDir is omitted (null), checks FLOW_DATA_DIR/themes first before falling back to defaultThemesDir.
    const dataDir = join(dir, 'flow-data');
    const dataKilnDir = join(dataDir, 'themes', 'kiln');
    mkdirSync(join(dataKilnDir, 'assets'), { recursive: true });
    writeFileSync(join(dataKilnDir, 'assets', 'data-icon.png'), makeSyntheticPng(256, 256));
    writeFileSync(
      join(dataKilnDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'kiln',
        app_icon: 'app-icon',
        assets: [{ id: 'app-icon', kind: 'image', file: 'assets/data-icon.png' }],
      }),
    );
    assert.equal(
      resolveThemeIconPath('kiln', null, { env: { FLOW_DATA_DIR: dataDir }, defaultThemesDir: dir }),
      join(dataKilnDir, 'assets', 'data-icon.png'),
    );
    // Theme absent from FLOW_DATA_DIR/themes falls back to defaultThemesDir.
    assert.equal(
      resolveThemeIconPath('preview_only', null, { env: { FLOW_DATA_DIR: dataDir }, defaultThemesDir: dir }),
      join(previewOnlyDir, 'assets', 'card.png'),
    );
  });
});

void test('discoverMacosAppBundles honors explicit --app, PROMETHEON_APP_BUNDLE_PATH isolation, and default bundle paths', () => {
  withTempDir((dir) => {
    const envApp = join(dir, 'Env.app');
    const repoRoot = join(dir, 'repo');
    const releaseApp = join(repoRoot, 'target', 'release', 'bundle', 'macos', 'Prometheon.app');
    const homeDir = join(dir, 'home');
    const homeApp = join(homeDir, 'Applications', 'Prometheon.app');
    mkdirSync(envApp, { recursive: true });
    mkdirSync(releaseApp, { recursive: true });
    mkdirSync(homeApp, { recursive: true });

    // PROMETHEON_APP_BUNDLE_PATH isolates discovery to that bundle alone.
    const fromEnv = discoverMacosAppBundles({
      env: { PROMETHEON_APP_BUNDLE_PATH: envApp },
      repoRoot,
      homeDir,
    });
    assert.deepEqual(fromEnv, [envApp]);

    // Default auto-discovery finds existing release and ~/Applications bundles (plus /Applications if installed on host).
    const fromDefault = discoverMacosAppBundles({ env: {}, repoRoot, homeDir });
    assert.ok(fromDefault.includes(releaseApp));
    assert.ok(fromDefault.includes(homeApp));

    // Explicit --app validates existence and .app suffix, and deduplicates.
    assert.deepEqual(discoverMacosAppBundles({ appPaths: [envApp, envApp], env: {} }), [envApp]);
    assert.throws(() => discoverMacosAppBundles({ appPaths: [join(dir, 'Missing.app')], env: {} }), /not found/);
    assert.throws(() => discoverMacosAppBundles({ appPaths: [dir], env: {} }), /not a \.app directory/);
  });
});

void test('applyAppIcon dry-run and mocked darwin execution respect opt-in --refresh-dock and theme reset', () => {
  withTempDir((dir) => {
    const appDir = join(dir, 'Prometheon.app');
    const iconFile = join(dir, 'custom.png');
    mkdirSync(appDir, { recursive: true });
    writeFileSync(iconFile, makeSyntheticPng(256, 256));

    const calls = [];
    const logs = [];
    const execStub = (cmd, args, opts) => {
      calls.push({ cmd, args, opts });
    };

    // Dry-run executes nothing.
    const dryRes = applyAppIcon({
      mode: 'icon',
      iconPath: iconFile,
      appPaths: [appDir],
      refreshDock: true,
      dryRun: true,
      platform: 'darwin',
      execFile: execStub,
      log: (line) => logs.push(line),
    });
    assert.equal(dryRes.dryRun, true);
    assert.equal(calls.length, 0);
    assert.ok(logs.some((line) => line.includes('[dry-run] darwin: set')));
    assert.ok(logs.some((line) => line.includes('killall Dock')));

    // Live apply without --refresh-dock calls only osascript (no killall Dock).
    applyAppIcon({
      mode: 'icon',
      iconPath: iconFile,
      appPaths: [appDir],
      refreshDock: false,
      dryRun: false,
      platform: 'darwin',
      execFile: execStub,
      log: () => {},
    });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].cmd, 'osascript');
    assert.deepEqual(calls[0].args.slice(-3), ['set', appDir, iconFile]);

    // Live reset with --refresh-dock calls osascript reset + killall Dock.
    calls.length = 0;
    applyAppIcon({
      mode: 'theme',
      themeId: 'base',
      themesDir: dir,
      appPaths: [appDir],
      refreshDock: true,
      dryRun: false,
      platform: 'darwin',
      execFile: execStub,
      log: () => {},
    });
    assert.equal(calls.length, 2);
    assert.equal(calls[0].cmd, 'osascript');
    assert.deepEqual(calls[0].args.slice(-2), ['reset', appDir]);
    assert.deepEqual(calls[1].cmd, 'killall');
    assert.deepEqual(calls[1].args, ['Dock']);
  });
});

void test('applyAppIcon win32 writes PNG-in-ICO, invokes powershell.exe strictly via env vars, and removes ICO on reset', () => {
  withTempDir((dir) => {
    const iconFile = join(dir, 'icon.png');
    const icnsFile = join(dir, 'icon.icns');
    const pngBytes = makeSyntheticPng(256, 256);
    writeFileSync(iconFile, pngBytes);
    writeFileSync(icnsFile, makeSyntheticIcns());

    const localAppData = join(dir, 'LocalAppData');
    const calls = [];
    const execStub = (cmd, args, opts) => {
      calls.push({ cmd, args, opts });
    };

    // Pure helper verification (injection safety & PowerShell single-quoted MemberDefinition syntax).
    const evilIcoPath = `C:\\Users\\a'; Remove-Item -Recurse\\Prometheon\\theme-app-icon.ico`;
    const psPlan = buildWindowsPowershellInvocation('set', evilIcoPath, { PATH: 'C:\\Windows' });
    assert.equal(psPlan.command, 'powershell.exe');
    assert.ok(psPlan.args.includes(WINDOWS_SHORTCUT_PS));
    assert.ok(!WINDOWS_SHORTCUT_PS.includes(evilIcoPath));
    assert.equal(WINDOWS_SHORTCUT_PS.includes('\\"'), false);
    assert.ok(
      WINDOWS_SHORTCUT_PS.includes(
        `-MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(uint wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);'`,
      ),
    );
    assert.equal(psPlan.env.PROMETHEON_ICON_MODE, 'set');
    assert.equal(psPlan.env.PROMETHEON_ICON_ICO_PATH, evilIcoPath);
    assert.ok(WINDOWS_SHORTCUT_PS.includes('SHChangeNotify(0x08000000'));

    assert.equal(
      resolveWindowsIcoPath({ LOCALAPPDATA: 'C:\\Users\\Dev\\AppData\\Local' }),
      'C:\\Users\\Dev\\AppData\\Local\\Prometheon\\theme-app-icon.ico',
    );

    // Rejects ICNS on win32.
    assert.throws(
      () =>
        applyAppIcon({
          mode: 'icon',
          iconPath: icnsFile,
          platform: 'win32',
          env: { LOCALAPPDATA: localAppData },
          execFile: execStub,
          log: () => {},
        }),
      /requires a PNG icon/,
    );

    // Set writes ICO file + invokes powershell.exe with env vars.
    const setRes = applyAppIcon({
      mode: 'icon',
      iconPath: iconFile,
      platform: 'win32',
      env: { LOCALAPPDATA: localAppData },
      execFile: execStub,
      log: () => {},
    });
    const writtenIcoPath = setRes.targets[0];
    assert.ok(existsSync(writtenIcoPath));
    const writtenBytes = readFileSync(writtenIcoPath);
    assert.equal(writtenBytes.byteLength, 22 + pngBytes.byteLength);
    assert.equal(writtenBytes.readUInt16LE(2), 1);
    assert.deepEqual(writtenBytes.subarray(22), pngBytes);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].cmd, 'powershell.exe');
    assert.equal(calls[0].opts.env.PROMETHEON_ICON_MODE, 'set');
    assert.equal(calls[0].opts.env.PROMETHEON_ICON_ICO_PATH, writtenIcoPath);

    // Reset removes ICO file + invokes powershell.exe in reset mode.
    calls.length = 0;
    applyAppIcon({
      mode: 'reset',
      platform: 'win32',
      env: { LOCALAPPDATA: localAppData },
      execFile: execStub,
      log: () => {},
    });
    assert.equal(existsSync(writtenIcoPath), false);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].opts.env.PROMETHEON_ICON_MODE, 'reset');
  });
});

void test('applyAppIcon linux copies/removes hicolor icon, touches prometheon.desktop, and tolerates missing gtk-update-icon-cache', () => {
  withTempDir((dir) => {
    const xdgDataHome = join(dir, 'xdg-data');
    const appsDir = join(xdgDataHome, 'applications');
    const desktopPath = join(appsDir, 'prometheon.desktop');
    const iconFile = join(dir, 'theme.png');
    const pngBytes = makeSyntheticPng(256, 256);
    mkdirSync(appsDir, { recursive: true });
    writeFileSync(desktopPath, '[Desktop Entry]\nName=Prometheon\nIcon=dev.prometheon.flow\n');
    const oldTime = new Date(Date.now() - 60_000);
    utimesSync(desktopPath, oldTime, oldTime);
    writeFileSync(iconFile, pngBytes);

    const linuxPaths = resolveLinuxPaths({ XDG_DATA_HOME: xdgDataHome }, dir);
    assert.equal(linuxPaths.iconDest, `${xdgDataHome}/icons/hicolor/256x256/apps/${LINUX_ICON_BASENAME}`);

    const calls = [];
    const execMissingCache = (cmd, args) => {
      calls.push({ cmd, args });
      const err = new Error('spawn ENOENT');
      err.code = 'ENOENT';
      throw err;
    };

    // Set copies PNG, touches desktop entry, and tolerates missing gtk-update-icon-cache.
    applyAppIcon({
      mode: 'icon',
      iconPath: iconFile,
      platform: 'linux',
      env: { XDG_DATA_HOME: xdgDataHome },
      homeDir: dir,
      execFile: execMissingCache,
      log: () => {},
    });
    assert.equal(existsSync(linuxPaths.iconDest), true);
    assert.deepEqual(readFileSync(linuxPaths.iconDest), pngBytes);
    assert.ok(statSync(desktopPath).mtimeMs > oldTime.getTime());
    assert.equal(calls.length, 1);
    assert.equal(calls[0].cmd, 'gtk-update-icon-cache');
    assert.deepEqual(calls[0].args, ['-f', '-t', linuxPaths.hicolorDir]);

    // Reset removes the copied PNG and updates existing hicolor cache.
    calls.length = 0;
    applyAppIcon({
      mode: 'reset',
      platform: 'linux',
      env: { XDG_DATA_HOME: xdgDataHome },
      homeDir: dir,
      execFile: execMissingCache,
      log: () => {},
    });
    assert.equal(existsSync(linuxPaths.iconDest), false);
    assert.equal(calls.length, 1);

    // Reset on a clean Linux host without icons/hicolor skips gtk-update-icon-cache so non-zero exit never occurs.
    const cleanXdg = join(dir, 'clean-xdg');
    const failIfCalled = () => {
      throw new Error('gtk-update-icon-cache must not run when hicolor dir does not exist');
    };
    const cleanRes = applyAppIcon({
      mode: 'reset',
      platform: 'linux',
      env: { XDG_DATA_HOME: cleanXdg },
      homeDir: dir,
      execFile: failIfCalled,
      log: () => {},
    });
    assert.deepEqual(cleanRes.actions, []);
  });
});

void test('CLI subprocess exits 0 on --help and --dry-run, 2 on bad args, and 1 on missing theme', () => {
  const helpRes = spawnSync(process.execPath, [SCRIPT_PATH, '--help'], { encoding: 'utf8', timeout: 10_000 });
  assert.equal(helpRes.status, 0);
  assert.match(helpRes.stdout, /--icon/);
  assert.match(helpRes.stdout, /--theme/);
  assert.match(helpRes.stdout, /--reset/);

  const badRes = spawnSync(process.execPath, [SCRIPT_PATH], { encoding: 'utf8', timeout: 10_000 });
  assert.equal(badRes.status, 2);
  assert.match(badRes.stderr, /Specify one of/);

  withTempDir((dir) => {
    const missingThemeRes = spawnSync(
      process.execPath,
      [SCRIPT_PATH, '--theme', 'nonexistent', '--themes-dir', dir, '--dry-run'],
      { encoding: 'utf8', timeout: 10_000 },
    );
    assert.equal(missingThemeRes.status, 1);
    assert.match(missingThemeRes.stderr, /Theme folder not found/);

    // Dry-run via CLI subprocess with a real theme pack and fake .app directory.
    const themeDir = join(dir, 'themes', 'kiln');
    const appDir = join(dir, 'Prometheon.app');
    mkdirSync(join(themeDir, 'assets'), { recursive: true });
    mkdirSync(appDir, { recursive: true });
    writeFileSync(join(themeDir, 'assets', 'app-icon.png'), readFileSync(REPO_ICON_PNG));
    writeFileSync(
      join(themeDir, 'prometheon-theme.json'),
      JSON.stringify({
        id: 'kiln',
        app_icon: 'app-icon',
        assets: [{ id: 'app-icon', kind: 'image', file: 'assets/app-icon.png' }],
      }),
    );

    const dryCliRes = spawnSync(
      process.execPath,
      [SCRIPT_PATH, '--theme', 'kiln', '--themes-dir', join(dir, 'themes'), '--app', appDir, '--dry-run'],
      { encoding: 'utf8', timeout: 10_000 },
    );
    assert.equal(dryCliRes.status, 0, dryCliRes.stderr);
    assert.match(dryCliRes.stdout, /\[dry-run\]/);
  });
});

void test('macOS live NSWorkspace apply and reset works cleanly on an isolated temporary .app bundle', {
  skip: process.platform !== 'darwin',
}, () => {
  withTempDir((dir) => {
    const appDir = join(dir, 'IsolatedPrometheon.app');
    mkdirSync(appDir, { recursive: true });

    const setLogs = [];
    const setCode = main(['--icon', REPO_ICON_PNG, '--app', appDir], {
      log: (line) => setLogs.push(line),
      error: (line) => { throw new Error(line); },
    });
    assert.equal(setCode, 0);
    assert.equal(existsSync(join(appDir, 'Icon\r')), true);
    assert.ok(setLogs.some((line) => line.includes('applied')));

    const resetLogs = [];
    const resetCode = main(['--reset', '--app', appDir], {
      log: (line) => resetLogs.push(line),
      error: (line) => { throw new Error(line); },
    });
    assert.equal(resetCode, 0);
    assert.equal(existsSync(join(appDir, 'Icon\r')), false);
    assert.ok(resetLogs.some((line) => line.includes('reset icon')));
  });
});
