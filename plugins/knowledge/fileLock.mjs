import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export const DEFAULT_LOCK_TIMEOUT_MS = 10_000;
export const DEFAULT_STALE_LOCK_MS = 30_000;
export const DEFAULT_RETRY_MIN_MS = 5;
export const DEFAULT_RETRY_MAX_MS = 50;

const SLEEP_ARRAY = new Int32Array(new SharedArrayBuffer(4));
const sleepSync = (ms) => { if (ms > 0) Atomics.wait(SLEEP_ARRAY, 0, 0, Math.max(1, Math.trunc(ms))); };

function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try { process.kill(pid, 0); return true; } catch (err) { return err?.code === 'EPERM'; }
}

function readLockInfo(lockPath) {
  try {
    const stat = fs.statSync(lockPath);
    let [pid, token] = [null, null];
    try {
      const parsed = JSON.parse(fs.readFileSync(lockPath, 'utf8'));
      if (parsed && typeof parsed === 'object') {
        if (Number.isInteger(parsed.pid) && parsed.pid > 0) pid = parsed.pid;
        if (typeof parsed.token === 'string') token = parsed.token;
      }
    } catch { /* mid-write or corrupted; mtime check still applies */ }
    return { stat, pid, token };
  } catch (err) {
    if (err?.code === 'ENOENT') return null;
    throw err;
  }
}

const isStaleLock = (info, staleMs, nowMs) => Boolean(info) && (
  nowMs - info.stat.mtimeMs >= staleMs
  || (info.pid !== null && info.pid !== process.pid && !isPidAlive(info.pid))
);

function tryRecoverStaleLock(lockPath, staleMs) {
  const recoverPath = `${lockPath}.recover`;
  try {
    const fd = fs.openSync(recoverPath, 'wx', 0o600);
    try { fs.writeSync(fd, JSON.stringify({ pid: process.pid, created_at_ms: Date.now() })); } finally { fs.closeSync(fd); }
  } catch (err) {
    if (err?.code === 'EEXIST') {
      if (isStaleLock(readLockInfo(recoverPath), staleMs, Date.now())) { try { fs.unlinkSync(recoverPath); } catch { /* ignore */ } }
      return false;
    }
    throw err;
  }
  try {
    if (!isStaleLock(readLockInfo(lockPath), staleMs, Date.now())) return false;
    try { fs.unlinkSync(lockPath); } catch (err) { if (err?.code !== 'ENOENT') throw err; }
    return true;
  } finally {
    try { fs.unlinkSync(recoverPath); } catch { /* ignore */ }
  }
}

function releaseLock(lockPath, token) {
  try {
    const info = readLockInfo(lockPath);
    if (info && (info.token === null || info.token === token)) fs.unlinkSync(lockPath);
  } catch (err) {
    if (err?.code !== 'ENOENT') throw err;
  }
}

/** Acquire an exclusive lockfile via `fs.openSync(..., 'wx')` with bounded backoff and stale-lock recovery. */
export function withFileLock(lockPath, fn, options = {}) {
  const timeoutMs = options.timeoutMs ?? DEFAULT_LOCK_TIMEOUT_MS;
  const staleMs = options.staleMs ?? DEFAULT_STALE_LOCK_MS;
  const retryMinMs = options.retryMinMs ?? DEFAULT_RETRY_MIN_MS;
  const retryMaxMs = options.retryMaxMs ?? DEFAULT_RETRY_MAX_MS;

  fs.mkdirSync(path.dirname(lockPath), { recursive: true });
  const token = `${process.pid}-${crypto.randomBytes(6).toString('hex')}`;
  const deadline = Date.now() + timeoutMs;
  let attempt = 0;

  while (true) {
    try {
      const fd = fs.openSync(lockPath, 'wx', 0o600);
      try { fs.writeSync(fd, JSON.stringify({ pid: process.pid, created_at_ms: Date.now(), token })); }
      catch (writeErr) { try { fs.unlinkSync(lockPath); } catch { /* ignore */ } throw writeErr; }
      finally { fs.closeSync(fd); }
      break;
    } catch (err) {
      if (err?.code !== 'EEXIST') throw err;
      if (isStaleLock(readLockInfo(lockPath), staleMs, Date.now()) && tryRecoverStaleLock(lockPath, staleMs)) continue;
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        const timeoutErr = new Error(`Timed out after ${timeoutMs}ms waiting for lock "${lockPath}".`);
        timeoutErr.code = 'ELOCKTIMEOUT';
        throw timeoutErr;
      }
      const base = Math.min(retryMaxMs, retryMinMs * (2 ** Math.min(attempt, 6)));
      sleepSync(Math.min(remaining, base + Math.floor(Math.random() * Math.max(1, Math.floor(base / 2)))));
      attempt += 1;
    }
  }
  try { return fn(); } finally { releaseLock(lockPath, token); }
}
