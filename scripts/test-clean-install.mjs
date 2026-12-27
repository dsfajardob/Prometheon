#!/usr/bin/env node
// Clean-home install check (INSTALL-05): packs a release archive (`flow-daemon` and `ui/` at its
// top level), installs it twice with scripts/install.sh or install.ps1 into an empty HOME, then
// checks `doctor --json`, `where`, /api/health, the SPA fallback, `stop`, and that uninstalling
// keeps the data.
//
// The children never see the caller's PATH. They get one built from nothing: a temporary `tools/`
// folder of links to the system programs the installer needs (on Windows the system folders and
// Git's own folder), plus a `fake-cli/` folder whose only CLI is a fake `claude` running
// tests/fixtures/fake-cli-provider.mjs. No real agent CLI can start, and Node, npm and pnpm are
// not on that PATH. With no CLI at all, `doctor` must report the error a new computer gets.
//
// The daemon runs on a port the OS picks (`--port 0`) over its own temporary data folder; only
// what this script started is stopped, and its temporary folder is removed on every way out
// (a failed check, a thrown error, a pack failure, SIGINT, SIGTERM or SIGHUP).
//
//   node scripts/test-clean-install.mjs [--daemon <flow-daemon>] [--ui <dir>] [--archive <file>]
//   node scripts/test-clean-install.mjs --pack <out.tar.gz|out.zip> [--daemon <file>] [--ui <dir>]
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join, relative, resolve } from 'node:path';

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
const systemRoot = process.env.SystemRoot ?? 'C:\\Windows';
const systemDirs = win
  ? [join(systemRoot, 'System32'), systemRoot, join(systemRoot, 'System32', 'Wbem'), join(systemRoot, 'System32', 'WindowsPowerShell', 'v1.0')]
  : ['/usr/bin', '/bin', '/usr/sbin', '/sbin'];
const systemTar = systemDirs.map((d) => join(d, win ? 'tar.exe' : 'tar')).find((p) => existsSync(p)) ?? 'tar';

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures += 1;
};

// Clean-up on every way out. `exit` handlers run synchronously, so this one is too.
const scratch = [];
let daemon = null;
const pause = (ms) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); };
function stopDaemon() {
  if (daemon === null || daemon.exitCode !== null || daemon.signalCode !== null) return;
  if (win) spawnSync('taskkill', ['/pid', String(daemon.pid), '/t', '/f'], { stdio: 'ignore' });
  else daemon.kill('SIGTERM');
  pause(500);
}
function cleanup() {
  stopDaemon();
  while (scratch.length > 0) {
    const dir = scratch.pop();
    try { rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); } catch (err) {
      console.error(`test-clean-install: could not remove ${dir}: ${err.message}`);
    }
  }
}
process.on('exit', cleanup);
for (const [signal, code] of [['SIGINT', 130], ['SIGTERM', 143], ['SIGHUP', 129]]) {
  process.on(signal, () => {
    console.error(`test-clean-install: ${signal}, cleaning up`);
    process.exit(code);
  });
}
const die = (why) => {
  console.error(`test-clean-install: ${why}`);
  process.exit(1);
};
const scratchDir = (prefix) => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), prefix)));
  scratch.push(dir);
  return dir;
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
  pack(out, scratchDir('prometheon-pack-'));
  console.log(`wrote ${out}`);
  process.exit(0);
}

const tmp = scratchDir('prometheon-clean-install-');
const home = join(tmp, 'home');
const data = join(tmp, 'data');
const prefix = join(tmp, 'prefix');
mkdirSync(home);

// --- The PATH the children see, built from nothing -------------------------------------------
const userPath = (process.env.PATH ?? process.env.Path ?? '').split(delimiter).filter((d) => d !== '');
const toolsDir = join(tmp, 'tools');
const fakeCliDir = join(tmp, 'fake-cli');
mkdirSync(toolsDir);
mkdirSync(fakeCliDir);
// Git for Windows cannot be linked (its launcher finds its files next to itself), so on Windows its
// own folder is the one folder outside the system ones; it must hold git and nothing an agent runs.
let gitDir = null;
if (win) {
  const found = spawnSync('where.exe', ['git'], { encoding: 'utf8' }).stdout.split(/\r?\n/).find((l) => l.trim() !== '');
  if (found === undefined) die('git is not installed');
  gitDir = dirname(found.trim());
} else {
  const required = ['sh', 'tar', 'git', 'mktemp', 'cp', 'mv', 'rm', 'mkdir', 'chmod', 'uname', 'id', 'dirname', 'cat'];
  const optional = ['gzip', 'xattr', 'kill', 'ps', 'df', 'sleep', 'env'];
  for (const tool of [...required, ...optional]) {
    const from = systemDirs.map((d) => join(d, tool)).find((p) => existsSync(p));
    if (from === undefined) {
      if (required.includes(tool)) die(`no ${tool} in ${systemDirs.join(', ')}`);
      continue;
    }
    symlinkSync(from, join(toolsDir, tool));
  }
}
const fixture = join(root, 'tests', 'fixtures', 'fake-cli-provider.mjs');
if (win) {
  writeFileSync(join(fakeCliDir, 'claude.cmd'), `@"${process.execPath}" "${fixture}" --provider claude %*\r\n`);
} else {
  writeFileSync(join(fakeCliDir, 'claude'), `#!/bin/sh\nexec '${process.execPath}' '${fixture}' --provider claude "$@"\n`);
  chmodSync(join(fakeCliDir, 'claude'), 0o755);
}
const basePath = win ? [...systemDirs, gitDir] : [toolsDir];
const childPath = [...basePath, fakeCliDir];

const baseEnv = Object.fromEntries(Object.entries(process.env).filter(([key]) => key.toUpperCase() !== 'PATH'));
const envWith = (path) => ({
  ...baseEnv, PATH: path.join(delimiter), HOME: home, USERPROFILE: home, APPDATA: join(home, 'AppData', 'Roaming'),
  LOCALAPPDATA: join(home, 'AppData', 'Local'), XDG_DATA_HOME: join(home, '.local', 'share'),
  XDG_CONFIG_HOME: join(home, '.config'), FLOW_DATA_DIR: data, FLOW_DISABLE_OS_OPEN: '1', PROMETHEON_PREFIX: prefix,
});
const env = envWith(childPath);
const run = (cmd, argv, extra = {}) => spawnSync(cmd, argv, { env, encoding: 'utf8', timeout: 180_000, ...extra });

const appDir = join(prefix, 'lib', 'prometheon');
const launcher = join(prefix, 'bin', win ? 'prometheon.cmd' : 'prometheon');
const launch = (argv) => (win ? ['cmd.exe', ['/d', '/c', launcher, ...argv]] : [launcher, argv]);
const prometheon = (...argv) => run(...launch(argv));
// The role check install.ps1 uses; `net session` also fails when the Server service is stopped.
const elevated = win && spawnSync('powershell.exe', ['-NoProfile', '-Command',
  '([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)'],
{ encoding: 'utf8' }).stdout.trim() === 'True';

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
  const started = run('runas', ['/trustlevel:0x20000', wrapper]);
  const said = () => `runas status ${started.status ?? started.error?.message ?? 'none'}, stdout: ${(started.stdout ?? '').trim() || '(empty)'}, stderr: ${(started.stderr ?? '').trim() || '(empty)'}, ${out}: ${existsSync(out) ? readFileSync(out, 'utf8').trim() || '(empty)' : '(absent)'}`;
  // runas could not start the wrapper: say why now instead of waiting for a file that never comes.
  if (started.error !== undefined || started.status !== 0) throw new Error(`the basic-user ${kind} did not start: ${said()}`);
  const until = Date.now() + 180_000;
  while (!existsSync(code) && Date.now() < until) spawnSync('ping', ['-n', '2', '127.0.0.1'], { stdio: 'ignore' });
  // No exit code file means the basic-user installer never ran: fail loudly, never pass by silence.
  if (!existsSync(code)) throw new Error(`the basic-user ${kind} never ran: no exit code within 180 s; ${said()}`);
  const stdout = existsSync(out) ? readFileSync(out, 'utf8') : '';
  return { status: Number(readFileSync(code, 'utf8').trim()), stdout, stderr: '' };
}

const files = (dir) => (existsSync(dir)
  ? readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())
    .map((e) => relative(dir, join(e.parentPath, e.name))).sort()
  : []);
const sha = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const sleep = (ms) => new Promise((done) => { setTimeout(done, ms); });
const get = (url) => fetch(url, { signal: AbortSignal.timeout(10_000) });
const doctorReport = (path) => {
  const out = run(...launch(['doctor', '--json', '--port', '0']), { env: envWith(path) });
  let report = null;
  try { report = JSON.parse(out.stdout); } catch { report = null; }
  return { status: out.status, report, checks: Array.isArray(report?.checks) ? report.checks : [] };
};

let archive = '';
try {
  archive = opt('--archive', '') || pack(join(tmp, win ? 'prometheon.zip' : 'prometheon.tar.gz'), tmp);

  // B1: the children's PATH holds no folder of the caller's own (~/.local/bin and the like), no
  // real agent CLI and no Node, npm or pnpm.
  const userOnly = new Set(userPath.filter((d) => !systemDirs.includes(d) && d !== gitDir));
  const allowed = (d) => d === toolsDir || d === fakeCliDir || systemDirs.includes(d) || (gitDir !== null && d === gitDir);
  const strays = childPath.filter((d) => userOnly.has(d) || !allowed(d));
  check(strays.length === 0, `the PATH the install sees holds none of the caller's own folders${strays.length === 0 ? '' : `: ${strays.join(', ')}`}`);
  const linkedOutside = readdirSync(toolsDir).filter((t) => !systemDirs.includes(dirname(readlinkSync(join(toolsDir, t)))));
  check(linkedOutside.length === 0, `every program on that PATH comes from a system folder${linkedOutside.length === 0 ? '' : `: ${linkedOutside.join(', ')}`}`);
  const cliNames = ['claude', 'codex', 'agy', 'pi', 'opencode', 'hermes', 'node', 'npm', 'pnpm'];
  const cliOnPath = basePath.flatMap((d) => cliNames.flatMap((n) => (win ? [`${n}.exe`, `${n}.cmd`, `${n}.bat`] : [n]))
    .filter((n) => existsSync(join(d, n))).map((n) => join(d, n)));
  check(cliOnPath.length === 0, `no real agent CLI, node, npm or pnpm on that PATH${cliOnPath.length === 0 ? '' : `: ${cliOnPath.join(', ')}`}`);

  const runtimes = win ? run('where.exe', ['node', 'npm', 'pnpm']) : run('/bin/sh', ['-c', 'command -v node npm pnpm']);
  check(runtimes.stdout.trim() === '', 'node, npm and pnpm are not on the PATH the install sees');
  if (elevated) {
    const refused = run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', join(root, 'scripts', 'install.ps1'), '-FromArchive', archive, '-Prefix', prefix]);
    check(refused.status !== 0 && !existsSync(appDir), 'install.ps1 refuses an elevated shell and changes nothing');
  }

  const stale = join(appDir, 'ui', 'stale.js');
  for (const round of ['first', 'second']) {
    const result = installer('install');
    check(result.status === 0, `${round} install exits 0${result.status === 0 ? '' : `: ${result.stdout}${result.stderr}`}`);
    // A file the archive does not hold, so the second install has something to clear.
    if (round === 'first' && existsSync(join(appDir, 'ui'))) writeFileSync(stale, 'left over from an older release');
  }
  const daemonBin = join(appDir, `flow-daemon${exe}`);
  check(existsSync(launcher) && existsSync(daemonBin) && existsSync(join(appDir, 'ui', '.prometheon-ui')), 'launcher, binary and ui/ manifest are in place');
  const unpacked = join(tmp, 'unpacked');
  mkdirSync(unpacked);
  run(systemTar, ['-xf', archive, '-C', unpacked]);
  check(sha(daemonBin) === sha(join(unpacked, `flow-daemon${exe}`)), 'the reinstalled binary is the archive\'s');
  check(!existsSync(stale) && JSON.stringify(files(join(appDir, 'ui')).filter((f) => f !== '.prometheon-ui')) === JSON.stringify(files(join(unpacked, 'ui'))),
    'the reinstalled ui/ is the archive\'s, and a file left from the first install is gone');

  // A new computer: no CLI at all. doctor exits 1, and its only error is the missing-CLI item.
  const bare = doctorReport(basePath);
  const bareErrors = bare.checks.filter((c) => c.severity === 'error');
  check(bare.status === 1 && bare.report?.overall === 'error' && bareErrors.length === 1 && bareErrors[0].id === 'harness' && (bareErrors[0].subject ?? null) === null,
    `with no CLI, doctor exits 1 and its only error is the missing CLI (status ${bare.status}, errors: ${bareErrors.map((c) => c.summary).join(' | ') || 'none'})`);

  const doctor = doctorReport(childPath);
  const fakeClaude = doctor.checks.find((c) => c.id === 'harness' && c.subject === 'ClaudeCode');
  check(doctor.status === 0 && doctor.report !== null && doctor.report.overall !== 'error' && fakeClaude?.severity === 'ok',
    `with the fake claude, doctor --json exits 0 with a report (overall: ${doctor.report?.overall ?? 'none'}, claude: ${fakeClaude?.severity ?? 'absent'})`);
  check(!existsSync(data), 'doctor created no data folder');

  const where = prometheon('where').stdout.split(/\r?\n/);
  check(where.includes(`static_ui: ${join(appDir, 'ui')}`) && where.includes(`data_dir: ${data}`), 'where names the installed ui/ and the data folder');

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
    const health = await get(`${origin}/api/health`);
    check(health.status === 200 && (await health.json()).status === 'ok', 'GET /api/health answers ok');
    const index = await (await get(`${origin}/`)).text();
    const deep = await get(`${origin}/flows/some/deep/route`);
    check(deep.status === 200 && (await deep.text()) === index && /<html/i.test(index), 'an unknown page path falls back to index.html');
    check((await get(`${origin}/api/no-such-endpoint`)).status === 404, 'an unknown /api path is a 404, not the SPA');
  }

  const stopped = prometheon('stop');
  check(stopped.status === 0, 'prometheon stop exits 0');
  const exited = daemon.exitCode !== null
    || await Promise.race([new Promise((done) => { daemon.once('exit', () => done(true)); }), sleep(30_000).then(() => false)]);
  check(exited || daemon.exitCode !== null, 'the daemon exited after stop');

  const notes = join(data, 'my-notes.txt');
  writeFileSync(notes, 'kept');
  const before = files(data);
  const removed = installer('uninstall');
  check(removed.status === 0 && !existsSync(launcher) && !existsSync(daemonBin) && !existsSync(join(appDir, 'ui')), 'uninstall removes the launcher, the binary and ui/');
  check(JSON.stringify(files(data)) === JSON.stringify(before) && readFileSync(notes, 'utf8') === 'kept', 'uninstall keeps every file of the data folder, and their content');
} finally {
  if (daemon !== null && daemon.exitCode === null && daemon.signalCode === null) {
    if (win) spawnSync('taskkill', ['/pid', String(daemon.pid), '/t', '/f'], { stdio: 'ignore' });
    else daemon.kill('SIGTERM');
    await sleep(500);
  }
  cleanup();
}
console.log(failures === 0 ? 'clean install: all checks passed' : `clean install: ${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
