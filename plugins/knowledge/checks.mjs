import fs from 'node:fs';
import path from 'node:path';
import { parseMarkdownNote, parseSettings, resolveNote, scanWorkspaceFiles } from './graphCore.mjs';
import { DEFAULT_GROUND_BUDGET_TOKENS, buildGroundPack } from './ground.mjs';
import { indexFilePath, loadIndex, refreshEntries, writeJsonAtomic } from './indexStore.mjs';
import { rankSearch } from './ranking.mjs';

export const CHECKS_SCHEMA_VERSION = 1;
export const CHECK_MODE = 'graph_keyword';
const MAX_RUN_HISTORY = 20;

const cmpStr = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const trimStr = (raw) => (typeof raw === 'string' && raw.trim().length > 0 ? raw.trim() : null);
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';
const sanitizeCheckId = (raw) => String(raw || '').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 80);
const unavailable = (message) => Object.assign(new Error(message), { unavailable: true });
const readJsonOrUndefined = (filePath) => {
  try {
    return JSON.parse(fs.readFileSync(filePath, 'utf8'));
  } catch (err) {
    if (err && typeof err === 'object' && err.code === 'ENOENT') return undefined;
    throw new Error(`Failed to read JSON file ${path.basename(filePath)}: ${err instanceof Error ? err.message : String(err)}`, { cause: err });
  }
};
const dedupeStrings = (items) => [...new Set(items.map(trimStr).filter(Boolean))];
const parseExpectedNotesArg = (raw) => (Array.isArray(raw) ? dedupeStrings(raw) : typeof raw === 'string' ? dedupeStrings(raw.split(/[\n,]+/)) : null);

export const CHECK_TOOLS = [
  {
    name: 'keep_as_check',
    description: "Save a run's Knowledge path as a model-free retrieval check (question, expected_notes, optional remark) in checks/checks.json.",
    inputSchema: {
      type: 'object',
      properties: {
        id: { type: 'string', description: 'Optional check identifier; auto-generated when omitted.' },
        run_id: { type: 'string', description: 'Optional run ID whose paths/<run_id>.json trace to turn into a check.' },
        question: { type: 'string', description: "Optional check question (defaults to the run's recorded query)." },
        expected_notes: { oneOf: [{ type: 'array', items: { type: 'string' } }, { type: 'string' }], description: 'Optional expected note paths or IDs (defaults to notes opened in the run).' },
        remark: { type: 'string', description: 'Optional note explaining why this check matters.' },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'run_checks',
    description: 'Run all saved knowledge checks with deterministic search and pinned context (no model, no CLI), save run history, and write PluginViewData tables checks/latest.json and checks/compare.json.',
    inputSchema: {
      type: 'object',
      properties: { budget_tokens: { type: 'integer', minimum: 1, description: 'Optional token budget for the pinned context pack.' } },
      additionalProperties: false,
    },
  },
];

function extractQuestionFromTrace(trace) {
  if (!trace || typeof trace !== 'object') return null;
  const fromQueries = Array.isArray(trace.queries) ? trace.queries.map((q) => trimStr(q?.query)).find(Boolean) : null;
  if (fromQueries) return fromQueries;
  const fromPinned = trimStr(trace.pinned_context?.query);
  if (fromPinned) return fromPinned;
  return Array.isArray(trace.pinned_contexts) ? [...trace.pinned_contexts].reverse().map((p) => trimStr(p?.query)).find(Boolean) ?? null : null;
}

function extractNotesFromTrace(trace) {
  if (!trace || typeof trace !== 'object') return [];
  const opened = Array.isArray(trace.steps) ? dedupeStrings(trace.steps.map((s) => s?.path || s?.note_id)) : [];
  if (opened.length) return opened;
  const pinned = trace.pinned_context ?? (Array.isArray(trace.pinned_contexts) ? trace.pinned_contexts[trace.pinned_contexts.length - 1] : null);
  return Array.isArray(pinned?.parts) ? dedupeStrings(pinned.parts.map((p) => p?.path || p?.note_id)) : [];
}

function nextCheckId(existing) {
  const used = new Set(existing.map((c) => c?.id).filter(Boolean));
  for (let n = 1; ; n += 1) {
    const candidate = `chk_${String(n).padStart(3, '0')}`;
    if (!used.has(candidate)) return candidate;
  }
}

function deriveNotes(entries) {
  const notes = Object.values(entries)
    .map((e) => { const { mentions: _m, ...note } = e.note; return { ...note, outgoing_links: [], backlinks: [] }; })
    .sort((a, b) => a.path.length - b.path.length || cmpStr(a.path, b.path));
  for (const src of notes) {
    const seen = new Set();
    for (const link of src.raw_links) {
      const dst = resolveNote(notes, link.target);
      if (!dst || dst.id === src.id || seen.has(dst.id)) continue;
      seen.add(dst.id);
      src.outgoing_links.push({ target_id: dst.id, target_title: dst.title, target_path: dst.path, ...(link.section ? { target_section: link.section } : {}), label: link.label, line: link.line });
      dst.backlinks.push({ source_id: src.id, source_title: src.title, source_path: src.path, label: link.label, line: link.line });
    }
    delete src.raw_links;
  }
  return notes.sort((a, b) => cmpStr(a.path, b.path));
}

/** Pure deterministic check evaluator: walks search + pinned pack with no model and no CLI. */
export function evaluateCheck(notes, check, { noteLimit = 15, packBudgetTokens = DEFAULT_GROUND_BUDGET_TOKENS, settings = {} } = {}) {
  const searchHits = rankSearch(notes, check.question, Math.min(8, noteLimit));
  const pack = buildGroundPack(notes, check.question, packBudgetTokens);
  const retrievedIds = new Set();
  const addNote = (id) => { if (id && !retrievedIds.has(id) && retrievedIds.size < noteLimit) retrievedIds.add(id); };
  for (const part of pack.parts) addNote(part.note_id);
  for (const hit of searchHits) addNote(hit.id);

  const expected = Array.isArray(check.expected_notes) ? check.expected_notes : [];
  const missingNotes = expected.filter((exp) => {
    const resolved = resolveNote(notes, exp);
    return !resolved || !retrievedIds.has(resolved.id);
  });

  return {
    id: check.id,
    question: check.question,
    ...(check.remark ? { remark: check.remark } : {}),
    expected_notes: expected,
    found: expected.length > 0 && missingNotes.length === 0,
    missing_notes: missingNotes,
    notes_used: retrievedIds.size,
    tokens_used: pack.empty ? 0 : pack.tokens_used,
    path_length: (searchHits.length > 0 ? 1 : 0) + pack.parts.length,
    mode: CHECK_MODE,
    settings,
  };
}

/** Pure comparison between the previous check run (if any) and the latest check run. */
export function compareCheckRuns(prevRun, latestRun) {
  const latestResults = Array.isArray(latestRun?.results) ? latestRun.results : [];
  const prevResults = Array.isArray(prevRun?.results) ? prevRun.results : [];
  const summary = { regressions: 0, improvements: 0, unchanged: 0, added: 0, removed: 0, baseline: 0 };

  if (!prevRun) {
    const entries = latestResults.map((curr) => {
      summary.baseline += 1;
      return { id: curr.id, question: curr.question, previous_found: null, latest_found: curr.found, status: 'baseline', notes_delta: null, tokens_delta: null, path_delta: null };
    });
    return { has_previous: false, previous_run_id: null, latest_run_id: latestRun?.run_id ?? null, entries, summary };
  }

  const prevById = new Map(prevResults.map((r) => [r.id, r]));
  const currById = new Map(latestResults.map((r) => [r.id, r]));
  const orderedIds = [...latestResults.map((r) => r.id), ...prevResults.map((r) => r.id).filter((id) => !currById.has(id)).sort(cmpStr)];

  const entries = orderedIds.map((id) => {
    const [prev, curr] = [prevById.get(id) ?? null, currById.get(id) ?? null];
    const status = !prev && curr ? 'added' : prev && !curr ? 'removed' : prev.found && !curr.found ? 'regression' : !prev.found && curr.found ? 'improvement' : 'unchanged';
    summary[status === 'regression' ? 'regressions' : status === 'improvement' ? 'improvements' : status] += 1;
    return {
      id, question: curr?.question ?? prev?.question ?? '',
      previous_found: prev ? prev.found : null, latest_found: curr ? curr.found : null, status,
      notes_delta: prev && curr ? curr.notes_used - prev.notes_used : null,
      tokens_delta: prev && curr ? curr.tokens_used - prev.tokens_used : null,
      path_delta: prev && curr ? curr.path_length - prev.path_length : null,
    };
  });
  return { has_previous: true, previous_run_id: prevRun.run_id ?? null, latest_run_id: latestRun?.run_id ?? null, entries, summary };
}

const formatDelta = (n) => (n == null ? '—' : n > 0 ? `+${n}` : String(n));
const formatSettings = (s) => `limit=${s?.note_limit ?? 15}, budget=${s?.ground_budget_tokens ?? DEFAULT_GROUND_BUDGET_TOKENS}, dir=${s?.notes_subdir ?? '.'}`;

export function buildLatestChecksTable(runRecord) {
  const results = Array.isArray(runRecord?.results) ? runRecord.results : [];
  return {
    kind: 'table',
    columns: ['Check', 'Question', 'Found', 'Missing notes', 'Notes used', 'Tokens used', 'Path length', 'Mode', 'Settings'],
    rows: results.map((r) => [
      r.id, r.question, r.found ? 'Yes' : 'No', r.missing_notes.length ? r.missing_notes.join(', ') : '—',
      r.notes_used, r.tokens_used, r.path_length, r.mode, formatSettings(r.settings),
    ]),
  };
}

export function buildCompareChecksTable(comparison) {
  const entries = Array.isArray(comparison?.entries) ? comparison.entries : [];
  return {
    kind: 'table',
    columns: ['Check', 'Question', 'Previous', 'Latest', 'Change', 'Notes delta', 'Tokens delta', 'Path delta'],
    rows: entries.map((e) => [
      e.id, e.question, e.previous_found === null ? '—' : e.previous_found ? 'Found' : 'Missing',
      e.latest_found === null ? '—' : e.latest_found ? 'Found' : 'Missing', e.status,
      formatDelta(e.notes_delta), formatDelta(e.tokens_delta), formatDelta(e.path_delta),
    ]),
  };
}

function resolveDataDir(workspaceRoot, pluginDataDir) {
  if (pluginDataDir) return path.resolve(pluginDataDir);
  if (!workspaceRoot) throw new Error('PROMETHEON_PLUGIN_DATA_DIR or PROMETHEON_WORKSPACE_ROOT is required.');
  return path.join(fs.realpathSync(workspaceRoot), '.prometheon', 'plugins', 'knowledge');
}

/** Builds a check from a run's paths/<run_id>.json (or explicit args) and saves it to checks/checks.json. */
export function keepAsCheck({ workspaceRoot, pluginDataDir, runId = 'default', args = {} } = {}) {
  const dataDir = resolveDataDir(workspaceRoot, pluginDataDir);
  let trace;
  try {
    trace = readJsonOrUndefined(path.join(dataDir, 'paths', `${sanitizeRunId(args.run_id || runId || 'default')}.json`)) ?? null;
  } catch (err) {
    return { ok: false, error: 'corrupt_trace', message: err instanceof Error ? err.message : 'Trace file could not be read.' };
  }
  const question = trimStr(args.question) ?? extractQuestionFromTrace(trace);
  if (!question) return { ok: false, error: 'missing_question', message: 'A check needs a question (pass question or keep from a run with a recorded query).' };
  const explicitNotes = parseExpectedNotesArg(args.expected_notes);
  const expectedNotes = explicitNotes !== null ? explicitNotes : extractNotesFromTrace(trace);
  if (!expectedNotes.length) return { ok: false, error: 'missing_expected_notes', message: 'A check needs at least one expected note (pass expected_notes or keep from a run that opened notes).' };

  const checksFile = path.join(dataDir, 'checks', 'checks.json');
  let checksDisk;
  try {
    checksDisk = readJsonOrUndefined(checksFile);
  } catch (err) {
    return { ok: false, error: 'corrupt_checks', message: err instanceof Error ? err.message : 'Saved checks file is corrupt.' };
  }
  if (checksDisk !== undefined && !Array.isArray(checksDisk?.checks)) {
    return { ok: false, error: 'corrupt_checks', message: 'Saved checks file has an invalid shape (expected a checks array).' };
  }
  const existing = checksDisk?.checks ?? [];
  const id = (args.id !== undefined ? sanitizeCheckId(args.id) : '') || nextCheckId(existing);
  const remark = trimStr(args.remark);
  const check = { id, question, expected_notes: expectedNotes, ...(remark ? { remark } : {}), created_at_utc_ms: Date.now() };
  const idx = existing.findIndex((c) => c?.id === id);
  const nextChecks = idx >= 0 ? existing.map((c, i) => (i === idx ? check : c)) : [...existing, check];
  writeJsonAtomic(checksFile, { schema_version: CHECKS_SCHEMA_VERSION, checks: nextChecks });
  return { ok: true, check, checks_count: nextChecks.length, checks_file: 'checks/checks.json' };
}

/** Runs all checks in checks/checks.json deterministically and writes runs.json, latest.json, compare.json. */
export function runChecks({ workspaceRoot, pluginDataDir, settings = {}, args = {} } = {}) {
  if (!workspaceRoot) throw new Error('PROMETHEON_WORKSPACE_ROOT is required.');
  let workspaceRootReal;
  try { workspaceRootReal = fs.realpathSync(workspaceRoot); } catch { throw unavailable('The workspace folder is missing or unreadable.'); }
  const dataDir = resolveDataDir(workspaceRootReal, pluginDataDir);
  const { noteLimit, tokenBudget, notesSubdir, ...limits } = parseSettings(settings);
  const reqBudget = Number(args.budget_tokens);
  const packBudgetTokens = Number.isFinite(reqBudget) && reqBudget >= 1 ? Math.trunc(reqBudget) : Math.min(tokenBudget, DEFAULT_GROUND_BUDGET_TOKENS);

  let scan;
  try { scan = scanWorkspaceFiles(workspaceRootReal, notesSubdir, { ...limits, pluginDataDir: dataDir }); } catch (err) { throw unavailable(err.message); }
  const diskIndex = loadIndex(indexFilePath(dataDir, workspaceRootReal), workspaceRootReal);
  const { entries } = refreshEntries(scan.files, diskIndex?.entries ?? {}, parseMarkdownNote);
  const notes = deriveNotes(entries);

  const runSettings = {
    note_limit: noteLimit, token_budget: tokenBudget, ground_budget_tokens: packBudgetTokens,
    notes_subdir: scan.normalizedSubdir, ignore_globs: limits.ignoreGlobs, max_files: limits.maxFiles, max_file_kb: Math.trunc(limits.maxFileBytes / 1024),
  };
  const checksDir = path.join(dataDir, 'checks');
  let checksDisk;
  let runsDisk;
  try {
    checksDisk = readJsonOrUndefined(path.join(checksDir, 'checks.json'));
    runsDisk = readJsonOrUndefined(path.join(checksDir, 'runs.json'));
  } catch (err) {
    return { ok: false, error: 'corrupt_checks_data', message: err instanceof Error ? err.message : 'Checks storage is corrupt.' };
  }
  if (checksDisk !== undefined && !Array.isArray(checksDisk?.checks)) {
    return { ok: false, error: 'corrupt_checks', message: 'Saved checks file has an invalid shape (expected a checks array).' };
  }
  if (runsDisk !== undefined && !Array.isArray(runsDisk?.runs)) {
    return { ok: false, error: 'corrupt_runs', message: 'Checks run history file has an invalid shape (expected a runs array).' };
  }
  const checks = checksDisk?.checks ?? [];
  const results = checks.map((c) => evaluateCheck(notes, c, { noteLimit, packBudgetTokens, settings: runSettings }));
  const passed = results.filter((r) => r.found).length;

  const runsFile = path.join(checksDir, 'runs.json');
  const prevRuns = runsDisk?.runs ?? [];
  const prevRun = prevRuns.length > 0 ? prevRuns[prevRuns.length - 1] : null;
  const runSeq = Number.isInteger(runsDisk?.last_seq) ? runsDisk.last_seq + 1 : prevRuns.length + 1;
  const runRecord = {
    run_id: `run_${String(runSeq).padStart(4, '0')}`, ran_at_utc_ms: Date.now(), mode: CHECK_MODE,
    settings: runSettings, summary: { total: results.length, passed, failed: results.length - passed }, results,
  };
  const comparison = compareCheckRuns(prevRun, runRecord);

  writeJsonAtomic(runsFile, { schema_version: CHECKS_SCHEMA_VERSION, last_seq: runSeq, runs: [...prevRuns, runRecord].slice(-MAX_RUN_HISTORY) });
  writeJsonAtomic(path.join(checksDir, 'latest.json'), buildLatestChecksTable(runRecord));
  writeJsonAtomic(path.join(checksDir, 'compare.json'), buildCompareChecksTable(comparison));

  return {
    ok: true, run_id: runRecord.run_id, mode: CHECK_MODE, settings: runSettings, summary: runRecord.summary, results, comparison,
    files: { runs: 'checks/runs.json', latest: 'checks/latest.json', compare: 'checks/compare.json' },
    ...(scan.limitsHit.length ? { limits_hit: scan.limitsHit } : {}),
  };
}
