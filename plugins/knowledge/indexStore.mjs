import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export const INDEX_SCHEMA_VERSION = 2;

const sha256 = (data) => crypto.createHash('sha256').update(data).digest('hex');

/** One index file per workspace root, all inside the single plugin data folder. */
export const indexFilePath = (dataDir, workspaceRootReal) => path.join(dataDir, 'index', `${sha256(workspaceRootReal)}.json`);

/** Atomic and safe with several processes: write a private temp file, then rename over the target. */
export function writeJsonAtomic(filePath, data) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmpPath = `${filePath}.${process.pid}.${crypto.randomBytes(6).toString('hex')}.tmp`;
  try {
    fs.writeFileSync(tmpPath, JSON.stringify(data), 'utf8');
    fs.renameSync(tmpPath, filePath);
  } catch (err) {
    fs.rmSync(tmpPath, { force: true });
    throw err;
  }
}

/** The saved index of this workspace root, or null when absent, unreadable or from another version. */
export function loadIndex(filePath, workspaceRootReal) {
  try {
    const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    return disk?.schema_version === INDEX_SCHEMA_VERSION && disk.workspace_root === workspaceRootReal && disk.entries && typeof disk.entries === 'object' ? disk : null;
  } catch {
    return null;
  }
}

/**
 * Compare scanned files with the saved entries (size, modified time, content hash) and parse only
 * files whose hash changed. Entries of files that are no longer scanned are dropped.
 */
export function refreshEntries(files, prevEntries, parse) {
  const entries = {};
  let parsed = 0;
  for (const f of files) {
    const old = prevEntries[f.relPath];
    const comparable = old && old.is_document === f.isDocument;
    if (comparable && old.size === f.size && old.mtimeMs === f.mtimeMs) { entries[f.relPath] = old; continue; }
    let buf;
    try { buf = fs.readFileSync(f.realPath); } catch { continue; }
    const hash = sha256(buf);
    if (comparable && old.sha256 === hash) { entries[f.relPath] = { ...old, size: f.size, mtimeMs: f.mtimeMs }; continue; }
    entries[f.relPath] = { size: f.size, mtimeMs: f.mtimeMs, sha256: hash, is_document: f.isDocument, note: parse(f.relPath, buf.toString('utf8'), f.isDocument) };
    parsed += 1;
  }
  const removed = Object.keys(prevEntries).filter((k) => !(k in entries)).length;
  return { entries, parsed, removed };
}

export const signatureOf = (subdir, files, pointers) => {
  const hash = crypto.createHash('sha256').update(`v2\0${subdir}\n`);
  for (const f of files) hash.update(`${f.relPath}\0${f.size}\0${f.mtimeMs}\n`);
  for (const p of pointers) hash.update(`>${p.path}\0${p.size}\0${p.mtimeMs}\n`);
  return hash.digest('hex');
};
