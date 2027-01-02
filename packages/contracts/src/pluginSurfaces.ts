// ── Plugin surfaces ─────────────────────────────────────────────────────────────────────
// D-094: every plugin screen is a surface declared as data (`contributes.surfaces`) that the
// host draws. Nothing is loaded at run time and no plugin screen is compiled into the app:
// no iframe, no remote module, no script or dynamic import from a plugin folder or URL.

import type {
  AgentId,
  Blake3Hash,
  EffectivePlugin,
  NodeId,
  PluginActionAnswer,
  PluginActionCall,
  PluginActionScope,
  PluginBadge,
  PluginChartPoint,
  PluginChartScale,
  PluginChartSeries,
  PluginChartType,
  PluginConfirm,
  PluginFormField,
  PluginFormFieldKind,
  PluginFormOption,
  PluginGraphEdgeConfidence,
  PluginHostRefusal,
  PluginId,
  PluginKeyValue,
  PluginListEntry,
  PluginMatrixCell,
  PluginMatrixFilter,
  PluginMetric,
  PluginProposalId,
  PluginProposalStatus,
  PluginProposalView,
  PluginRunBatchEvent,
  PluginRunBatchId,
  PluginRunBatchView,
  PluginRunOutput,
  PluginSessionView,
  PluginSlot,
  PluginSurfaceDef,
  PluginTone,
  PluginToolResult,
  PluginTraceStep,
  PluginValueFormat,
  PluginViewData,
  PluginViewSection,
  SessionId,
  Value,
} from './bindings';

/** The place a surface is drawn in; each slot belongs to exactly one kind of place. */
export type PluginSurfaceScope =
  | { readonly kind: 'app' }
  | { readonly kind: 'project'; readonly workspace: string }
  | {
      readonly kind: 'session';
      readonly workspace: string;
      readonly sessionId: SessionId;
      readonly view: PluginSessionView;
      readonly turnId?: string | undefined;
      readonly runId?: string | undefined;
    }
  | { readonly kind: 'inspector'; readonly workspace: string; readonly nodeId: NodeId; readonly runId?: string | undefined }
  | { readonly kind: 'agent'; readonly workspace: string | null; readonly agentId: AgentId };

/** What a `runs` view asks the host about one plugin's run batches in this project. */
export interface PluginHostRunsApi {
  readonly listBatches: (query?: { readonly group?: string | null; readonly openOnly?: boolean }) => Promise<readonly PluginRunBatchView[]>;
  readonly getBatch: (batchId: PluginRunBatchId) => Promise<PluginRunBatchView>;
  readonly confirmBatch: (batchId: PluginRunBatchId, confirmedPreflightHash: Blake3Hash) => Promise<PluginRunBatchView>;
  readonly declineBatch: (batchId: PluginRunBatchId) => Promise<PluginRunBatchView>;
  readonly cancelBatch: (batchId: PluginRunBatchId) => Promise<PluginRunBatchView>;
  readonly getRunOutput?: ((batchId: PluginRunBatchId, key: string) => Promise<PluginRunOutput>) | undefined;
  readonly subscribeBatch?: ((batchId: PluginRunBatchId, onEvent: (event: PluginRunBatchEvent) => void) => () => void) | undefined;
}

/** What a `proposals` view asks the host about one plugin's proposals in this project. */
export interface PluginHostProposalsApi {
  readonly listProposals: (query?: { readonly group?: string | null; readonly status?: PluginProposalStatus | null }) => Promise<readonly PluginProposalView[]>;
  readonly acceptProposal: (proposalId: PluginProposalId, editedValue?: string | null) => Promise<PluginProposalView>;
  readonly refuseProposal: (proposalId: PluginProposalId) => Promise<PluginProposalView>;
  readonly undoProposal: (proposalId: PluginProposalId) => Promise<PluginProposalView>;
}

/**
 * What a surface may ask of the host, bound by the canvas to one plugin and one scope. Every
 * function is injected: none fetches by itself, so `nodes`, `ui` and `inspectors` never reach
 * the domain package (HC6).
 */
export interface PluginHostApi {
  /** Reads a surface's data file (`null` when absent or a scope placeholder has no id here). A read only: it never starts the plugin. */
  readonly loadData: (surface: PluginSurfaceDef, scope?: PluginSurfaceScope) => Promise<PluginViewData | null>;
  /** Reads a declared JSON data file (relative to plugin data dir); `null` when absent (404). */
  readonly loadJson?: ((relPath: string) => Promise<Value | null>) | undefined;
  /** Bumps when a project run finishes so compiled plugin panels can refresh read-only data. */
  readonly refreshTick?: number | undefined;
  /** Runs a declared action on an explicit click; bounded and recorded by the host (D-078). */
  readonly runAction: (actionId: string, args: Value, scope?: PluginSurfaceScope) => Promise<PluginToolResult>;
  /** Reads the plugin's trace for this scope (`inspector_trace`). */
  readonly loadTraces: () => Promise<readonly PluginTraceStep[]>;
  /** Moves to another surface of the same plugin, by `PluginSurfaceDef::id`. */
  readonly openSurface: (surfaceId: string) => void;
  /**
   * The host's own pickers of a form (`agent`, `definition_setting`, `invocation` fields): what
   * the user may choose here. The plugin never reads the list. Left out, nothing can be picked.
   */
  readonly listChoices?: ((request: PluginChoiceRequest) => Promise<readonly PluginChoice[]>) | undefined;
  /** The host's own run-batch routes for `runs` views (D-093). */
  readonly runs?: PluginHostRunsApi | undefined;
  /** The host's own proposal routes for `proposals` views (D-093). */
  readonly proposals?: PluginHostProposalsApi | undefined;
}

const SAFE_SCOPE_ID = /^[A-Za-z0-9_-]+$/u;
const DATA_FILE_PLACEHOLDER = /\{(run_id|node_id|session_id|turn_id|agent_id)\}/gu;

/** The ids a surface's scope carries, for filling `data_file` placeholders and action `scope`. */
export function pluginActionScope(scope: PluginSurfaceScope): PluginActionScope {
  switch (scope.kind) {
    case 'app':
    case 'project':
      return {};
    case 'session':
      return {
        session_id: scope.sessionId,
        ...(scope.turnId != null ? { turn_id: scope.turnId } : {}),
        ...(scope.runId != null ? { run_id: scope.runId } : {}),
      };
    case 'inspector':
      return {
        node_id: scope.nodeId,
        ...(scope.runId != null ? { run_id: scope.runId } : {}),
      };
    case 'agent':
      return { agent_id: scope.agentId };
    default:
      return scope satisfies never;
  }
}

/**
 * Fills `{run_id}`, `{node_id}`, `{session_id}`, `{turn_id}` and `{agent_id}` in a surface's
 * `data_file` from its scope (`docs/PLUGINS.md` §6.5). An id must hold letters, digits, `-` and
 * `_` only; returns `null` when a named placeholder is missing in this scope or unsafe.
 */
export function resolvePluginDataFile(template: string, scope: PluginSurfaceScope): string | null {
  const ids = pluginActionScope(scope);
  const byName: Readonly<Record<string, string | null | undefined>> = {
    run_id: ids.run_id,
    node_id: ids.node_id,
    session_id: ids.session_id,
    turn_id: ids.turn_id,
    agent_id: ids.agent_id,
  };
  let missing = false;
  const resolved = template.replace(DATA_FILE_PLACEHOLDER, (_match, name: string): string => {
    const id = byName[name];
    if (typeof id !== 'string' || !SAFE_SCOPE_ID.test(id)) {
      missing = true;
      return '';
    }
    return id;
  });
  return missing ? null : resolved;
}

/** Reads the typed `PluginHostRefusal` carried by a host API error (`PluginHostApiError`), or `null`. */
export function readPluginHostRefusal(err: unknown): PluginHostRefusal | null {
  if (typeof err !== 'object' || err === null || !('hostRefusal' in err)) return null;
  const candidate: unknown = err.hostRefusal;
  if (typeof candidate !== 'object' || candidate === null || !('code' in candidate) || typeof candidate.code !== 'string') return null;
  switch (candidate.code) {
    case 'ticket_refused':
    case 'plugin_not_enabled':
    case 'wrong_caller':
    case 'unknown_batch':
    case 'unknown_run':
    case 'unknown_target':
    case 'target_changed':
    case 'too_many_pending':
    case 'unknown_proposal':
      return { code: candidate.code };
    case 'preflight_changed':
      return 'preflight_hash' in candidate && typeof candidate.preflight_hash === 'string'
        ? { code: 'preflight_changed', preflight_hash: candidate.preflight_hash }
        : null;
    case 'invalid':
      return 'field' in candidate && typeof candidate.field === 'string' && 'reason' in candidate && typeof candidate.reason === 'string'
        ? { code: 'invalid', field: candidate.field, reason: candidate.reason }
        : null;
    case 'secret_found':
      return 'field' in candidate && typeof candidate.field === 'string' && 'pattern_id' in candidate && typeof candidate.pattern_id === 'string'
        ? { code: 'secret_found', field: candidate.field, pattern_id: candidate.pattern_id }
        : null;
    case 'over_limits':
      return 'limits' in candidate && Array.isArray(candidate.limits)
        ? { code: 'over_limits', limits: candidate.limits.filter((l): l is 'runs' | 'tokens' | 'cost' => l === 'runs' || l === 'tokens' || l === 'cost') }
        : null;
    case 'grant_missing':
      return 'grant' in candidate && (candidate.grant === 'runs.start' || candidate.grant === 'records.read' || candidate.grant === 'definitions.propose')
        ? { code: 'grant_missing', grant: candidate.grant }
        : null;
    case 'too_many_runs':
      return 'asked' in candidate && typeof candidate.asked === 'number' && 'allowed' in candidate && typeof candidate.allowed === 'number'
        ? { code: 'too_many_runs', asked: candidate.asked, allowed: candidate.allowed }
        : null;
    case 'not_reserved':
      return 'key' in candidate && typeof candidate.key === 'string'
        ? { code: 'not_reserved', key: candidate.key }
        : null;
    case 'batch_open':
      return 'batch_id' in candidate && typeof candidate.batch_id === 'string'
        ? { code: 'batch_open', batch_id: candidate.batch_id }
        : null;
    case 'agent_not_runnable':
      return 'agent_id' in candidate && typeof candidate.agent_id === 'string'
        ? { code: 'agent_not_runnable', agent_id: candidate.agent_id }
        : null;
    case 'proposal_state':
      return 'status' in candidate && (
        candidate.status === 'pending' || candidate.status === 'accepted' || candidate.status === 'accepted_after_edit'
        || candidate.status === 'refused' || candidate.status === 'undone'
      ) ? { code: 'proposal_state', status: candidate.status } : null;
    default:
      return null;
  }
}

/** What one picker of a form asks the host for. */
export type PluginChoiceRequest =
  | { readonly kind: 'agent'; readonly cliOnly: boolean }
  | { readonly kind: 'definition_setting'; readonly promptsOnly: boolean }
  | { readonly kind: 'invocation'; readonly agentId: string | null };

/** One choice of a host picker: the value the form sends and the words the user reads. */
export interface PluginChoice {
  readonly value: Value;
  readonly label: string;
  readonly detail?: string | undefined;
}

export interface PluginSurfaceProps {
  readonly pluginId: PluginId;
  readonly surface: PluginSurfaceDef;
  readonly scope: PluginSurfaceScope;
  readonly host: PluginHostApi;
}

/** One plugin as the selector reads it. */
export interface PluginSurfaceSource {
  readonly entry: PluginListEntry;
  /**
   * The plugin with every layer applied for the scope being drawn. Left out, the list's
   * app-wide `state` decides.
   */
  readonly effective?: EffectivePlugin | undefined;
}

export interface SelectedPluginSurface {
  readonly entry: PluginListEntry;
  readonly surface: PluginSurfaceDef;
}

const SLOT_SCOPE: Readonly<Record<PluginSlot, PluginSurfaceScope['kind']>> = {
  app_page: 'app',
  project_section: 'project',
  session_view_section: 'session',
  inspector_panel: 'inspector',
  agent_section: 'agent',
};

/**
 * Fails closed: a plugin awaiting approval or incompatible is never on. In the app scope its
 * app-wide state decides; in any narrower scope (a project, session, inspector or agent can turn
 * a plugin off) only the daemon's resolution for that scope (`effective`) can turn it on.
 */
function isOn(source: PluginSurfaceSource, scope: PluginSurfaceScope): boolean {
  const { state } = source.entry;
  if (state === 'needs_approval' || state === 'incompatible') {
    return false;
  }
  if (scope.kind === 'app') {
    return source.effective?.enabled ?? state === 'on';
  }
  return source.effective?.enabled === true;
}

/**
 * The surfaces to draw in one slot of one scope: only plugins that are on there, ordered by
 * plugin id and then as the manifest declares them. Empty when there are none.
 */
export function selectPluginSurfaces(
  plugins: readonly PluginSurfaceSource[],
  slot: PluginSlot,
  scope: PluginSurfaceScope,
): readonly SelectedPluginSurface[] {
  if (SLOT_SCOPE[slot] !== scope.kind) {
    return [];
  }
  return plugins
    .filter((source) => isOn(source, scope))
    .map((source) => source.entry)
    .sort((a, b) => {
      const left = a.manifest.plugin_id;
      const right = b.manifest.plugin_id;
      return left < right ? -1 : left > right ? 1 : 0;
    })
    .flatMap((entry) =>
      (entry.manifest.contributes?.surfaces ?? [])
        .filter(
          (surface) =>
            surface.slot === slot &&
            (scope.kind !== 'session' || surface.session_view === scope.view),
        )
        .map((surface) => ({ entry, surface })),
    );
}

// ── Declared views: the one reader (D-094, docs/PLUGINS.md §8) ──────────────────────────
// Every view the host draws (a surface's data file, or the view an action answers with) is read
// here and nowhere else. It keeps every part of `PluginViewData` and drops keys it does not know.
// A view over a cap or of a shape it cannot read throws `PluginViewUnreadable`, so a surface
// never draws part of one. The caps mirror `crates/flow-contracts/src/plugin_views.rs`.

/** The most bytes of one view (a data file, or an action's answer) the host reads. */
export const PLUGIN_VIEW_MAX_BYTES: number = 2 * 1024 * 1024;
/** How deep stacks may nest inside one another. */
export const PLUGIN_VIEW_MAX_DEPTH: number = 3;
/** The most fields of one form, list item fields included. */
export const PLUGIN_FORM_MAX_FIELDS: number = 64;
/** The most rows of a form's list field. */
export const PLUGIN_FORM_MAX_LIST_ITEMS: number = 100;
/** The most cells (rows × columns) of one matrix. */
export const PLUGIN_MATRIX_MAX_CELLS: number = 2_000;
/** The most series of one chart. */
export const PLUGIN_CHART_MAX_SERIES: number = 16;
/** The most total data points across all series of one chart. */
export const PLUGIN_CHART_MAX_POINTS: number = 1_000;
/** The most bytes of the arguments one action call sends, a form's values included. */
export const PLUGIN_ACTION_ARGUMENTS_MAX_BYTES: number = 256 * 1024;
/** The most characters of a text field's `pattern`. */
export const PLUGIN_FORM_PATTERN_MAX_CHARS: number = 200;
/** How long one check of a `pattern` may run before it is cut (and counts as no match). */
export const PLUGIN_FORM_PATTERN_TIMEOUT_MS: number = 50;

/** Why a view cannot be shown. */
export type PluginViewProblem = 'too_large' | 'too_deep' | 'too_many_fields' | 'too_many_cells' | 'too_many_items' | 'bad_pattern' | 'shape';

/** A view over a cap or of a shape the host cannot read. The surface shows none of it. */
export class PluginViewUnreadable extends Error {
  readonly problem: PluginViewProblem;
  /** Where in the view (`view.sections[1].view.cells[3]`). */
  readonly at: string;
  constructor(problem: PluginViewProblem, at: string) {
    super(`The plugin view cannot be read (${problem} at ${at}).`);
    this.name = 'PluginViewUnreadable';
    this.problem = problem;
    this.at = at;
  }
}

/** The UTF-8 size of a text, counted without encoding it. */
export function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i += 1) {
    const c = text.charCodeAt(i);
    const next = text.charCodeAt(i + 1);
    if (c < 0x80) bytes += 1;
    else if (c < 0x800) bytes += 2;
    else if (c >= 0xd800 && c <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) { bytes += 4; i += 1; }
    else bytes += 3;
  }
  return bytes;
}

type Obj = { readonly [key: string]: Value };
type Reader<T> = (v: Value | undefined, at: string) => T;
const fail = (problem: PluginViewProblem, at: string): never => { throw new PluginViewUnreadable(problem, at); };
const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);

/** How deep arrays and objects may nest in one view, as the daemon's JSON reader allows (serde). */
const JSON_MAX_DEPTH = 128;

/**
 * Any input as JSON data: finite numbers, no functions, no `undefined`, nested at most 128 deep
 * (an action's answer is text the daemon never parses). Every key becomes an own property, a
 * `__proto__` key included, so no key reaches an object's prototype.
 */
function json(v: unknown, at: string, depth = 0): Value {
  if (v === null || typeof v === 'boolean' || typeof v === 'string') return v;
  if (typeof v === 'number') return Number.isFinite(v) ? v : fail('shape', at);
  if (typeof v !== 'object') return fail('shape', at);
  if (depth >= JSON_MAX_DEPTH) return fail('too_deep', at);
  if (Array.isArray(v)) return v.map((x: unknown, i) => json(x, `${at}[${String(i)}]`, depth + 1));
  const out: { [key: string]: Value } = {};
  for (const [k, x] of Object.entries(v)) {
    Object.defineProperty(out, k, { value: json(x, `${at}.${k}`, depth + 1), enumerable: true, writable: true, configurable: true });
  }
  return out;
}

const value: Reader<Value> = (v, at) => (v === undefined ? fail('shape', at) : v);
const str: Reader<string> = (v, at) => (typeof v === 'string' ? v : fail('shape', at));
const num: Reader<number> = (v, at) => (typeof v === 'number' ? v : fail('shape', at));
const nonNegNum: Reader<number> = (v, at) => (typeof v === 'number' && v >= 0 ? v : fail('shape', at));
const posNum: Reader<number> = (v, at) => (typeof v === 'number' && v > 0 ? v : fail('shape', at));
const unitNum: Reader<number> = (v, at) => (typeof v === 'number' && v >= 0 && v <= 1 ? v : fail('shape', at));
const count: Reader<number> = (v, at) => (typeof v === 'number' && Number.isInteger(v) && v >= 0 ? v : fail('shape', at));
const flag: Reader<boolean> = (v, at) => (v == null ? false : typeof v === 'boolean' ? v : fail('shape', at));
const optFlag: Reader<boolean | null> = (v, at) => (v == null ? null : flag(v, at));
const maybe = <T>(read: Reader<T>): Reader<T | null> => (v, at) => (v == null ? null : read(v, at));
const arr = <T>(read: Reader<T>): Reader<T[]> => (v, at) =>
  (Array.isArray(v) ? v.map((x, i) => read(x, `${at}[${String(i)}]`)) : fail('shape', at));
const many = <T>(read: Reader<T>): Reader<T[]> => (v, at) => (v == null ? [] : arr(read)(v, at));
const oneOf = <T extends string>(allowed: readonly T[]): Reader<T> => (v, at) => allowed.find((x) => x === v) ?? fail('shape', at);
const optStr = maybe(str);

/** Reads the named keys of one object, each at its own path. */
function fields(v: Value | undefined, at: string): <T>(key: string, read: Reader<T>) => T {
  const r = isObj(v) ? v : fail('shape', at);
  // Own keys only: a missing `kind` is missing, not `Object.prototype`'s.
  return (key, read) => read(Object.hasOwn(r, key) ? r[key] : undefined, `${at}.${key}`);
}

const TONES: readonly PluginTone[] = ['neutral', 'info', 'success', 'warning', 'danger'];
const FORMATS: readonly PluginValueFormat[] = ['text', 'mono', 'number', 'percent', 'duration_ms', 'tokens', 'usd', 'date_time'];
const STATUSES: readonly PluginProposalStatus[] = ['pending', 'accepted', 'accepted_after_edit', 'refused', 'undone'];
const GRAPH_LAYOUTS: readonly ('auto' | 'radial' | 'layered' | 'clustered')[] = ['auto', 'radial', 'layered', 'clustered'];
const EDGE_CONFIDENCES: readonly PluginGraphEdgeConfidence[] = ['extracted', 'inferred', 'ambiguous'];
const CHART_TYPES: readonly PluginChartType[] = ['scatter', 'grouped_bar', 'stacked_bar', 'sparkline'];
const CHART_SCALES: readonly PluginChartScale[] = ['linear', 'log'];
const tone = maybe(oneOf(TONES));
const format = maybe(oneOf(FORMATS));
const args: Reader<{ [key: string]: Value }> = (v, at) => ({ ...(isObj(v) ? v : fail('shape', at)) });
const badge: Reader<PluginBadge> = (v, at) => { const f = fields(v, at); return { label: f('label', str), tone: f('tone', tone) }; };
const kv: Reader<PluginKeyValue> = (v, at) => { const f = fields(v, at); return { label: f('label', str), value: f('value', str) }; };
const metric: Reader<PluginMetric> = (v, at) => {
  const f = fields(v, at);
  return { label: f('label', optStr), value: f('value', maybe(value)), format: f('format', format), missing_reason: f('missing_reason', optStr) };
};
const confirm: Reader<PluginConfirm> = (v, at) => {
  const f = fields(v, at);
  return { title: f('title', str), body: f('body', optStr), confirm_label: f('confirm_label', optStr), destructive: f('destructive', flag) };
};
const call: Reader<PluginActionCall> = (v, at) => {
  const f = fields(v, at);
  return {
    action: f('action', str), label: f('label', optStr), arguments: f('arguments', maybe(args)),
    confirm: f('confirm', maybe(confirm)), tone: f('tone', tone), disabled_reason: f('disabled_reason', optStr),
  };
};
const option: Reader<PluginFormOption> = (v, at) => {
  const f = fields(v, at);
  return { value: f('value', str), label: f('label', str), description: f('description', optStr) };
};

/** The characters of a text as the daemon counts them (Unicode scalar values, not UTF-16 units). */
export function pluginCharCount(text: string): number {
  return text.length - (text.match(/[\uD800-\uDBFF][\uDC00-\uDFFF]/g)?.length ?? 0);
}

/**
 * The flags a text field's `pattern` compiles with (`u` first, then none), or `null` when the
 * view must not be drawn: over 200 characters, a look-around, a back-reference, or no compile
 * on its own.
 * Compiling runs no match; matching only ever runs in the pattern worker.
 */
export function pluginPatternFlags(pattern: string): 'u' | '' | null {
  if (pluginCharCount(pattern) > PLUGIN_FORM_PATTERN_MAX_CHARS || !plainPattern(pattern)) return null;
  for (const flags of ['u', ''] as const) {
    try {
      // Alone first: a pattern that only compiles inside the wrapper (`a)|(.*`) would break out
      // of `^(?:…)$` and stop matching the whole value.
      if (new RegExp(pattern, flags).flags === flags && new RegExp(`^(?:${pattern})$`, flags).flags === flags) return flags;
    } catch {
      // Not valid with these flags: try the next.
    }
  }
  return null;
}

/** No look-around (`(?=`, `(?!`, `(?<=`, `(?<!`) and no back-reference (`\1`, `\k<name>`). */
function plainPattern(p: string): boolean {
  let inClass = false;
  for (let i = 0; i < p.length; i += 1) {
    const c = p[i];
    if (c === '\\') {
      if (!inClass && /^[1-9k]$/u.test(p[i + 1] ?? '')) return false;
      i += 1;
    } else if (inClass) {
      inClass = c !== ']';
    } else if (c === '[') {
      inClass = true;
    } else if (c === '(' && /^\(\?<?[=!]/u.test(p.slice(i, i + 4))) {
      return false;
    }
  }
  return true;
}

const FIELD_KEY = /^[A-Za-z0-9_]{1,64}$/u;

/** One form's (or one list row's) fields: unique keys, 64 fields in all, no list in a list. */
function formFields(seen: { n: number }, inList: boolean): Reader<PluginFormField[]> {
  return (v, at) => {
    const keys = new Set<string>();
    return arr<PluginFormField>((x, here) => {
      seen.n += 1;
      if (seen.n > PLUGIN_FORM_MAX_FIELDS) fail('too_many_fields', here);
      const f = fields(x, here);
      const key = f('key', str);
      if (!FIELD_KEY.test(key) || keys.has(key)) fail('shape', `${here}.key`);
      keys.add(key);
      return {
        key, label: f('label', str), field: f('field', fieldKind(seen, inList)), required: f('required', flag),
        help: f('help', optStr), placeholder: f('placeholder', optStr), default_value: f('default_value', maybe(value)),
        visible_when: f('visible_when', maybe((c, a) => { const g = fields(c, a); return { key: g('key', str), is_one_of: g('is_one_of', arr(value)) }; })),
        read_only: f('read_only', flag),
      };
    })(v, at);
  };
}

function fieldKind(seen: { n: number }, inList: boolean): Reader<PluginFormFieldKind> {
  return (v, at) => {
    const f = fields(v, at);
    const items = { min_items: f('min_items', maybe(count)), max_items: f('max_items', maybe(count)) };
    const type = f('type', str);
    switch (type) {
      case 'text': {
        const pattern = f('pattern', optStr);
        if (pattern !== null && pluginPatternFlags(pattern) === null) fail('bad_pattern', `${at}.pattern`);
        return {
          type: 'text', multiline: f('multiline', flag), rows: f('rows', maybe(count)), min_length: f('min_length', maybe(count)),
          max_length: f('max_length', maybe(count)), pattern, pattern_message: f('pattern_message', optStr), mono: f('mono', flag),
          compare_to: f('compare_to', optStr),
        };
      }
      case 'number':
        return { type: 'number', integer: f('integer', flag), min: f('min', maybe(num)), max: f('max', maybe(num)), step: f('step', maybe(num)) };
      case 'boolean': return { type: 'boolean' };
      case 'select': return { type: 'select', options: f('options', arr(option)), segmented: f('segmented', flag) };
      case 'multi_select': return { type: 'multi_select', options: f('options', arr(option)), ...items };
      case 'agent': return { type: 'agent', cli_only: f('cli_only', flag) };
      case 'definition_setting': return { type: 'definition_setting', prompts_only: f('prompts_only', flag) };
      case 'invocation': return { type: 'invocation', agent_key: f('agent_key', optStr) };
      case 'list':
        return inList
          ? fail('shape', `${at}.type`)
          : { type: 'list', fields: f('fields', formFields(seen, true)), ...items, add_label: f('add_label', optStr) };
      default: return fail('shape', `${at}.type`);
    }
  };
}

/** A matrix's cells: each names a known row and column, once; rows × columns within the cap. */
function matrix(f: <T>(key: string, read: Reader<T>) => T, at: string): Extract<PluginViewData, { kind: 'matrix' }> {
  const columns = f('columns', arr((v, a) => {
    const g = fields(v, a);
    return { id: g('id', str), label: g('label', str), description: g('description', optStr), badges: g('badges', many(badge)), actions: g('actions', many(call)) };
  }));
  const rows = f('rows', arr((v, a) => {
    const g = fields(v, a);
    const note: Reader<{ title: string | null; text: string; tone: PluginTone | null; entries: PluginKeyValue[] }> = (n, b) => {
      const h = fields(n, b);
      return { title: h('title', optStr), text: h('text', str), tone: h('tone', tone), entries: h('entries', many(kv)) };
    };
    return { id: g('id', str), label: g('label', str), description: g('description', optStr), notes: g('notes', many(note)), actions: g('actions', many(call)) };
  }));
  if (columns.length * rows.length > PLUGIN_MATRIX_MAX_CELLS) fail('too_many_cells', at);
  const columnIds = new Set(columns.map((c) => c.id));
  const rowIds = new Set(rows.map((r) => r.id));
  if (columnIds.size !== columns.length || rowIds.size !== rows.length) fail('shape', at);
  const taken = new Set<string>();
  const cells = f('cells', arr<PluginMatrixCell>((v, a) => {
    const g = fields(v, a);
    const cell: PluginMatrixCell = {
      row: g('row', str), column: g('column', str), status: g('status', maybe(badge)), busy: g('busy', flag),
      scores: g('scores', many((s, b) => {
        const h = fields(s, b);
        return { label: h('label', str), value: h('value', maybe(num)), out_of: h('out_of', maybe(num)), text: h('text', optStr), tone: h('tone', tone), reason: h('reason', optStr) };
      })),
      badges: g('badges', many(badge)), metrics: g('metrics', many(metric)), text: g('text', optStr),
      toggles: g('toggles', many((t, b) => { const h = fields(t, b); return { label: h('label', str), pressed: h('pressed', flag), action: h('action', call) }; })),
      actions: g('actions', many(call)),
      heat: g('heat', maybe(unitNum)),
      meter: g('meter', maybe((m, b) => {
        const h = fields(m, b);
        return { value: h('value', nonNegNum), max: h('max', maybe(posNum)), label: h('label', optStr), tone: h('tone', tone) };
      })),
      delta: g('delta', maybe((d, b) => {
        const h = fields(d, b);
        return { label: h('label', str), tone: h('tone', tone) };
      })),
    };
    const place = JSON.stringify([cell.row, cell.column]);
    if (!rowIds.has(cell.row) || !columnIds.has(cell.column) || taken.has(place)) fail('shape', a);
    taken.add(place);
    return cell;
  }));
  const filters = f('filters', maybe(arr<PluginMatrixFilter>((fl, a) => {
    const g = fields(fl, a);
    return { id: g('id', str), label: g('label', str), row_ids: g('row_ids', arr(str)) };
  })));
  if (filters !== null && new Set(filters.map((fl) => fl.id)).size !== filters.length) fail('shape', `${at}.filters`);
  return {
    kind: 'matrix', columns, rows, cells, corner_label: f('corner_label', optStr),
    empty_cell_text: f('empty_cell_text', optStr), empty_text: f('empty_text', optStr), filters,
  };
}

/** A chart's series and points: unique series ids, bounded series and total points. */
function chart(f: <T>(key: string, read: Reader<T>) => T): Extract<PluginViewData, { kind: 'chart' }> {
  const chartType = f('chart_type', oneOf(CHART_TYPES));
  let totalPoints = 0;
  const seriesIds = new Set<string>();
  const series = f('series', arr<PluginChartSeries>((s, a) => {
    if (seriesIds.size >= PLUGIN_CHART_MAX_SERIES) fail('too_many_items', a);
    const g = fields(s, a);
    const id = g('id', str);
    if (seriesIds.has(id)) fail('shape', `${a}.id`);
    seriesIds.add(id);
    const points = g('points', arr<PluginChartPoint>((p, b) => {
      totalPoints += 1;
      if (totalPoints > PLUGIN_CHART_MAX_POINTS) fail('too_many_items', b);
      const h = fields(p, b);
      return {
        id: h('id', optStr),
        label: h('label', str),
        x: h('x', num),
        y: h('y', num),
        size: h('size', maybe(nonNegNum)),
        group: h('group', optStr),
        badge: h('badge', optStr),
        tone: h('tone', tone),
        detail: h('detail', optStr),
        open: h('open', maybe(call)),
      };
    }));
    return {
      id,
      label: g('label', str),
      tone: g('tone', tone),
      frontier: g('frontier', flag),
      points,
    };
  }));
  return {
    kind: 'chart',
    chart_type: chartType,
    series,
    title: f('title', optStr),
    subtitle: f('subtitle', optStr),
    x_label: f('x_label', optStr),
    y_label: f('y_label', optStr),
    x_scale: f('x_scale', maybe(oneOf(CHART_SCALES))),
    empty_text: f('empty_text', optStr),
  };
}

function view(depth: number): Reader<PluginViewData> {
  return (v, at) => {
    const f = fields(v, at);
    const emptyText = (): string | null => f('empty_text', optStr);
    const kind = f('kind', str);
    switch (kind) {
      case 'table': {
        const columns = f('columns', arr(str));
        const filter = f('filter', maybe((x, a) => {
          const g = fields(x, a);
          return { column: g('column', count), placeholder: g('placeholder', optStr), prefix: g('prefix', flag) };
        }));
        if (filter !== null && filter.column >= columns.length) fail('shape', `${at}.filter.column`);
        return {
          kind: 'table', columns, rows: f('rows', arr(arr(value))),
          column_formats: f('column_formats', maybe(arr((x, a) => {
            const g = fields(x, a);
            return { format: g('format', format), description: g('description', optStr), truncate: g('truncate', flag), sortable: g('sortable', flag) };
          }))),
          row_extras: f('row_extras', maybe(arr((x, a) => {
            const g = fields(x, a);
            return { tone: g('tone', tone), badges: g('badges', many(badge)), note: g('note', optStr), actions: g('actions', many(call)), open: g('open', maybe(call)) };
          }))),
          filter, empty_text: emptyText(),
        };
      }
      case 'key_value':
        return { kind: 'key_value', entries: f('entries', arr(kv)), format: f('format', maybe(oneOf(['list', 'tiles'] as const))) };
      case 'cards':
        return {
          kind: 'cards', empty_text: emptyText(),
          cards: f('cards', arr((x, a) => {
            const g = fields(x, a);
            return {
              title: g('title', str), body: g('body', optStr), badges: g('badges', many(str)), toned_badges: g('toned_badges', maybe(arr(badge))),
              tone: g('tone', tone), entries: g('entries', maybe(arr(kv))), actions: g('actions', maybe(arr(call))),
            };
          })),
        };
      case 'text':
        return { kind: 'text', text: f('text', str), title: f('title', optStr), tone: f('tone', tone), mono: f('mono', optFlag) };
      case 'diff':
        return {
          kind: 'diff', before: f('before', str), after: f('after', str), path: f('path', optStr),
          unified: f('unified', optStr), changed_lines_only: f('changed_lines_only', optFlag),
        };
      case 'trace':
        return {
          kind: 'trace', empty_text: emptyText(),
          steps: f('steps', arr<PluginTraceStep>((x, a) => {
            const g = fields(x, a);
            return {
              label: g('label', str), detail: g('detail', optStr), at_utc_ms: g('at_utc_ms', maybe(num)), badges: g('badges', maybe(arr(badge))),
              entries: g('entries', maybe(arr(kv))), actions: g('actions', maybe(arr(call))),
            };
          })),
        };
      case 'graph':
        return {
          kind: 'graph', focus: f('focus', optStr), layout: f('layout', maybe(oneOf(GRAPH_LAYOUTS))),
          summary: f('summary', optStr), empty_text: emptyText(),
          nodes: f('nodes', arr((x, a) => {
            const g = fields(x, a);
            return {
              id: g('id', str), label: g('label', str), subtitle: g('subtitle', optStr), group: g('group', maybe(count)),
              badge: g('badge', maybe(badge)), tone: g('tone', tone), open: g('open', maybe(call)),
              weight: g('weight', maybe(nonNegNum)), metrics: g('metrics', optStr), group_label: g('group_label', optStr),
            };
          })),
          edges: f('edges', arr((x, a) => {
            const g = fields(x, a);
            return {
              from: g('from', str), to: g('to', str), label: g('label', optStr), emphasis: g('emphasis', optFlag),
              kind: g('kind', optStr), confidence: g('confidence', maybe(oneOf(EDGE_CONFIDENCES))),
              weight: g('weight', maybe(nonNegNum)),
            };
          })),
        };
      case 'form': {
        const formFieldList = f('fields', formFields({ n: 0 }, false));
        const values = f('values', maybe(args));
        for (const field of formFieldList) {
          const rows = (values !== null && Object.hasOwn(values, field.key) ? values[field.key] : null) ?? field.default_value;
          if (field.field.type === 'list' && Array.isArray(rows) && rows.length > PLUGIN_FORM_MAX_LIST_ITEMS) fail('too_many_items', `${at}.values.${field.key}`);
        }
        return {
          kind: 'form', fields: formFieldList, values, description: f('description', optStr), secondary: f('secondary', maybe(arr(call))),
          submit: f('submit', (x, a) => {
            const g = fields(x, a);
            return { action: g('action', str), label: g('label', optStr), arguments: g('arguments', maybe(args)), confirm: g('confirm', maybe(confirm)) };
          }),
        };
      }
      case 'matrix':
        return matrix(f, at);
      case 'chart':
        return chart(f);
      case 'stack':
        if (depth >= PLUGIN_VIEW_MAX_DEPTH) fail('too_deep', at);
        return {
          kind: 'stack',
          sections: f('sections', arr<PluginViewSection>((x, a) => {
            const g = fields(x, a);
            return {
              title: g('title', optStr), description: g('description', optStr), badge: g('badge', maybe(badge)),
              view: g('view', view(depth + 1)), actions: g('actions', many(call)), collapsed: g('collapsed', flag),
            };
          })),
        };
      case 'runs':
        return { kind: 'runs', group: f('group', optStr), empty_text: emptyText() };
      case 'proposals':
        return { kind: 'proposals', group: f('group', optStr), statuses: f('statuses', maybe(arr(oneOf(STATUSES)))), empty_text: emptyText() };
      default:
        return fail('shape', `${at}.kind`);
    }
  };
}

/** A view already parsed from JSON. Throws `PluginViewUnreadable`. */
export function parsePluginViewData(raw: unknown): PluginViewData {
  return view(0)(json(raw, 'view'), 'view');
}

/** A view from its text: over 2 MiB, or not JSON, it cannot be shown. */
export function parsePluginViewText(text: string): PluginViewData {
  if (utf8ByteLength(text) > PLUGIN_VIEW_MAX_BYTES) fail('too_large', 'view');
  let raw: unknown = null;
  try {
    raw = JSON.parse(text);
  } catch {
    fail('shape', 'view');
  }
  return parsePluginViewData(raw);
}

/**
 * What an action's tool answered (`PluginToolOutcome` `ok`: the MCP content list). When the text
 * of its answer is a JSON object, its `PluginActionAnswer` fields; otherwise `null`, a plain
 * finish. `view` is read only for an action that `presents` one (`withView`), and an unreadable
 * view throws `PluginViewUnreadable`; any other field that does not fit is left out.
 */
export function parsePluginActionAnswer(content: Value, withView: boolean): PluginActionAnswer | null {
  const text = typeof content === 'string' ? content : Array.isArray(content)
    ? content.flatMap((part) => (isObj(part) && part['type'] === 'text' && typeof part['text'] === 'string' ? [part['text']] : [])).join('')
    : '';
  if (!text.trimStart().startsWith('{')) return null;
  if (utf8ByteLength(text) > PLUGIN_VIEW_MAX_BYTES) fail('too_large', 'answer');
  let raw: unknown = null;
  try {
    raw = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isObj(raw)) return null;
  const r = json(raw, 'answer');
  const f = fields(r, 'answer');
  const soft = <T>(key: string, read: Reader<T>): T | null => {
    try {
      return f(key, maybe(read));
    } catch {
      return null;
    }
  };
  return {
    message: soft('message', str), tone: soft('tone', oneOf(TONES)), view: withView ? f('view', maybe(view(0))) : null,
    view_title: soft('view_title', str), undo: soft('undo', call), open_surface: soft('open_surface', str),
  };
}
