import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { PluginActionDef, PluginChoiceRequest, PluginFormField, PluginSurfaceDef, PluginToolResult, PluginViewData, Value } from '@prometheon/contracts';
import { PluginViewRenderer } from './PluginViewRenderer';
import { FormView, createPatternChecker } from './FormView';
import type { PatternWorker } from './FormView';
import { MatrixView, matrixCellHeatStyle } from './MatrixView';
import { sanitizeSvgFilename } from './svgExport';
import type { PatternChecker } from './viewParts';

const surface = (view: PluginSurfaceDef['view']): PluginSurfaceDef => ({ id: 's', title: 'Surface', slot: 'app_page', view, data_file: 's.json' });
const answered = (content: Value = null): PluginToolResult => ({ plugin_id: 'p', tool: 't', reason: 'action', duration_ms: 1, outcome: 'ok', content, is_error: false });
const json = (value: unknown): Value => [{ type: 'text', text: JSON.stringify(value) }];
const field = (key: string, kind: PluginFormField['field'], extra: Partial<PluginFormField> = {}): PluginFormField => ({ key, label: key, field: kind, ...extra });
const action = (id: string, extra: Partial<PluginActionDef> = {}): PluginActionDef => ({ id, label: `Do ${id}`, tool: 't', open_arguments: true, ...extra });
const matches: PatternChecker = (pattern, flags, value) => Promise.resolve(new RegExp(`^(?:${pattern})$`, flags).test(value) ? 'match' : 'no_match');

function draw(data: PluginViewData, opts: {
  readonly runAction?: (id: string, args: Value) => Promise<PluginToolResult>;
  readonly actions?: readonly PluginActionDef[];
  readonly checkPattern?: PatternChecker;
  readonly listChoices?: (request: PluginChoiceRequest) => Promise<readonly { value: Value; label: string }[]>;
  readonly openSurface?: (id: string) => void;
} = {}): { readonly runAction: ReturnType<typeof vi.fn>; readonly container: HTMLElement } {
  const runAction = vi.fn(opts.runAction ?? ((): Promise<PluginToolResult> => Promise.resolve(answered())));
  const loadData = vi.fn(() => Promise.resolve(data));
  const { container } = render(
    <PluginViewRenderer
      surface={surface(data.kind)} actions={[]} declaredActions={opts.actions ?? [action('save'), action('go'), action('undo')]} confirmActions={false}
      host={{ loadData, runAction, ...(opts.listChoices ? { listChoices: opts.listChoices } : {}), ...(opts.openSurface ? { openSurface: opts.openSurface } : {}) }}
      checkPattern={opts.checkPattern ?? matches}
    />,
  );
  return { runAction, container };
}

describe('declared plugin views (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

  it('draws every field type, follows visible_when, and sends only the fields shown, checked first', async () => {
    const listChoices = vi.fn((request: PluginChoiceRequest) => Promise.resolve(
      request.kind === 'agent' ? [{ value: 'ag_1', label: 'Writer' }] : request.kind === 'definition_setting' ? [{ value: { kind: 'agent_model', agent_id: 'ag_1' }, label: 'Writer: model' }] : [],
    ));
    const form: PluginViewData = {
      kind: 'form', description: 'Edit the case.', values: { mode: 'quick' }, submit: { action: 'save', label: 'Save', arguments: { id: 'case-1' } },
      secondary: [{ action: 'go', label: 'Remove', tone: 'danger' }],
      fields: [
        field('mode', { type: 'select', segmented: true, options: [{ value: 'quick', label: 'Quick' }, { value: 'full', label: 'Full' }] }),
        field('prompt', { type: 'text', multiline: true, rows: 3, min_length: 2, compare_to: 'one\ntwo' }, { required: true, default_value: 'one\ntwo' }),
        field('depth', { type: 'number', integer: true, min: 1, max: 5 }, { visible_when: { key: 'mode', is_one_of: ['full'] }, required: true }),
        field('strict', { type: 'boolean' }, { default_value: true }),
        field('tags', { type: 'multi_select', options: [{ value: 'a', label: 'Alpha' }, { value: 'b', label: 'Beta' }], max_items: 1 }),
        field('model', { type: 'select', options: [{ value: 'm1', label: 'Model 1' }] }),
        field('agent', { type: 'agent', cli_only: true }),
        field('setting', { type: 'definition_setting' }),
        field('input', { type: 'invocation', agent_key: 'agent' }),
        field('cases', { type: 'list', max_items: 2, add_label: 'Add case', fields: [field('name', { type: 'text' }, { required: true })] }),
      ],
    };
    const { runAction } = draw(form, { listChoices });
    expect(await screen.findByTestId('plugin-view-form')).toBeTruthy();
    expect(screen.getByText('Edit the case.')).toBeTruthy();
    // Hidden until the field it names holds one of its values.
    expect(screen.queryByTestId('plugin-form-field-depth')).toBeNull();
    fireEvent.click(within(screen.getByTestId('plugin-form-field-mode')).getByText('Full'));
    expect(screen.getByTestId('plugin-form-field-depth')).toBeTruthy();
    // The changed lines against `compare_to`, as the user types.
    fireEvent.change(screen.getByTestId('plugin-form-field-prompt'), { target: { value: 'one\nthree' } });
    expect(screen.getByTestId('plugin-form-field-prompt-changes').textContent).toBe('- two+ three');
    expect(await screen.findByText('Writer')).toBeTruthy();
    expect(screen.getByText('Writer: model')).toBeTruthy();
    expect(screen.getByTestId('plugin-form-field-input').textContent).toBe('Nothing to choose here.');
    expect(listChoices).toHaveBeenCalledWith({ kind: 'agent', cliOnly: true });
    expect(listChoices).toHaveBeenCalledWith({ kind: 'invocation', agentId: null });
    // A list adds rows up to its cap, each with its own fields.
    fireEvent.click(screen.getByText('Add case'));
    fireEvent.click(screen.getByText('Add case'));
    expect(screen.getByTestId<HTMLButtonElement>('plugin-form-add-cases').disabled).toBe(true);
    fireEvent.click(screen.getByTestId('plugin-form-remove-cases-1'));
    // Every rule is checked before anything is sent.
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    expect((await screen.findByTestId('plugin-form-error-depth')).textContent).toBe('Fill this in.');
    expect(screen.getByTestId('plugin-form-error-cases[0].name').textContent).toBe('Fill this in.');
    expect(runAction).not.toHaveBeenCalled();
    fireEvent.change(screen.getByTestId('plugin-form-field-depth'), { target: { value: '2.5' } });
    expect(screen.getByTestId('plugin-form-error-depth').textContent).toBe('Enter a whole number.');
    fireEvent.change(screen.getByTestId('plugin-form-field-depth'), { target: { value: '3' } });
    fireEvent.change(screen.getByTestId('plugin-form-field-cases[0].name'), { target: { value: 'first' } });
    fireEvent.click(screen.getByLabelText('Alpha'));
    fireEvent.click(screen.getByLabelText('Beta'));
    expect(screen.getByTestId('plugin-form-error-tags').textContent).toBe('At most 1.');
    fireEvent.click(screen.getByLabelText('Beta'));
    fireEvent.change(screen.getByTestId('plugin-form-field-agent'), { target: { value: JSON.stringify('ag_1') } });
    fireEvent.change(screen.getByTestId('plugin-form-field-model'), { target: { value: 'm1' } });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledTimes(1); });
    expect(runAction).toHaveBeenCalledWith('save', {
      id: 'case-1', mode: 'full', prompt: 'one\nthree', depth: 3, strict: true, tags: ['a'], model: 'm1', agent: 'ag_1', setting: null, input: null, cases: [{ name: 'first' }],
    });
    // Back to the quick mode, the hidden field is neither checked nor sent.
    fireEvent.click(within(screen.getByTestId('plugin-form-field-mode')).getByText('Quick'));
    fireEvent.change(screen.getByTestId('plugin-form-field-model'), { target: { value: '' } });
    await waitFor(() => { expect(screen.getByTestId<HTMLButtonElement>('plugin-form-submit').disabled).toBe(false); });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledTimes(2); });
    expect(runAction.mock.calls[1]?.[1]).not.toHaveProperty('depth');
  });

  it('checks a pattern off the screen\'s thread: a match is sent, a miss says why, a cut check counts as no match', async () => {
    const form: PluginViewData = {
      kind: 'form', submit: { action: 'save' },
      fields: [field('slug', { type: 'text', pattern: '[a-z-]+', pattern_message: 'Lower case and dashes only.' }, { required: true })],
    };
    const checks: Array<'match' | 'no_match' | 'cut'> = ['no_match', 'cut', 'match'];
    const checkPattern = vi.fn<PatternChecker>(() => Promise.resolve(checks.shift() ?? 'match'));
    const { runAction } = draw(form, { checkPattern });
    fireEvent.change(await screen.findByTestId('plugin-form-field-slug'), { target: { value: 'Bad Slug' } });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    expect((await screen.findByTestId('plugin-form-error-slug')).textContent).toBe('Lower case and dashes only.');
    expect(checkPattern).toHaveBeenCalledWith('[a-z-]+', 'u', 'Bad Slug');
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(screen.getByTestId('plugin-form-error-slug').textContent).toBe('This rule could not be checked.'); });
    expect(runAction).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('save', { slug: 'Bad Slug' }); });
  });

  it('runs patterns in a worker it ends after 50 ms, then starts a new one', async () => {
    vi.useFakeTimers();
    const made: FakeWorker[] = [];
    class FakeWorker extends EventTarget {
      readonly hangs: boolean;
      readonly terminate = vi.fn();
      constructor(hangs: boolean) { super(); this.hangs = hangs; made.push(this); }
      postMessage(ask: { readonly id: number; readonly pattern: string; readonly flags: string; readonly value: string }): void {
        if (this.hangs) return;
        const matched = new RegExp(`^(?:${ask.pattern})$`, ask.flags).test(ask.value);
        queueMicrotask(() => { this.dispatchEvent(new MessageEvent('message', { data: { id: ask.id, matched } })); });
      }
    }
    const plan = [true, false];
    const spawn = vi.fn((): PatternWorker => new FakeWorker(plan.shift() ?? false));
    const check = createPatternChecker(spawn, 50);
    const cut = check('(a+)+$', 'u', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaab');
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });
    expect(await cut).toBe('cut');
    expect(made[0]?.terminate).toHaveBeenCalledTimes(1);
    expect(await check('[a-z]+', 'u', 'abc')).toBe('match');
    expect(await check('[a-z]+', 'u', 'ABC')).toBe('no_match');
    expect(spawn).toHaveBeenCalledTimes(2);
    // A worker that cannot start cuts every check.
    expect(await createPatternChecker(() => { throw new Error('no workers'); })('a', 'u', 'a')).toBe('cut');
  });

  it('draws a matrix: every score its own figure, never added or averaged, with figures, toggles and empty cells', async () => {
    const view: PluginViewData = {
      kind: 'matrix', corner_label: 'Case', empty_cell_text: 'Not run',
      columns: [{ id: 'v1', label: 'Version 1' }, { id: 'v2', label: 'Version 2', badges: [{ label: 'draft', tone: 'warning' }] }],
      rows: [{ id: 'c1', label: 'Case 1', notes: [{ title: 'Caution', text: 'Small sample.', tone: 'warning' }] }, { id: 'c2', label: 'Case 2' }],
      cells: [{
        row: 'c1', column: 'v1', status: { label: 'Done', tone: 'success' }, busy: true,
        scores: [{ label: 'Judge A', value: 4, out_of: 5, tone: 'success', reason: 'Clear.' }, { label: 'Judge B', value: 2, out_of: 5 }, { label: 'Pairwise', text: 'won' }],
        metrics: [{ label: 'Cost', value: 0.1, format: 'usd' }, { label: 'Tokens', value: 1200, format: 'tokens' }, { label: 'Time', missing_reason: 'not measured' }],
        text: '<img src=x onerror=alert(1)>', toggles: [{ label: 'Best', pressed: true, action: { action: 'go', arguments: { pick: 'c1/v1' } } }],
      }],
    };
    const { runAction } = draw(view);
    const cell = await screen.findByTestId('plugin-matrix-cell-c1-v1');
    const scores = within(cell).getAllByTestId('plugin-matrix-score').map((s) => s.textContent);
    expect(scores).toEqual(['Judge A 4 / 5Clear.', 'Judge B 2 / 5', 'Pairwise won']);
    // No sum (6 / 10), no mean (3 / 5) anywhere.
    expect(screen.getByTestId('plugin-view-matrix').textContent).not.toMatch(/6 \/ 10|3 \/ 5|\b3\b/);
    expect(cell.textContent).toContain('≈');
    expect(cell.textContent).toContain('1,200 tokens');
    expect(cell.textContent).toContain('—not measured');
    expect(screen.getAllByText('Not run')).toHaveLength(3);
    expect(screen.getByText('Small sample.')).toBeTruthy();
    expect(screen.getByRole('status', { name: 'Running' })).toBeTruthy();
    expect(cell.querySelector('img')).toBeNull();
    const toggle = screen.getByTestId('plugin-matrix-toggle-c1-v1-0');
    expect(toggle.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(toggle);
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('go', { pick: 'c1/v1' }); });
  });

  it('draws a stack of views, a folded section on demand, and hides the surface when it has no section', async () => {
    const view: PluginViewData = {
      kind: 'stack', sections: [
        { title: 'Summary', badge: { label: '3', tone: 'info' }, view: { kind: 'key_value', entries: [{ label: 'Notes', value: '3' }], format: 'tiles' }, actions: [{ action: 'go', label: 'Refresh' }] },
        { title: 'Details', collapsed: true, view: { kind: 'text', text: 'hidden at first' } },
      ],
    };
    draw(view);
    expect(await screen.findByText('Summary')).toBeTruthy();
    expect(screen.getByText('Notes')).toBeTruthy();
    expect(screen.getByTestId('plugin-call-go').textContent).toBe('Refresh');
    expect(screen.queryByText('hidden at first')).toBeNull();
    fireEvent.click(screen.getByTestId('plugin-stack-toggle-view/s1'));
    expect(screen.getByText('hidden at first')).toBeTruthy();
    cleanup();
    const { container } = draw({ kind: 'stack', sections: [] });
    await waitFor(() => { expect(container.innerHTML).toBe(''); });
  });

  it('presents an action\'s answer in a drawer, a dialog or inline, with its message, its Undo and the surface it opens', async () => {
    const table: PluginViewData = {
      kind: 'table', columns: ['Note'], rows: [['a.md'], ['b.md']],
      row_extras: [{ actions: [{ action: 'history' }, { action: 'graph' }] }, { open: { action: 'preview', arguments: { note: 'b.md' } } }],
    };
    const answers: Record<string, unknown> = {
      history: { view: { kind: 'trace', steps: [{ label: 'Edited' }] }, view_title: 'History of a.md', message: 'Read 1 change.', tone: 'success', undo: { action: 'undo', label: 'Undo it' } },
      graph: { view: { kind: 'matrix', columns: [], rows: [], cells: [{ row: 'x', column: 'y' }] } },
      preview: { view: { kind: 'text', text: 'Preview of b' }, open_surface: 'other' },
    };
    const openSurface = vi.fn();
    const actions = [action('history', { presents: 'drawer' }), action('graph', { presents: 'dialog' }), action('preview', { presents: 'inline' }), action('undo')];
    const { runAction } = draw(table, { actions, openSurface, runAction: (id) => Promise.resolve(answered(json(answers[id] ?? {}))) });
    fireEvent.click(await screen.findByTestId('plugin-call-history'));
    const drawer = await screen.findByTestId('plugin-answer-drawer');
    expect(within(drawer).getByText('History of a.md')).toBeTruthy();
    expect(within(drawer).getByText('Edited')).toBeTruthy();
    expect(screen.getByRole('status').textContent).toBe('Read 1 change.');
    fireEvent.click(screen.getByTestId('plugin-answer-undo'));
    await waitFor(() => { expect(runAction).toHaveBeenLastCalledWith('undo', {}); });
    fireEvent.click(within(drawer).getByRole('button', { name: /close/i }));
    // A view the host cannot read is not drawn: the dialog says so.
    fireEvent.click(screen.getByRole('button', { name: 'More actions for a.md' }));
    fireEvent.click(await screen.findByTestId('plugin-call-graph'));
    const dialog = await screen.findByTestId('plugin-answer-dialog');
    expect(within(dialog).getByText("This plugin's data can't be shown.")).toBeTruthy();
    fireEvent.keyDown(dialog, { key: 'Escape' });
    // Inline: under the row that was clicked, until hidden; and the surface it names is opened.
    fireEvent.click(screen.getByTestId('plugin-row-open-1'));
    const inline = await screen.findByTestId('plugin-inline-answer');
    expect(inline.textContent).toContain('Preview of b');
    expect(inline.closest('tr')?.previousElementSibling?.textContent).toContain('b.md');
    expect(runAction).toHaveBeenLastCalledWith('preview', { note: 'b.md' });
    expect(openSurface).toHaveBeenCalledWith('other');
    fireEvent.click(within(inline).getByText('Hide'));
    expect(screen.queryByTestId('plugin-inline-answer')).toBeNull();
  });

  it('moves a destructive first call into the action menu and asks before running it (review C6-8)', async () => {
    const view: PluginViewData = {
      kind: 'cards', cards: [{
        title: 'Draft',
        actions: [
          { action: 'go', label: 'Delete', tone: 'danger', confirm: { title: 'Delete the draft?', body: 'It cannot be restored.', confirm_label: 'Delete it', destructive: true } },
          { action: 'save', label: 'Inspect' },
        ],
      }],
    };
    const { runAction } = draw(view);
    // The non-destructive call becomes the visible button; the destructive first call sits in the menu.
    expect(await screen.findByTestId('plugin-call-save')).toBeTruthy();
    expect(screen.queryByTestId('plugin-call-go')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'More actions for Draft' }));
    fireEvent.click(await screen.findByTestId('plugin-call-go'));
    expect(screen.getByText('Delete the draft?')).toBeTruthy();
    expect(screen.getByText('It cannot be restored.')).toBeTruthy();
    expect(runAction).not.toHaveBeenCalled();
    expect(screen.getByTestId('plugin-action-confirm-run').textContent).toBe('Delete it');
    fireEvent.click(screen.getByTestId('plugin-action-confirm-run'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('go', {}); });
  });

  it('caps large drawn arrays and clamps multiline form rows (review C6-7)', async () => {
    const cardsView: PluginViewData = {
      kind: 'cards',
      cards: Array.from({ length: 205 }, (_, i) => ({ title: `Card ${String(i)}` })),
    };
    draw(cardsView);
    const cardsEl = await screen.findByTestId('plugin-view-cards');
    expect(cardsEl.children).toHaveLength(200);
    expect(screen.getByText('Showing 200 of 205')).toBeTruthy();
    cleanup();

    const stackView: PluginViewData = {
      kind: 'stack',
      sections: Array.from({ length: 105 }, (_, i) => ({ title: `Sec ${String(i)}`, view: { kind: 'text', text: 'x' } })),
    };
    draw(stackView);
    expect((await screen.findAllByTestId(/^plugin-stack-section-/)).length).toBe(100);
    expect(screen.getByText('Showing 100 of 105')).toBeTruthy();
    cleanup();

    const formView: PluginViewData = {
      kind: 'form',
      submit: { action: 'save' },
      fields: [field('notes', { type: 'text', multiline: true, rows: 999 })],
    };
    draw(formView);
    expect((await screen.findByTestId('plugin-form-field-notes')).getAttribute('rows')).toBe('24');
  });

  it('draws a form\'s inline answer once inside a stack (review C6-1)', async () => {
    const view: PluginViewData = {
      kind: 'stack', sections: [{ title: 'Draft', actions: [{ action: 'go', label: 'Check' }], view: { kind: 'form', submit: { action: 'save' }, fields: [field('t', { type: 'text' })] } }],
    };
    const actions = [action('save', { presents: 'inline' }), action('go', { presents: 'inline' })];
    draw(view, { actions, runAction: (id) => Promise.resolve(answered(json({ view: { kind: 'text', text: `answer of ${id}` } }))) });
    fireEvent.click(await screen.findByTestId('plugin-form-submit'));
    await waitFor(() => { expect(screen.getAllByTestId('plugin-inline-answer')).toHaveLength(1); });
    expect(screen.getByTestId('plugin-inline-answer').textContent).toContain('answer of save');
    fireEvent.click(screen.getByTestId('plugin-call-go'));
    await waitFor(() => { expect(screen.getByTestId('plugin-inline-answer').textContent).toContain('answer of go'); });
    expect(screen.getAllByTestId('plugin-inline-answer')).toHaveLength(1);
  });

  it('keeps a read-only list as it is, and still sends it (review C6-2)', async () => {
    const view: PluginViewData = {
      kind: 'form', submit: { action: 'save' }, values: { crit: [{ label: 'A' }] },
      fields: [field('crit', { type: 'list', fields: [field('label', { type: 'text' })] }, { read_only: true })],
    };
    const { runAction } = draw(view);
    const input = await screen.findByTestId('plugin-form-field-crit[0].label');
    expect(input.hasAttribute('readonly')).toBe(true);
    expect(screen.getByTestId<HTMLButtonElement>('plugin-form-add-crit').disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'EDITED' } });
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('save', { crit: [{ label: 'A' }] }); });
  });

  it('shows a deep answer as a view it cannot show, and reads the data again (review C6-3)', async () => {
    const n = 200_000;
    const deep: Value = [{ type: 'text', text: `{"message":"Done.","view":${'['.repeat(n)}${']'.repeat(n)}}` }];
    const loadData = vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'cards', cards: [{ title: 'Note', actions: [{ action: 'graph' }] }] }));
    render(<PluginViewRenderer surface={surface('cards')} actions={[]} declaredActions={[action('graph', { presents: 'dialog' })]} confirmActions={false} host={{ loadData, runAction: () => Promise.resolve(answered(deep)) }} checkPattern={matches} />);
    fireEvent.click(await screen.findByTestId('plugin-call-graph'));
    expect(within(await screen.findByTestId('plugin-answer-dialog')).getByText("This plugin's data can't be shown.")).toBeTruthy();
    expect(screen.getByRole('status').textContent).toBe('Do graph finished.');
    await waitFor(() => { expect(loadData).toHaveBeenCalledTimes(2); });
  });

  it('starts and sends fields keyed like Object.prototype members as any other (review C6-5)', async () => {
    const view: PluginViewData = {
      kind: 'form', submit: { action: 'save' },
      fields: [field('constructor', { type: 'text' }), field('toString', { type: 'boolean' }), field('__proto__', { type: 'text' }, { default_value: 'p' })],
    };
    const { runAction } = draw(view);
    fireEvent.click(await screen.findByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledTimes(1); });
    const sent: unknown = runAction.mock.calls[0]?.[1];
    expect(Object.entries(typeof sent === 'object' && sent !== null ? sent : {})).toEqual([['constructor', ''], ['toString', false], ['__proto__', 'p']]);
  });

  it('hides a field whose controlling field is hidden, and does not send it (review C6-6)', async () => {
    const options = (...values: string[]): { value: string; label: string }[] => values.map((v) => ({ value: v, label: v }));
    const view: PluginViewData = {
      kind: 'form', submit: { action: 'save' }, values: { mode: 'b', sub: 'x' },
      fields: [
        field('mode', { type: 'select', options: options('a', 'b') }),
        field('sub', { type: 'select', options: options('x', 'y') }, { visible_when: { key: 'mode', is_one_of: ['a'] } }),
        field('detail', { type: 'text' }, { visible_when: { key: 'sub', is_one_of: ['x'] } }),
      ],
    };
    const { runAction } = draw(view);
    expect(await screen.findByTestId('plugin-form-field-mode')).toBeTruthy();
    expect(screen.queryByTestId('plugin-form-field-detail')).toBeNull();
    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('save', { mode: 'b' }); });
    fireEvent.change(screen.getByTestId('plugin-form-field-mode'), { target: { value: 'a' } });
    expect(screen.getByTestId('plugin-form-field-detail')).toBeTruthy();
  });

  it('never turns a plugin string into HTML, markdown, a link or a colour', async () => {
    const evil = '<a href="https://x.test" style="color:red">**bold**</a> javascript:alert(1) #ff0000';
    const view: PluginViewData = {
      kind: 'stack', sections: [
        { title: evil, view: { kind: 'table', columns: [evil], rows: [[evil, 'https://x.test']], column_formats: [{ format: 'mono', truncate: true }], row_extras: [{ note: evil, badges: [{ label: evil }] }] } },
        { view: { kind: 'text', text: evil, title: evil, tone: 'danger' } },
        { view: { kind: 'graph', summary: evil, nodes: [{ id: 'a', label: evil, subtitle: evil }], edges: [] } },
        { view: { kind: 'form', submit: { action: 'save', label: evil }, fields: [field('f', { type: 'text', compare_to: evil }, { label: evil, help: evil, default_value: evil })] } },
      ],
    };
    const { container } = draw(view);
    await screen.findByTestId('plugin-view-stack');
    expect(container.querySelector('a, img, strong, b, script, iframe')).toBeNull();
    expect(container.querySelector('[style*="red"], [style*="ff0000"], [href]')).toBeNull();
    expect(container.textContent).toContain('**bold**');
  });

  it('FormView pre-encodes non-string picker choices once and avoids JSON.stringify on rapid changes (PERF-013)', async () => {
    const objectChoiceA: Value = { kind: 'agent_model', agent_id: 'ag_1', layer: 1 };
    const objectChoiceB: Value = { kind: 'agent_model', agent_id: 'ag_2', enabled: true };
    const listChoices = vi.fn(() => Promise.resolve([
      { value: objectChoiceA, label: 'Agent 1 model' },
      { value: objectChoiceB, label: 'Agent 2 model' },
      { value: 42, label: 'Numeric option' },
      { value: true, label: 'Boolean option' },
    ]));
    const form: PluginViewData = {
      kind: 'form',
      submit: { action: 'save' },
      values: { note: 'initial', setting: objectChoiceA },
      fields: [
        field('note', { type: 'text' }),
        field('setting', { type: 'definition_setting' }),
      ],
    };

    const { runAction } = draw(form, { listChoices });
    expect(await screen.findByText('Agent 1 model')).toBeTruthy();

    const select = screen.getByTestId<HTMLSelectElement>('plugin-form-field-setting');
    expect(select.value).toBe(JSON.stringify(objectChoiceA));

    // After choices load, rapid typing and picker changes perform 0 JSON.stringify calls.
    const stringifySpy = vi.spyOn(JSON, 'stringify');
    const noteInput = screen.getByTestId('plugin-form-field-note');
    for (let i = 0; i < 10; i += 1) {
      fireEvent.change(noteInput, { target: { value: `typed-${String(i)}` } });
    }
    const targetOptionValue = Array.from(select.options).find((o) => o.textContent === 'Agent 2 model')?.value ?? '';
    expect(targetOptionValue).not.toBe('');
    fireEvent.change(select, { target: { value: targetOptionValue } });
    expect(stringifySpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('plugin-form-submit'));
    await waitFor(() => {
      expect(runAction).toHaveBeenCalledWith('save', {
        note: 'typed-9',
        setting: objectChoiceB,
      });
    });
  });

  it('FormView preserves edits on structurally identical data updates and resets on changed values without JSON.stringify (PERF-013)', () => {
    const makeFormData = (initialNote: string): Extract<PluginViewData, { kind: 'form' }> => ({
      kind: 'form',
      submit: { action: 'save' },
      values: { note: initialNote },
      fields: [field('note', { type: 'text' })],
    });

    const stringifySpy = vi.spyOn(JSON, 'stringify');
    const { rerender } = render(<FormView data={makeFormData('start')} place="view" />);
    const input = screen.getByTestId<HTMLInputElement>('plugin-form-field-note');
    fireEvent.change(input, { target: { value: 'edited by user' } });
    expect(input.value).toBe('edited by user');

    // New object reference with identical fields & values keeps in-progress edits.
    rerender(<FormView data={makeFormData('start')} place="view" />);
    expect(screen.getByTestId<HTMLInputElement>('plugin-form-field-note').value).toBe('edited by user');

    // Structurally different values resets the form cleanly.
    rerender(<FormView data={makeFormData('server-updated')} place="view" />);
    expect(screen.getByTestId<HTMLInputElement>('plugin-form-field-note').value).toBe('server-updated');

    expect(stringifySpy).not.toHaveBeenCalled();
  });

  it('MatrixView indexes cells via nested Map without JSON.stringify or delimiter collisions (PERF-013)', () => {
    const data: Extract<PluginViewData, { kind: 'matrix' }> = {
      kind: 'matrix',
      empty_cell_text: 'Empty',
      rows: [
        { id: 'a,b', label: 'Row a,b' },
        { id: 'a', label: 'Row a' },
        { id: 'x\0y', label: 'Row x\\0y' },
        { id: 'x', label: 'Row x' },
      ],
      columns: [
        { id: 'c', label: 'Col c' },
        { id: 'b,c', label: 'Col b,c' },
        { id: 'z', label: 'Col z' },
        { id: 'y\0z', label: 'Col y\\0z' },
      ],
      cells: [
        { row: 'a,b', column: 'c', text: 'cell-ab-c' },
        { row: 'a', column: 'b,c', text: 'cell-a-bc' },
        { row: 'x\0y', column: 'z', text: 'cell-xy-z' },
        { row: 'x', column: 'y\0z', text: 'cell-x-yz' },
      ],
    };

    const stringifySpy = vi.spyOn(JSON, 'stringify');
    const { rerender } = render(<MatrixView data={data} place="matrix" />);
    rerender(<MatrixView data={{ ...data }} place="matrix" />);

    expect(stringifySpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('plugin-matrix-cell-a,b-c').textContent).toBe('cell-ab-c');
    expect(screen.getByTestId('plugin-matrix-cell-a-b,c').textContent).toBe('cell-a-bc');
    expect(screen.getByTestId('plugin-matrix-cell-x\0y-z').textContent).toBe('cell-xy-z');
    expect(screen.getByTestId('plugin-matrix-cell-x-y\0z').textContent).toBe('cell-x-yz');
    expect(screen.getAllByText('Empty')).toHaveLength(12);
  });

  it('draws interactive GraphView with clustered hulls, search, group filters, zoom, hover tooltip, click-open, and Graph|List toggle', async () => {
    const view: PluginViewData = {
      kind: 'graph',
      layout: 'clustered',
      summary: '3 nodes · 2 edges',
      nodes: [
        {
          id: 'core', label: 'Core Engine', subtitle: 'src/core.rs', group: 0, group_label: 'Engine',
          weight: 0.95, metrics: 'PR 0.42 · C=6', badge: { label: 'Hub', tone: 'info' }, tone: 'info',
          open: { action: 'inspect', arguments: { id: 'core' } },
        },
        { id: 'leaf', label: 'Leaf Util', subtitle: 'src/leaf.rs', group: 0, weight: 0.2 },
        { id: 'view', label: 'Graph UI', subtitle: 'src/view.tsx', group: 1, group_label: 'UI', weight: 0.7, tone: 'success' },
      ],
      edges: [
        { from: 'core', to: 'leaf', label: 'imports', kind: 'imports', confidence: 'extracted', weight: 1.5 },
        { from: 'view', to: 'core', label: 'bridge', kind: 'bridge', confidence: 'inferred', emphasis: true },
      ],
    };
    const { runAction } = draw(view, { actions: [action('inspect', { presents: 'drawer' })] });
    expect(await screen.findByTestId('plugin-graph-svg')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-cluster-0')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-cluster-1')).toBeTruthy();

    // Hovering a node surfaces the tooltip with subtitle, metrics, and neighbor counts.
    fireEvent.mouseEnter(screen.getByTestId('plugin-graph-node-core'));
    const tooltip = screen.getByTestId('plugin-graph-tooltip');
    expect(tooltip.textContent).toContain('Core Engine');
    expect(tooltip.textContent).toContain('src/core.rs');
    expect(tooltip.textContent).toContain('PR 0.42 · C=6');
    expect(tooltip.textContent).toContain('1 in · 1 out');

    // Zoom controls update zoom percentage; Fit preserves filters while Reset clears search, groups, and zoom.
    const initialZoom = screen.getByTestId('plugin-graph-zoom-pct').textContent;
    fireEvent.change(screen.getByTestId('plugin-graph-search'), { target: { value: 'Leaf' } });
    expect(screen.getByTestId('plugin-graph-match-count').textContent).toBe('1 matching');
    fireEvent.click(screen.getByTestId('plugin-graph-zoom-in'));
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).not.toBe(initialZoom);
    fireEvent.click(screen.getByTestId('plugin-graph-zoom-fit'));
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).toBe(initialZoom);
    expect(screen.getByTestId<HTMLInputElement>('plugin-graph-search').value).toBe('Leaf');

    fireEvent.click(screen.getByTestId('plugin-graph-group-1'));
    expect(screen.queryByTestId('plugin-graph-node-core')).toBeNull();
    expect(screen.getByTestId('plugin-graph-node-view')).toBeTruthy();

    fireEvent.click(screen.getByTestId('plugin-graph-zoom-reset'));
    expect(screen.getByTestId<HTMLInputElement>('plugin-graph-search').value).toBe('');
    expect(screen.getByTestId('plugin-graph-node-core')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).toBe(initialZoom);

    // Clicking a node with `open` dispatches its action.
    fireEvent.click(screen.getByTestId('plugin-graph-node-core'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('inspect', { id: 'core' }); });
    await screen.findByRole('status');

    // Accessible segmented toggle switches cleanly to List mode.
    fireEvent.click(screen.getByTestId('plugin-graph-mode-list'));
    expect(screen.getByTestId('plugin-graph-list')).toBeTruthy();
    expect(screen.getByTestId('plugin-node-open-core')).toBeTruthy();
  });

  it('keeps identical group color tokens across legend chips, cluster hulls, and nodes for non-contiguous and filtered groups', async () => {
    const view: PluginViewData = {
      kind: 'graph',
      layout: 'clustered',
      nodes: [
        { id: 'n2', label: 'Two', group: 2, group_label: 'Group Two' },
        { id: 'n7', label: 'Seven', group: 7, group_label: 'Group Seven' },
      ],
      edges: [{ from: 'n2', to: 'n7' }],
    };
    draw(view);
    expect(await screen.findByTestId('plugin-graph-svg')).toBeTruthy();

    const readToken = (groupId: number): { readonly chip: string; readonly hull: string | null; readonly node: string | null } => {
      const chipDot = screen.getByTestId(`plugin-graph-group-${String(groupId)}`).querySelector('span[aria-hidden="true"]');
      const hullRect = screen.getByTestId(`plugin-graph-cluster-${String(groupId)}`).querySelector('rect');
      const nodeCircles = screen.getByTestId(`plugin-graph-node-n${String(groupId)}`).querySelectorAll('circle');
      return {
        chip: chipDot instanceof HTMLElement ? chipDot.style.backgroundColor : '',
        hull: hullRect?.getAttribute('stroke') ?? null,
        node: nodeCircles[0]?.getAttribute('stroke') ?? null,
      };
    };

    expect(readToken(2)).toEqual({ chip: 'var(--avatar-2)', hull: 'var(--avatar-2)', node: 'var(--avatar-2)' });
    expect(readToken(7)).toEqual({ chip: 'var(--avatar-7)', hull: 'var(--avatar-7)', node: 'var(--avatar-7)' });

    // Filtering down to group 7 alone keeps group 7's hull and node pinned to --avatar-7 (never jumping to --avatar-0).
    fireEvent.click(screen.getByTestId('plugin-graph-group-7'));
    expect(readToken(7)).toEqual({ chip: 'var(--avatar-7)', hull: 'var(--avatar-7)', node: 'var(--avatar-7)' });
  });

  it('draws ChartView for scatter (with frontier & log scale), grouped_bar, stacked_bar, and sparkline', async () => {
    const scatter: PluginViewData = {
      kind: 'chart', chart_type: 'scatter', title: 'Quality vs Tokens', subtitle: 'Upper-left is optimal',
      x_label: 'Tokens', y_label: 'Pass rate', x_scale: 'log',
      series: [
        {
          id: 'pareto', label: 'Pareto', tone: 'success', frontier: true,
          points: [
            { id: 'v1', label: 'Baseline', x: 500, y: 0.72, size: 0.6, detail: '72% pass', open: { action: 'go', arguments: { arm: 'v1' } } },
            { id: 'v2', label: 'Candidate', x: 1200, y: 0.94, size: 1.0, badge: 'Optimal', detail: '94% pass' },
          ],
        },
        {
          id: 'dom', label: 'Dominated', tone: 'neutral', frontier: false,
          points: [{ id: 'v3', label: 'Heavy', x: 4000, y: 0.8 }],
        },
      ],
    };
    const { runAction } = draw(scatter);
    expect(await screen.findByTestId('plugin-chart-svg')).toBeTruthy();
    expect(screen.getByTestId('plugin-chart-frontier-pareto')).toBeTruthy();
    expect(screen.getByTestId('plugin-chart-legend')).toBeTruthy();

    fireEvent.mouseEnter(screen.getByTestId('plugin-chart-point-pareto-v1'));
    expect(screen.getByTestId('plugin-chart-tooltip').textContent).toContain('Baseline');
    expect(screen.getByTestId('plugin-chart-tooltip').textContent).toContain('72% pass');

    fireEvent.click(screen.getByTestId('plugin-chart-point-pareto-v1'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('go', { arm: 'v1' }); });

    // Legend chip hides a series cleanly.
    fireEvent.click(screen.getByTestId('plugin-chart-series-dom'));
    expect(screen.queryByTestId('plugin-chart-point-dom-v3')).toBeNull();
    cleanup();

    // Grouped bar, stacked bar, sparkline, and empty state all render cleanly.
    for (const chartType of ['grouped_bar', 'stacked_bar', 'sparkline'] as const) {
      draw({
        kind: 'chart', chart_type: chartType, title: chartType,
        series: [{ id: 's1', label: 'A', points: [{ id: 'p1', label: 'Accuracy', group: 'Accuracy', x: 0, y: 4 }, { id: 'p2', label: 'Style', group: 'Style', x: 1, y: 5 }] }],
      });
      expect((await screen.findByTestId('plugin-view-chart')).getAttribute('data-chart-type')).toBe(chartType);
      expect(screen.getByTestId('plugin-chart-point-s1-p1')).toBeTruthy();
      cleanup();
    }

    draw({ kind: 'chart', chart_type: 'sparkline', series: [], empty_text: 'No history yet.' });
    expect((await screen.findByTestId('plugin-view-chart')).textContent).toBe('No history yet.');
  });

  it('draws additive MatrixView quick-filters, heat tint, inline meter, and delta chips', async () => {
    const view: PluginViewData = {
      kind: 'matrix', corner_label: 'Case',
      filters: [
        { id: 'regressed', label: 'Regressed', row_ids: ['c2', 'c2', 'stale_row'] },
        { id: 'empty_filter', label: 'Errors', row_ids: [] },
      ],
      columns: [{ id: 'v1', label: 'Variant 1' }],
      rows: [{ id: 'c1', label: 'Passing Case' }, { id: 'c2', label: 'Regressed Case' }],
      cells: [
        {
          row: 'c1', column: 'v1', status: { label: 'Pass', tone: 'success' },
          heat: 0.9, meter: { value: 9, max: 10, label: '9 / 10', tone: 'success' },
          delta: { label: '+15%', tone: 'success' },
        },
        {
          row: 'c2', column: 'v1', status: { label: 'Fail', tone: 'danger' },
          heat: 0.25, delta: { label: '-20%', tone: 'danger' },
        },
      ],
    };
    draw(view);
    expect(await screen.findByTestId('plugin-matrix-filters')).toBeTruthy();
    // Deduplicates and ignores stale row IDs in filter pill counts.
    expect(screen.getByTestId('plugin-matrix-filter-regressed').textContent).toBe('Regressed1');
    expect(screen.getByTestId('plugin-matrix-meter-c1-v1').textContent).toContain('90%');
    expect(screen.getByTestId('plugin-matrix-delta-c1-v1').textContent).toBe('+15%');
    const c1Cell = screen.getByTestId('plugin-matrix-cell-c1-v1').closest('td');
    expect(c1Cell?.getAttribute('data-heat')).toBe('90');
    expect(matrixCellHeatStyle(view.cells[0])).toEqual({
      backgroundColor: 'color-mix(in oklab, var(--status-success) 18%, transparent)',
    });

    fireEvent.click(screen.getByTestId('plugin-matrix-filter-regressed'));
    expect(screen.queryByTestId('plugin-matrix-cell-c1-v1')).toBeNull();
    expect(screen.getByTestId('plugin-matrix-cell-c2-v1')).toBeTruthy();

    fireEvent.click(screen.getByTestId('plugin-matrix-filter-empty_filter'));
    expect(screen.getByText('No row matches.')).toBeTruthy();

    fireEvent.click(screen.getByTestId('plugin-matrix-filter-all'));
    expect(screen.getByTestId('plugin-matrix-cell-c1-v1')).toBeTruthy();
  });

  it('maintains a drawer navigation history stack with Back and reloads on host.refreshTick', async () => {
    const rootGraph: PluginViewData = {
      kind: 'graph',
      nodes: [{ id: 'a', label: 'Node A', open: { action: 'drill', arguments: { id: 'a' } } }],
      edges: [],
    };
    const drawerA: PluginViewData = {
      kind: 'graph',
      nodes: [{ id: 'b', label: 'Node B', open: { action: 'drill', arguments: { id: 'b' } } }],
      edges: [],
    };
    const drawerB: PluginViewData = {
      kind: 'graph',
      nodes: [{ id: 'c', label: 'Leaf C' }],
      edges: [],
    };
    let reads = 0;
    const loadData = vi.fn(() => Promise.resolve<PluginViewData>({ ...rootGraph, summary: `read ${String(++reads)}` }));
    const runAction = vi.fn((_id: string, args: Value) => {
      const target = typeof args === 'object' && args !== null && !Array.isArray(args) ? args['id'] : null;
      if (target === 'a') return Promise.resolve(answered(json({ view_title: 'Detail A', view: drawerA })));
      return Promise.resolve(answered(json({ view_title: 'Detail B', view: drawerB })));
    });
    const hostBase = { loadData, runAction };
    const { rerender } = render(
      <PluginViewRenderer
        surface={surface('graph')} actions={[]} declaredActions={[action('drill', { presents: 'drawer' })]}
        confirmActions={false} host={{ ...hostBase, refreshTick: 0 }} checkPattern={matches}
      />,
    );
    expect(await screen.findByText('read 1')).toBeTruthy();

    // First hop opens drawer without a Back button; typing in its search stays scoped to Drawer A.
    fireEvent.click(screen.getByTestId('plugin-graph-node-a'));
    const drawer = await screen.findByTestId('plugin-answer-drawer');
    expect(within(drawer).getByText('Detail A')).toBeTruthy();
    expect(screen.queryByTestId('plugin-answer-drawer-back')).toBeNull();
    fireEvent.change(within(drawer).getByTestId('plugin-graph-search'), { target: { value: 'Node B' } });
    expect(within(drawer).getByTestId<HTMLInputElement>('plugin-graph-search').value).toBe('Node B');

    // Second hop inside drawer pushes onto history stack, mounts fresh GraphView (empty search), and shows Back.
    fireEvent.click(within(drawer).getByTestId('plugin-graph-node-b'));
    await waitFor(() => { expect(within(drawer).getByText('Detail B')).toBeTruthy(); });
    expect(within(drawer).getByTestId('plugin-graph-node-c')).toBeTruthy();
    expect(within(drawer).getByTestId<HTMLInputElement>('plugin-graph-search').value).toBe('');
    expect(screen.getByTestId('plugin-answer-drawer-back')).toBeTruthy();

    // Clicking Back pops back to Detail A cleanly without carrying Drawer B state.
    fireEvent.click(screen.getByTestId('plugin-answer-drawer-back'));
    expect(within(drawer).getByText('Detail A')).toBeTruthy();
    expect(within(drawer).getByTestId<HTMLInputElement>('plugin-graph-search').value).toBe('');
    expect(screen.queryByTestId('plugin-answer-drawer-back')).toBeNull();

    // Bumping host.refreshTick reloads surface data.
    const readsBeforeTick = loadData.mock.calls.length;
    rerender(
      <PluginViewRenderer
        surface={surface('graph')} actions={[]} declaredActions={[action('drill', { presents: 'drawer' })]}
        confirmActions={false} host={{ ...hostBase, refreshTick: 1 }} checkPattern={matches}
      />,
    );
    await waitFor(() => { expect(loadData.mock.calls.length).toBeGreaterThan(readsBeforeTick); });
  });

  it('GraphView renders dynamic edge-kind/confidence filters, focus double-halo & Center focus, keyboard zoom guards, and minimap (>=18 nodes)', async () => {
    const manyNodes = Array.from({ length: 18 }, (_, i) => ({
      id: `n${String(i)}`,
      label: `Node ${String(i)}`,
      group: i % 3,
      group_label: `Cluster ${String(i % 3)}`,
      weight: i === 0 ? 1 : 0.2,
    }));
    const view: PluginViewData = {
      kind: 'graph',
      focus: 'n0',
      layout: 'radial',
      nodes: manyNodes,
      edges: [
        { from: 'n0', to: 'n1', kind: 'imports', confidence: 'extracted' },
        { from: 'n1', to: 'n0', kind: 'cycle', confidence: 'extracted' },
        { from: 'n0', to: 'n2', kind: 'bridge', confidence: 'ambiguous' },
      ],
    };
    draw(view);
    expect(await screen.findByTestId('plugin-graph-svg')).toBeTruthy();

    // Focus node double-halo and Center focus button present.
    expect(screen.getByTestId('plugin-graph-focus-halo')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-center-focus')).toBeTruthy();

    // Minimap renders for >= 18 nodes and clicking it recenters pan without error.
    const minimap = screen.getByTestId('plugin-graph-minimap');
    expect(minimap).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-minimap-viewport')).toBeTruthy();
    const miniSvg = screen.getByTestId('plugin-graph-minimap-svg');
    vi.spyOn(miniSvg, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, left: 0, top: 0, right: 144, bottom: 96, width: 144, height: 96, toJSON: () => ({}),
    });
    const zoomGroupBefore = screen.getByTestId('plugin-graph-svg').querySelector('g[transform]')?.getAttribute('transform');
    fireEvent.click(miniSvg, { clientX: 120, clientY: 80 });
    const zoomGroupAfterMini = screen.getByTestId('plugin-graph-svg').querySelector('g[transform]')?.getAttribute('transform');
    expect(zoomGroupAfterMini).not.toBe(zoomGroupBefore);

    // Center focus recenters transform; keyboard zoom works on canvas, ignores modifier keys and editable inputs.
    fireEvent.click(screen.getByTestId('plugin-graph-center-focus'));
    const zoomAfterCenter = screen.getByTestId('plugin-graph-zoom-pct').textContent;
    const canvas = screen.getByTestId('plugin-graph-canvas');
    fireEvent.keyDown(canvas, { key: '+', metaKey: true });
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).toBe(zoomAfterCenter);
    fireEvent.keyDown(canvas, { key: '+' });
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).not.toBe(zoomAfterCenter);
    const zoomBeforeTyping = screen.getByTestId('plugin-graph-zoom-pct').textContent;
    const searchInput = screen.getByTestId('plugin-graph-search');
    fireEvent.keyDown(searchInput, { key: '+' });
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).toBe(zoomBeforeTyping);

    // Dynamic edge-kind and edge-confidence filters hide/show matching edges; All edges restores without wiping zoom, and Reset restores all.
    expect(screen.getByTestId('plugin-graph-edge-kind-filters')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-edge-confidence-filters')).toBeTruthy();
    expect(screen.queryByTestId('plugin-graph-edges-all')).toBeNull();
    expect(screen.getByTestId('plugin-graph-edge-2')).toBeTruthy();
    fireEvent.click(screen.getByTestId('plugin-graph-edge-confidence-ambiguous'));
    expect(screen.queryByTestId('plugin-graph-edge-2')).toBeNull();
    fireEvent.click(screen.getByTestId('plugin-graph-edge-kind-cycle'));
    expect(screen.queryByTestId('plugin-graph-edge-1')).toBeNull();
    expect(screen.getByTestId('plugin-graph-edge-0')).toBeTruthy();
    fireEvent.click(screen.getByTestId('plugin-graph-edges-all'));
    expect(screen.getByTestId('plugin-graph-edge-1')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-edge-2')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-zoom-pct').textContent).toBe(zoomBeforeTyping);

    fireEvent.click(screen.getByTestId('plugin-graph-edge-kind-cycle'));
    expect(screen.queryByTestId('plugin-graph-edge-1')).toBeNull();
    fireEvent.click(screen.getByTestId('plugin-graph-zoom-reset'));
    expect(screen.getByTestId('plugin-graph-edge-1')).toBeTruthy();
    expect(screen.getByTestId('plugin-graph-edge-2')).toBeTruthy();
  });

  it('ChartView draws scatter hover crosshair & value pills, sparkline color-mix area, and handles single-point & all-zero ranges cleanly', async () => {
    draw({
      kind: 'chart', chart_type: 'scatter', title: 'Zero & Crosshair', x_label: 'Cost', y_label: 'Score',
      series: [{ id: 'z', label: 'Flat', points: [{ id: 'p0', label: 'Zero', x: 0, y: 0 }] }],
    });
    expect(await screen.findByTestId('plugin-chart-svg')).toBeTruthy();
    expect(screen.queryByTestId('plugin-chart-crosshair')).toBeNull();
    fireEvent.mouseEnter(screen.getByTestId('plugin-chart-point-z-p0'));
    expect(screen.getByTestId('plugin-chart-crosshair')).toBeTruthy();
    expect(screen.getByTestId('plugin-chart-tooltip-values').textContent).toContain('Cost: 0');
    expect(screen.getByTestId('plugin-chart-tooltip-values').textContent).toContain('Score: 0');
    expect(screen.getByTestId('plugin-chart-svg').innerHTML).not.toContain('NaN');
    cleanup();

    // Multi-point sparkline uses semantic color-mix area fill; single-point sparkline renders without NaN.
    draw({
      kind: 'chart', chart_type: 'sparkline', title: 'Trend',
      series: [{ id: 'tr', label: 'Pass rate', tone: 'success', points: [{ id: 'r1', label: 'R1', x: 1, y: 0.5 }, { id: 'r2', label: 'R2', x: 2, y: 0.9 }] }],
    });
    const area = await screen.findByTestId('plugin-chart-sparkline-area-tr');
    expect(area.getAttribute('fill')).toBe('color-mix(in oklab, var(--status-success) 16%, transparent)');
    cleanup();

    draw({
      kind: 'chart', chart_type: 'sparkline', title: 'Single Point',
      series: [{ id: 'one', label: 'Single', points: [{ id: 'r1', label: 'Only', x: 0, y: 0 }] }],
    });
    expect(await screen.findByTestId('plugin-chart-point-one-r1')).toBeTruthy();
    expect(screen.getByTestId('plugin-chart-svg').innerHTML).not.toContain('NaN');
  });

  it('GraphView pins leaf node details on click/keyboard and exports standalone themed SVG without mutating live DOM', async () => {
    const view: PluginViewData = {
      kind: 'graph',
      summary: 'Subsystem Graph',
      nodes: [
        {
          id: 'leaf', label: 'Leaf Helper', subtitle: 'src/util/leaf.rs',
          metrics: 'fan-in 1 · LOC 42', badge: { label: 'Leaf', tone: 'info' },
          group: 0, group_label: 'Utilities', tone: 'info',
        },
        {
          id: 'hub', label: 'Hub Node', subtitle: 'src/hub.rs',
          open: { action: 'inspect', arguments: { id: 'hub' } },
        },
      ],
      edges: [{ from: 'hub', to: 'leaf', label: 'calls' }],
    };
    const { runAction } = draw(view, { actions: [action('inspect', { presents: 'drawer' })] });
    const svg = await screen.findByTestId('plugin-graph-svg');
    const leafNode = screen.getByTestId('plugin-graph-node-leaf');
    const hubNode = screen.getByTestId('plugin-graph-node-hub');

    expect(leafNode.getAttribute('role')).toBe('button');
    expect(leafNode.getAttribute('tabindex')).toBe('0');
    expect(leafNode.getAttribute('aria-pressed')).toBe('false');
    expect(screen.queryByTestId('plugin-graph-pinned-node')).toBeNull();

    // Clicking a leaf node without `open` pins its full detail bar without invoking actions.
    fireEvent.click(leafNode);
    expect(runAction).not.toHaveBeenCalled();
    expect(leafNode.getAttribute('aria-pressed')).toBe('true');
    const pinned = screen.getByTestId('plugin-graph-pinned-node');
    expect(pinned.textContent).toContain('Leaf Helper');
    expect(pinned.textContent).toContain('src/util/leaf.rs');
    expect(pinned.textContent).toContain('fan-in 1 · LOC 42');
    expect(pinned.textContent).toContain('Leaf');
    expect(pinned.textContent).toContain('1 in · 0 out');
    expect(pinned.textContent).toContain('Utilities');

    // Dismissing unpins; keyboard Enter re-pins; Space toggles off; Enter on openable node dispatches action.
    fireEvent.click(screen.getByTestId('plugin-graph-pinned-close'));
    expect(screen.queryByTestId('plugin-graph-pinned-node')).toBeNull();
    fireEvent.keyDown(leafNode, { key: 'Enter' });
    expect(screen.getByTestId('plugin-graph-pinned-node')).toBeTruthy();
    fireEvent.keyDown(leafNode, { key: ' ' });
    expect(screen.queryByTestId('plugin-graph-pinned-node')).toBeNull();
    fireEvent.keyDown(hubNode, { key: 'Enter' });
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('inspect', { id: 'hub' }); });

    // Export SVG serializes computed theme tokens into :root and presentation attrs and downloads Blob.
    document.documentElement.style.setProperty('--canvas', 'oklch(0.18 0.01 250)');
    document.documentElement.style.setProperty('--card', 'oklch(0.22 0.01 250)');
    const capturedBlobs: Blob[] = [];
    const createUrl = vi.spyOn(URL, 'createObjectURL').mockImplementation((obj: Blob | MediaSource): string => {
      if (obj instanceof Blob) capturedBlobs.push(obj);
      return 'blob:svg-export-graph';
    });
    const revokeUrl = vi.spyOn(URL, 'revokeObjectURL').mockImplementation((): void => {});
    try {
      fireEvent.click(screen.getByTestId('plugin-graph-export-svg'));
      expect(createUrl).toHaveBeenCalledTimes(1);
      expect(revokeUrl).toHaveBeenCalledWith('blob:svg-export-graph');
      expect(capturedBlobs).toHaveLength(1);
      expect(svg.querySelector('rect[data-export-bg="true"]')).toBeNull();

      const serialized = await capturedBlobs[0]?.text();
      expect(serialized).toContain('<?xml version="1.0" encoding="UTF-8"?>');
      expect(serialized).toContain('xmlns="http://www.w3.org/2000/svg"');
      expect(serialized).toContain('<title>Subsystem Graph</title>');
      expect(serialized).toContain('--canvas: oklch(0.18 0.01 250);');
      expect(serialized).toContain('data-export-bg="true"');
      expect(serialized).toContain('fill="oklch(0.22 0.01 250)"');
      expect(sanitizeSvgFilename('Subsystem Graph / v2', 'graph')).toBe('prometheon-subsystem-graph-v2.svg');
    } finally {
      createUrl.mockRestore();
      revokeUrl.mockRestore();
      document.documentElement.style.removeProperty('--canvas');
      document.documentElement.style.removeProperty('--card');
    }
  });

  it('ChartView supports keyboard point activation and exports standalone themed SVG', async () => {
    const view: PluginViewData = {
      kind: 'chart',
      chart_type: 'grouped_bar',
      title: 'Rubric Scores',
      y_label: 'Mean score',
      series: [{
        id: 'arm-a',
        label: 'Arm A',
        points: [{ id: 'clarity', label: 'Clarity', group: 'Clarity', x: 0, y: 4.5, open: { action: 'inspect', arguments: { arm: 'a' } } }],
      }],
    };
    const { runAction } = draw(view, { actions: [action('inspect', { presents: 'drawer' })] });
    const pt = await screen.findByTestId('plugin-chart-point-arm-a-clarity');
    expect(pt.getAttribute('role')).toBe('button');
    expect(pt.getAttribute('tabindex')).toBe('0');
    fireEvent.keyDown(pt, { key: ' ' });
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('inspect', { arm: 'a' }); });

    const blobs: Blob[] = [];
    const createUrl = vi.spyOn(URL, 'createObjectURL').mockImplementation((obj: Blob | MediaSource): string => {
      if (obj instanceof Blob) blobs.push(obj);
      return 'blob:svg-export-chart';
    });
    const revokeUrl = vi.spyOn(URL, 'revokeObjectURL').mockImplementation((): void => {});
    try {
      fireEvent.click(screen.getByTestId('plugin-chart-export-svg'));
      expect(createUrl).toHaveBeenCalledTimes(1);
      expect(revokeUrl).toHaveBeenCalledWith('blob:svg-export-chart');
      expect(blobs).toHaveLength(1);
      const markup = await blobs[0]?.text();
      expect(markup).toContain('<?xml version="1.0" encoding="UTF-8"?>');
      expect(markup).toContain('<title>Rubric Scores</title>');
      expect(markup).toContain('data-export-bg="true"');
    } finally {
      createUrl.mockRestore();
      revokeUrl.mockRestore();
    }
  });
});
