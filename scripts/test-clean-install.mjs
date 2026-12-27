#!/usr/bin/env node
// Clean-home install check (INSTALL-05): packs a release archive (`flow-daemon` and `ui/` at its
// top level), installs it twice with scripts/install.sh or install.ps1 into an empty HOME, with
// Node, npm and pnpm taken off the PATH the installer and the daemon see, then checks `doctor
// --json`, `where`, /api/health, the SPA fallback, `stop`, and that uninstalling keeps the data.
// The daemon runs on a port the OS picks (`--port 0`) over its own temporary data folder; only
// what this script started is stopped, and its temporary folder is removed at the end.
//
//   node scripts/test-clean-install.mjs [--daemon <flow-daemon>] [--ui <dir>] [--archive <file>]
//   node scripts/test-clean-install.mjs --pack <out.tar.gz|out.zip> [--daemon <file>] [--ui <dir>]
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, relative, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const win = process.platform === 'win32';
const exe = win ? '.exe' : '';
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const at = args.indexOf(name);
  return at >= 0 && args[at + 1] !== undefined ? resolve(args[at + 1]) : fallback;
};
const daemonSrc = opt('--daemon', join(root, 'target', 'release', `flow-daemon${exe}`));
const uiSrc = opt('--ui', join(root, 'packages', 'canvas', 'dist'));
const systemTar = win ? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe') : 'tar';

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures += 1;
};
const die = (why) => {
  console.error(`test-clean-install: ${why}`);
  process.exit(1);
};

/** The release archive: the daemon and the built UI side by side at the top level. */
function pack(out, stageRoot) {
  if (!existsSync(daemonSrc)) die(`no daemon at ${daemonSrc} (cargo build --release -p flow-daemon)`);
  if (!existsSync(join(uiSrc, 'index.html'))) die(`no ${join(uiSrc, 'index.html')} (pnpm run build)`);
  const stage = join(stageRoot, 'release');
  mkdirSync(stage, { recursive: true });
  cpSync(daemonSrc, join(stage, `flow-daemon${exe}`));
  cpSync(uiSrc, join(stage, 'ui'), { recursive: true });
  const made = spawnSync(systemTar, [win ? '-a' : '-z', '-cf', out, '-C', stage, `flow-daemon${exe}`, 'ui'], { stdio: 'inherit' });
  if (made.status !== 0) die(`tar could not write ${out}`);
  return out;
}

if (args.includes('--pack')) {
  const out = opt('--pack', '');
  const scratch = mkdtempSync(join(tmpdir(), 'prometheon-pack-'));
  try { pack(out, scratch); } finally { rmSync(scratch, { recursive: true, force: true }); }
  console.log(`wrote ${out}`);
  process.exit(0);
}

const tmp = mkdtempSync(join(tmpdir(), 'prometheon-clean-install-'));
const home = join(tmp, 'home');
const data = join(tmp, 'data');
const prefix = join(tmp, 'prefix');
mkdirSync(home);
const archive = opt('--archive', '') || pack(join(tmp, win ? 'prometheon.zip' : 'prometheon.tar.gz'), tmp);

// The PATH without any folder that holds node, npm or pnpm: the install must not need them.
const runtimeNames = ['node', 'npm', 'pnpm'].flatMap((n) => (win ? [`${n}.exe`, `${n}.cmd`] : [n]));
const cleanPath = (process.env.PATH ?? '').split(delimiter)
  .filter((dir) => dir !== '' && !runtimeNames.some((name) => existsSync(join(dir, name))))
  .join(delimiter);
const env = {
  ...process.env, PATH: cleanPath, HOME: home, USERPROFILE: home, APPDATA: join(home, 'AppData', 'Roaming'),
  LOCALAPPDATA: join(home, 'AppData', 'Local'), XDG_DATA_HOME: join(home, '.local', 'share'),
  XDG_CONFIG_HOME: join(home, '.config'), FLOW_DATA_DIR: data, FLOW_DISABLE_OS_OPEN: '1', PROMETHEON_PREFIX: prefix,
};
const run = (cmd, argv, extra = {}) => spawnSync(cmd, argv, { env, encoding: 'utf8', timeout: 180_000, ...extra });

const appDir = join(prefix, 'lib', 'prometheon');
const launcher = join(prefix, 'bin', win ? 'prometheon.cmd' : 'prometheon');
const launch = (argv) => (win ? ['cmd.exe', ['/d', '/c', launcher, ...argv]] : [launcher, argv]);
const prometheon = (...argv) => run(...launch(argv));
const elevated = win && spawnSync('net', ['session'], { stdio: 'ignore' }).status === 0;

/** Runs the installer; on an elevated Windows runner as a basic user, since it refuses elevation. */
function installer(kind) {
  if (!win) {
    const flags = kind === 'install' ? ['--from-archive', archive] : ['--uninstall', '--yes'];
    return run('/bin/sh', [join(root, 'scripts', 'install.sh'), ...flags, '--prefix', prefix]);
  }
  const ps = ['powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', join(root, 'scripts', 'install.ps1'),
    ...(kind === 'install' ? ['-FromArchive', archive] : ['-Uninstall', '-Yes']), '-Prefix', prefix];
  if (!elevated) return run(ps[0], ps.slice(1));
  const out = join(tmp, `${kind}.out`);
  const code = join(tmp, `${kind}.code`);
  const wrapper = join(tmp, `${kind}.cmd`);
  rmSync(code, { force: true });
  writeFileSync(wrapper, `@echo off\r\nset "FLOW_DATA_DIR=${data}"\r\n${ps.map((p) => `"${p}"`).join(' ')} > "${out}" 2>&1\r\necho %ERRORLEVEL%> "${code}"\r\n`);
  run('runas', ['/trustlevel:0x20000', wrapper]);
  const until = Date.now() + 180_000;
  while (!existsSync(code) && Date.now() < until) spawnSync('ping', ['-n', '2', '127.0.0.1'], { stdio: 'ignore' });
  // No exit code file means the basic-user installer never ran: fail loudly, never pass by silence.
  if (!existsSync(code)) throw new Error(`the basic-user ${kind} never ran: runas left no exit code within 180 s`);
  const stdout = existsSync(out) ? readFileSync(out, 'utf8') : '';
  return { status: Number(readFileSync(code, 'utf8').trim()), stdout, stderr: '' };
}

const files = (dir) => (existsSync(dir)
  ? readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())
    .map((e) => relative(dir, join(e.parentPath, e.name))).sort()
  : []);
const sha = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const sleep = (ms) => new Promise((done) => { setTimeout(done, ms); });

let daemon = null;
try {
  const runtimes = win ? run('where.exe', ['node', 'npm', 'pnpm']) : run('/bin/sh', ['-c', 'command -v node npm pnpm']);
  check(runtimes.stdout.trim() === '', 'node, npm and pnpm are not on the PATH the install sees');
  if (elevated) {
    const refused = run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', join(root, 'scripts', 'install.ps1'), '-FromArchive', archive, '-Prefix', prefix]);
    check(refused.status !== 0 && !existsSync(appDir), 'install.ps1 refuses an elevated shell and changes nothing');
  }

  for (const round of ['first', 'second']) {
    const result = installer('install');
    check(result.status === 0, `${round} install exits 0${result.status === 0 ? '' : `: ${result.stdout}${result.stderr}`}`);
  }
  const daemonBin = join(appDir, `flow-daemon${exe}`);
  check(existsSync(launcher) && existsSync(daemonBin) && existsSync(join(appDir, 'ui', '.prometheon-ui')), 'launcher, binary and ui/ manifest are in place');
  const unpacked = join(tmp, 'unpacked');
  mkdirSync(unpacked);
  run(systemTar, ['-xf', archive, '-C', unpacked]);
  check(sha(daemonBin) === sha(join(unpacked, `flow-daemon${exe}`)), 'the reinstalled binary is the archive\'s');
  check(JSON.stringify(files(join(appDir, 'ui')).filter((f) => f !== '.prometheon-ui')) === JSON.stringify(files(join(unpacked, 'ui'))), 'the reinstalled ui/ is the archive\'s, nothing left over');

  const doctor = prometheon('doctor', '--json', '--port', '0');
  let report = null;
  try { report = JSON.parse(doctor.stdout); } catch { report = null; }
  check(doctor.status === 0 && report !== null && Array.isArray(report.checks) && report.overall !== 'error', `doctor --json exits 0 with a report (overall: ${report?.overall ?? 'none'})`);
  check(!existsSync(data), 'doctor created no data folder');

  const where = prometheon('where').stdout;
  check(where.includes(join('lib', 'prometheon', 'ui')) && where.includes(`data_dir: ${data}`), 'where names the installed ui/ and the data folder');

  const [cmd, argv] = launch(['start', '--port', '0', '--no-open']);
  daemon = spawn(cmd, argv, { env, stdio: 'ignore' });
  const ownerFile = join(data, '.writer.lock.owner');
  let origin = null;
  for (let i = 0; i < 240 && origin === null; i += 1) {
    await sleep(250);
    try { origin = JSON.parse(readFileSync(ownerFile, 'utf8')).origin ?? null; } catch { origin = null; }
  }
  check(origin !== null && !origin.endsWith(':8421'), `the daemon started on a port the OS chose (${origin ?? 'none'})`);
  if (origin !== null) {
    const health = await fetch(`${origin}/api/health`);
    check(health.status === 200 && (await health.json()).status === 'ok', 'GET /api/health answers ok');
    const index = await (await fetch(`${origin}/`)).text();
    const deep = await fetch(`${origin}/flows/some/deep/route`);
    check(deep.status === 200 && (await deep.text()) === index && /<html/i.test(index), 'an unknown page path falls back to index.html');
    check((await fetch(`${origin}/api/no-such-endpoint`)).status === 404, 'an unknown /api path is a 404, not the SPA');
  }

  const stopped = prometheon('stop');
  check(stopped.status === 0, 'prometheon stop exits 0');
  const exited = await Promise.race([new Promise((done) => { daemon.once('exit', () => done(true)); }), sleep(30_000).then(() => false)]);
  check(exited || daemon.exitCode !== null, 'the daemon exited after stop');

  writeFileSync(join(data, 'my-notes.txt'), 'kept');
  const before = files(data);
  const removed = installer('uninstall');
  check(removed.status === 0 && !existsSync(launcher) && !existsSync(daemonBin) && !existsSync(join(appDir, 'ui')), 'uninstall removes the launcher, the binary and ui/');
  check(JSON.stringify(files(data)) === JSON.stringify(before), 'uninstall keeps every file of the data folder');
} finally {
  if (daemon !== null && daemon.exitCode === null) {
    if (win) spawnSync('taskkill', ['/pid', String(daemon.pid), '/t', '/f'], { stdio: 'ignore' });
    else daemon.kill('SIGTERM');
    await sleep(500);
  }
  rmSync(tmp, { recursive: true, force: true });
}
console.log(failures === 0 ? 'clean install: all checks passed' : `clean install: ${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
