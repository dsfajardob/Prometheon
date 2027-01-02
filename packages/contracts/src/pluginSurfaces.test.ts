import { describe, expect, it } from 'vitest';
import type { PluginActionCall, PluginBadge, PluginFormField, PluginListEntry, PluginState, PluginSurfaceDef, PluginViewData, Value } from './bindings';
import {
  PluginViewUnreadable, parsePluginActionAnswer, parsePluginViewData, parsePluginViewText, pluginActionScope, pluginCharCount, pluginPatternFlags,
  readPluginHostRefusal, resolvePluginDataFile, selectPluginSurfaces,
} from './pluginSurfaces';
import type { PluginSurfaceScope, PluginSurfaceSource } from './pluginSurfaces';

function surface(id: string, slot: PluginSurfaceDef['slot'], sessionView?: 'board' | 'plan'): PluginSurfaceDef {
  return { id, title: id, slot, view: 'text', data_file: `${id}.json`, session_view: sessionView ?? null };
}

function entry(pluginId: string, state: PluginState, surfaces: PluginSurfaceDef[]): PluginListEntry {
  const review = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
  return {
    manifest: {
      schema_version: 2, plugin_id: pluginId, name: pluginId, version: '1.0.0', description: '',
      capabilities: [], env_names: [], settings_schema: [], contributes: { surfaces },
    },
    state,
    compatibility: { status: 'compatible' },
    trust_review: review,
    review_hash: 'hash',
    env: [],
  };
}

function source(pluginId: string, state: PluginState, surfaces: PluginSurfaceDef[], enabled?: boolean): PluginSurfaceSource {
  const base = { entry: entry(pluginId, state, surfaces) };
  return enabled === undefined
    ? base
    : { ...base, effective: { plugin_id: pluginId, enabled, settings: {}, defaulted_keys: [], forced_safe_keys: [] } };
}

const APP: PluginSurfaceScope = { kind: 'app' };
const PROJECT: PluginSurfaceScope = { kind: 'project', workspace: '/w' };
const BOARD: PluginSurfaceScope = { kind: 'session', workspace: '/w', sessionId: 's1', view: 'board' };

const PLUGINS: readonly PluginSurfaceSource[] = [
  source('zeta', 'on', [surface('z-page', 'app_page'), surface('z-board', 'session_view_section', 'board')], true),
  // On app-wide but not resolved for any project: never drawn in a narrower scope.
  source('wide', 'on', [surface('w-project', 'project_section')]),
  source('alpha', 'on', [surface('a-page', 'app_page'), surface('a-plan', 'session_view_section', 'plan'), surface('a-page2', 'app_page')]),
  source('off', 'off', [surface('o-page', 'app_page'), surface('o-project', 'project_section')]),
  source('pending', 'needs_approval', [surface('p-project', 'project_section')], true),
  source('broken', 'incompatible', [surface('b-page', 'app_page')]),
  source('local', 'off', [surface('l-project', 'project_section')], true),
  source('muted', 'on', [surface('m-project', 'project_section')], false),
];

describe('selectPluginSurfaces', () => {
  it.each([
    ['app pages of plugins on, by plugin id then manifest order', 'app_page', APP, ['a-page', 'a-page2', 'z-page']],
    ['project sections turned on or off by the project layer', 'project_section', PROJECT, ['l-project']],
    ['only the session view the scope shows', 'session_view_section', BOARD, ['z-board']],
    ['nothing for a slot that does not belong to the scope', 'project_section', APP, []],
    ['nothing when no plugin has that slot', 'agent_section', { kind: 'agent', workspace: null, agentId: 'a' }, []],
  ] as const)('%s', (_name, slot, scope, ids) => {
    expect(selectPluginSurfaces(PLUGINS, slot, scope).map((s) => s.surface.id)).toEqual(ids);
    expect(selectPluginSurfaces([...PLUGINS].reverse(), slot, scope).map((s) => s.surface.id)).toEqual(ids);
  });

  it('returns an empty list when there are no plugins', () => {
    expect(selectPluginSurfaces([], 'app_page', APP)).toEqual([]);
  });
});

describe('the one view reader (D-094)', () => {
  const badge: PluginBadge = { label: 'new', tone: 'info' };
  const kv = { label: 'Model', value: 'm-1' };
  const call: PluginActionCall = {
    action: 'go', label: 'Go', arguments: { id: 'a' }, confirm: { title: 'Sure?', body: null, confirm_label: 'Yes', destructive: true }, tone: 'danger', disabled_reason: null,
  };
  const field = (key: string, kind: PluginFormField['field'], extra: Partial<PluginFormField> = {}): PluginFormField => ({
    key, label: key, field: kind, required: false, help: null, placeholder: null, default_value: null, visible_when: null, read_only: false, ...extra,
  });
  const views: PluginViewData[] = [
    {
      kind: 'table', columns: ['Name', 'Cost'], rows: [['a', 1.5]], empty_text: 'No rows', filter: { column: 0, placeholder: 'Find', prefix: false },
      column_formats: [{ format: 'text', description: null, truncate: true, sortable: false }, { format: 'usd', description: 'Estimated', truncate: false, sortable: true }],
      row_extras: [{ tone: 'warning', badges: [badge], note: 'estimate', actions: [call], open: call }],
    },
    { kind: 'key_value', entries: [kv], format: 'tiles' },
    { kind: 'cards', empty_text: null, cards: [{ title: 'C', body: null, badges: ['x'], toned_badges: [badge], tone: 'success', entries: [kv], actions: [call] }] },
    { kind: 'text', text: 't', title: 'T', tone: 'info', mono: true },
    { kind: 'diff', before: 'a', after: 'b', path: 'p', unified: '@@ -1 +1 @@', changed_lines_only: false },
    { kind: 'trace', empty_text: 'none', steps: [{ label: 's', detail: null, at_utc_ms: 5, badges: [badge], entries: [kv], actions: [call] }] },
    {
      kind: 'graph', focus: 'a', layout: 'clustered', summary: '1 note', empty_text: null,
      edges: [{ from: 'a', to: 'a', label: null, emphasis: true, kind: 'cycle', confidence: 'extracted', weight: 1.5 }],
      nodes: [{ id: 'a', label: 'A', subtitle: 'a.md', group: 0, badge, tone: 'neutral', open: call, weight: 0.85, metrics: 'PR 0.14 · C=8', group_label: 'Core' }],
    },
    {
      kind: 'chart', chart_type: 'scatter', title: 'Quality vs Cost', subtitle: 'Pareto frontier', x_label: 'Tokens', y_label: 'Pass rate', x_scale: 'log', empty_text: 'No runs',
      series: [{
        id: 's1', label: 'Frontier', tone: 'success', frontier: true,
        points: [{ id: 'p1', label: 'V1', x: 1200, y: 0.94, size: 1.2, group: 'g1', badge: 'Pareto', tone: 'success', detail: 'Best balance', open: call }],
      }],
    },
    {
      kind: 'form', values: { title: 'Hi' }, description: 'd', secondary: [call], submit: { action: 'save', label: 'Save', arguments: { id: '1' }, confirm: null },
      fields: [
        field('title', { type: 'text', multiline: true, rows: 3, min_length: 1, max_length: 80, pattern: '\\p{Lu}.*', pattern_message: 'Capital first', mono: false, compare_to: 'old' }, { required: true, help: 'h', placeholder: 'p' }),
        field('n', { type: 'number', integer: true, min: 0, max: 9, step: 1 }, { default_value: 3, visible_when: { key: 'title', is_one_of: ['x', null] } }),
        field('b', { type: 'boolean' }, { read_only: true }),
        field('s', { type: 'select', options: [{ value: 'a', label: 'A', description: null }], segmented: true }),
        field('m', { type: 'multi_select', options: [{ value: 'a', label: 'A', description: 'd' }], min_items: 0, max_items: 2 }),
        field('agent', { type: 'agent', cli_only: true }),
        field('setting', { type: 'definition_setting', prompts_only: false }),
        field('inv', { type: 'invocation', agent_key: 'agent' }),
        field('rows', { type: 'list', fields: [field('x', { type: 'boolean' })], min_items: null, max_items: 5, add_label: 'Add row' }),
      ],
    },
    {
      kind: 'matrix', corner_label: 'Case', empty_cell_text: 'Not run', empty_text: null,
      filters: [{ id: 'failed', label: 'Failed', row_ids: ['c1'] }],
      columns: [{ id: 'v1', label: 'V1', description: null, badges: [badge], actions: [call] }],
      rows: [{ id: 'c1', label: 'Case 1', description: 'd', notes: [{ title: 'Note', text: 't', tone: 'warning', entries: [kv] }], actions: [] }],
      cells: [{
        row: 'c1', column: 'v1', status: badge, busy: true, badges: [], text: 'out', actions: [call],
        scores: [{ label: 'Judge', value: 4, out_of: 5, text: 'won', tone: 'success', reason: 'r' }],
        metrics: [{ label: 'Cost', value: 0.1, format: 'usd', missing_reason: null }, { label: 'Time', value: null, format: 'duration_ms', missing_reason: 'not run' }],
        toggles: [{ label: 'Pick', pressed: true, action: call }],
        heat: 0.75,
        meter: { value: 4, max: 5, label: '4 / 5', tone: 'success' },
        delta: { label: '+12%', tone: 'success' },
      }],
    },
    { kind: 'runs', group: 'g', empty_text: null },
    { kind: 'proposals', group: null, statuses: ['pending', 'accepted_after_edit'], empty_text: 'none' },
  ];
  const stackOf = (inner: PluginViewData): PluginViewData => ({ kind: 'stack', sections: [{ title: null, description: null, badge: null, view: inner, actions: [], collapsed: false }] });
  const unreadable = (read: () => unknown): string => {
    try {
      read();
    } catch (err: unknown) {
      if (err instanceof PluginViewUnreadable) return err.problem;
      throw err;
    }
    return 'read';
  };

  it('keeps every part of every kind, nested in a stack', () => {
    const stack: PluginViewData = {
      kind: 'stack', sections: views.map((view, i) => ({ title: `S${String(i)}`, description: 'd', badge, view, actions: [call], collapsed: i % 2 === 0 })),
    };
    expect(parsePluginViewData(JSON.parse(JSON.stringify(stack)))).toEqual(stack);
    // The first seven kinds still read without any of the parts added since.
    expect(parsePluginViewData({ kind: 'text', text: 'x' })).toEqual({ kind: 'text', text: 'x', title: null, tone: null, mono: null });
    expect(parsePluginViewData({ kind: 'graph', nodes: [{ id: 'a', label: 'A' }], edges: [{ from: 'a', to: 'a' }] })).toEqual({
      kind: 'graph', focus: null, layout: null, summary: null, empty_text: null,
      nodes: [{ id: 'a', label: 'A', subtitle: null, group: null, badge: null, tone: null, open: null, weight: null, metrics: null, group_label: null }],
      edges: [{ from: 'a', to: 'a', label: null, emphasis: null, kind: null, confidence: null, weight: null }],
    });
  });

  it('refuses a view over a cap, so none of it is drawn', () => {
    const fields = (n: number): PluginFormField[] => Array.from({ length: n }, (_, i) => field(`f${String(i)}`, { type: 'boolean' }));
    const form = (fs: PluginFormField[], values: Record<string, unknown> | null = null): unknown => ({ kind: 'form', fields: fs, values, submit: { action: 'a' } });
    const matrix = (rows: number, cols: number): unknown => ({
      kind: 'matrix', cells: [],
      rows: Array.from({ length: rows }, (_, i) => ({ id: `r${String(i)}`, label: 'r' })), columns: Array.from({ length: cols }, (_, i) => ({ id: `c${String(i)}`, label: 'c' })),
    });
    const text = (pattern: string): unknown => form([field('t', { type: 'text', pattern })]);
    expect(unreadable(() => parsePluginViewText(JSON.stringify({ kind: 'text', text: 'é'.repeat(1024 * 1024) })))).toBe('too_large');
    expect(unreadable(() => parsePluginViewText('{"kind":'))).toBe('shape');
    expect(unreadable(() => parsePluginViewData(stackOf(stackOf(stackOf({ kind: 'text', text: 'x' })))))).toBe('read');
    expect(unreadable(() => parsePluginViewData(stackOf(stackOf(stackOf(stackOf({ kind: 'text', text: 'x' }))))))).toBe('too_deep');
    expect(unreadable(() => parsePluginViewData(form(fields(64))))).toBe('read');
    expect(unreadable(() => parsePluginViewData(form([...fields(60), field('l', { type: 'list', fields: fields(4) })])))).toBe('too_many_fields');
    expect(unreadable(() => parsePluginViewData(matrix(40, 50)))).toBe('read');
    expect(unreadable(() => parsePluginViewData(matrix(40, 51)))).toBe('too_many_cells');
    const list = field('l', { type: 'list', fields: [field('x', { type: 'boolean' })] });
    expect(unreadable(() => parsePluginViewData(form([list], { l: Array.from({ length: 101 }, () => ({ x: true })) })))).toBe('too_many_items');
    for (const bad of ['(?=a)a', '(?<!a)b', '(a)\\1', '(?<n>a)\\k<n>', 'a'.repeat(201), '[a-', '(']) expect(unreadable(() => parsePluginViewData(text(bad)))).toBe('bad_pattern');
    expect(unreadable(() => parsePluginViewData(text('[(?=]\\d+')))).toBe('read');
    // Chart caps: at most 16 series and 1,000 total points.
    const chartSeries = (count: number, ptsPer: number): unknown => ({
      kind: 'chart', chart_type: 'scatter',
      series: Array.from({ length: count }, (_, i) => ({
        id: `s${String(i)}`, label: `S${String(i)}`,
        points: Array.from({ length: ptsPer }, (__, j) => ({ label: `P${String(j)}`, x: j, y: j })),
      })),
    });
    expect(unreadable(() => parsePluginViewData(chartSeries(16, 1)))).toBe('read');
    expect(unreadable(() => parsePluginViewData(chartSeries(17, 1)))).toBe('too_many_items');
    expect(unreadable(() => parsePluginViewData(chartSeries(10, 100)))).toBe('read');
    expect(unreadable(() => parsePluginViewData(chartSeries(10, 101)))).toBe('too_many_items');
  });

  it('refuses a shape it cannot read', () => {
    const cellsOf = (cells: unknown[]): unknown => ({ kind: 'matrix', rows: [{ id: 'r', label: 'r' }], columns: [{ id: 'c', label: 'c' }], cells });
    for (const raw of [
      { kind: 'unknown_kind' },
      { kind: 'chart' },
      { kind: 'chart', chart_type: 'pie', series: [] },
      { kind: 'chart', chart_type: 'scatter', x_scale: 'sqrt', series: [] },
      { kind: 'chart', chart_type: 'scatter', series: [{ id: 's', label: 'S', points: [] }, { id: 's', label: 'S2', points: [] }] },
      { kind: 'chart', chart_type: 'scatter', series: [{ id: 's', label: 'S', points: [{ label: 'p', x: 1, y: 2, size: -1 }] }] },
      { kind: 'graph', layout: 'circular', nodes: [], edges: [] },
      { kind: 'graph', nodes: [{ id: 'a', label: 'A', weight: -0.1 }], edges: [] },
      { kind: 'graph', nodes: [{ id: 'a', label: 'A' }], edges: [{ from: 'a', to: 'a', confidence: 'guessed' }] },
      { kind: 'graph', nodes: [{ id: 'a', label: 'A' }], edges: [{ from: 'a', to: 'a', weight: -1 }] },
      { kind: 'text', text: 1 },
      { kind: 'table', columns: ['a'], rows: [], filter: { column: 1 } },
      { kind: 'text', text: 'x', tone: 'red' },
      cellsOf([{ row: 'r', column: 'x' }]),
      cellsOf([{ row: 'r', column: 'c' }, { row: 'r', column: 'c' }]),
      cellsOf([{ row: 'r', column: 'c', heat: 1.5 }]),
      cellsOf([{ row: 'r', column: 'c', heat: -0.1 }]),
      cellsOf([{ row: 'r', column: 'c', meter: { value: -1 } }]),
      cellsOf([{ row: 'r', column: 'c', meter: { value: 1, max: 0 } }]),
      { kind: 'matrix', rows: [{ id: 'r', label: 'r' }], columns: [{ id: 'c', label: 'c' }], cells: [], filters: [{ id: 'f', label: 'F', row_ids: [] }, { id: 'f', label: 'F2', row_ids: [] }] },
      { kind: 'form', submit: { action: 'a' }, fields: [field('a', { type: 'boolean' }), field('a', { type: 'boolean' })] },
      { kind: 'form', submit: { action: 'a' }, fields: [field('a b', { type: 'boolean' })] },
      { kind: 'form', submit: { action: 'a' }, fields: [field('l', { type: 'list', fields: [field('m', { type: 'list', fields: [] })] })] },
      { kind: 'form', submit: { action: 'a' }, fields: [{ key: 'k', label: 'k', field: { type: 'password' } }] },
    ]) {
      expect(unreadable(() => parsePluginViewData(raw))).toBe('shape');
    }
  });

  it('refuses nesting deeper than the daemon reads, as a view it cannot show (review C6-3)', () => {
    const deep = (n: number): string => `${'['.repeat(n)}${']'.repeat(n)}`;
    const answer = (n: number): Value => [{ type: 'text', text: `{"message":"Done.","view":${deep(n)}}` }];
    expect(unreadable(() => parsePluginActionAnswer(answer(200_000), true))).toBe('too_deep');
    expect(unreadable(() => parsePluginActionAnswer(answer(200_000), false))).toBe('too_deep');
    expect(unreadable(() => parsePluginViewData(JSON.parse(`{"kind":"table","columns":["a"],"rows":[[${deep(200_000)}]]}`)))).toBe('too_deep');
    // 128 levels in all, as serde allows: the view (1), its rows (2), a row (3), then 125 more.
    expect(unreadable(() => parsePluginViewData(JSON.parse(`{"kind":"table","columns":["a"],"rows":[[${deep(125)}]]}`)))).toBe('read');
    expect(unreadable(() => parsePluginViewData(JSON.parse(`{"kind":"table","columns":["a"],"rows":[[${deep(126)}]]}`)))).toBe('too_deep');
  });

  it('reads own keys only: a view under a `__proto__` key is not a view (review C6-5)', () => {
    expect(unreadable(() => parsePluginViewData(JSON.parse('{"__proto__":{"kind":"text","text":"x"}}')))).toBe('shape');
    const form = parsePluginViewData(JSON.parse('{"kind":"form","submit":{"action":"a"},"values":{"__proto__":"p"},"fields":[{"key":"__proto__","label":"P","field":{"type":"text"}}]}'));
    expect(form.kind === 'form' && form.values !== null && form.values !== undefined && Object.hasOwn(form.values, '__proto__')).toBe(true);
    expect(Object.getPrototypeOf(form.kind === 'form' ? form.values : null)).toBe(Object.prototype);
  });

  it('refuses a pattern that only compiles inside the wrapper (review C6-4)', () => {
    expect(pluginPatternFlags('a)|(.*')).toBeNull();
    expect(pluginPatternFlags(')(')).toBeNull();
    expect(unreadable(() => parsePluginViewData({ kind: 'form', submit: { action: 'a' }, fields: [field('t', { type: 'text', pattern: 'a)|(.*' })] }))).toBe('bad_pattern');
  });

  it('knows which patterns may run, and counts characters as the daemon does', () => {
    expect(pluginPatternFlags('\\p{L}+')).toBe('u');
    expect(pluginPatternFlags('[a-z]{2,}')).toBe('u');
    expect(pluginPatternFlags('\\-')).toBe('');
    expect(pluginPatternFlags('a(?=b)')).toBeNull();
    expect(pluginCharCount('a😀b')).toBe(3);
  });

  it('reads an action answer from the tool\'s text, its view only for an action that presents one', () => {
    const text = (value: unknown): Value => [{ type: 'text', text: JSON.stringify(value) }];
    const answer = { message: 'Done.', tone: 'success', view: { kind: 'text', text: 'v' }, view_title: 'History', undo: { action: 'undo' }, open_surface: 'page' };
    expect(parsePluginActionAnswer(text(answer), true)).toEqual({
      message: 'Done.', tone: 'success', view: { kind: 'text', text: 'v', title: null, tone: null, mono: null }, view_title: 'History',
      undo: { action: 'undo', label: null, arguments: null, confirm: null, tone: null, disabled_reason: null }, open_surface: 'page',
    });
    expect(parsePluginActionAnswer(text(answer), false)?.view).toBeNull();
    expect(parsePluginActionAnswer([{ type: 'text', text: 'Re-indexed 12 notes.' }], true)).toBeNull();
    expect(parsePluginActionAnswer(null, true)).toBeNull();
    // A field that does not fit is left out; a view that does not is not drawn.
    expect(parsePluginActionAnswer(text({ message: 3, tone: 'loud' }), false)).toMatchObject({ message: null, tone: null });
    expect(unreadable(() => parsePluginActionAnswer(text({ view: { kind: 'chart' } }), true))).toBe('shape');
  });

  it('fills data_file placeholders from scope, refuses missing or unsafe ids, and builds action scopes', () => {
    expect(resolvePluginDataFile('views/path/{run_id}.json', { kind: 'inspector', workspace: '/w', nodeId: 'n_1', runId: 'run_42' })).toBe('views/path/run_42.json');
    expect(resolvePluginDataFile('views/turn/{turn_id}/knowledge.json', { kind: 'session', workspace: '/w', sessionId: 'ses_1', view: 'turn', turnId: 'trn_7' })).toBe('views/turn/trn_7/knowledge.json');
    expect(resolvePluginDataFile('views/agent/{agent_id}.json', { kind: 'agent', workspace: '/w', agentId: 'agt_a-1' })).toBe('views/agent/agt_a-1.json');
    expect(resolvePluginDataFile('views/path/{run_id}.json', { kind: 'inspector', workspace: '/w', nodeId: 'n_1' })).toBeNull();
    expect(resolvePluginDataFile('views/path/{run_id}.json', { kind: 'inspector', workspace: '/w', nodeId: 'n_1', runId: '../escape' })).toBeNull();
    expect(resolvePluginDataFile('views/static.json', { kind: 'app' })).toBe('views/static.json');
    expect(pluginActionScope({ kind: 'session', workspace: '/w', sessionId: 'ses_1', view: 'turn', turnId: 'trn_1', runId: 'run_1' })).toEqual({ session_id: 'ses_1', turn_id: 'trn_1', run_id: 'run_1' });
    expect(pluginActionScope({ kind: 'app' })).toEqual({});
    expect(readPluginHostRefusal({ hostRefusal: { code: 'preflight_changed', preflight_hash: 'h2' } })).toEqual({ code: 'preflight_changed', preflight_hash: 'h2' });
    expect(readPluginHostRefusal({ hostRefusal: { code: 'target_changed' } })).toEqual({ code: 'target_changed' });
    expect(readPluginHostRefusal(new Error('plain'))).toBeNull();
  });
});
