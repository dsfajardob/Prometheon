// Fixed declared-view payloads for the view-gallery fixture plugin.
// Contains only deterministic stand-in data (zero credentials, zero local paths).
// Awkward content exercised: long unbroken words, a wide table, empty lists, plain-text
// escaping (HTML/markdown literals), optional/null fields, and a simulated error message.

export const LONG_WORD =
  'supercalifragilistic_unbreakable_gallery_identifier_alpha_beta_gamma_delta_epsilon_0123456789';

export const LONG_PATH =
  'packages/example/nested/deeply/structured/module/component_with_an_extraordinarily_long_filename_v2.tsx';

export const ACTIVE_VIEW_KINDS = [
  'table',
  'key_value',
  'cards',
  'text',
  'diff',
  'trace',
  'graph',
  'form',
  'matrix',
  'stack',
  'runs',
  'proposals',
];

export const FULL_VIEWS = {
  table: {
    kind: 'table',
    columns: [
      'ID',
      'Label',
      'Status',
      'VeryLongUnbrokenColumnHeaderAlphaBetaGammaDelta',
      'Score',
      'Delta',
      'DurationMs',
      'Tags',
      'Payload',
      'Notes',
    ],
    rows: [
      [
        'row-01',
        'Baseline fixture row',
        'ok',
        LONG_WORD,
        98.5,
        '+1.2%',
        142,
        ['alpha', 'wide'],
        { nested: true, count: 3 },
        '<b>not html</b>',
      ],
      [
        'row-02',
        'Secondary comparison row with longer prose wrapping across narrow panels',
        'warn',
        `${LONG_WORD}_2`,
        74.0,
        '-3.4%',
        2890,
        ['beta'],
        null,
        '**not markdown**',
      ],
      [
        'row-03',
        'Null and numeric edge cases',
        'error',
        'short',
        0,
        '0.0%',
        0,
        [],
        { error: 'simulated_failure' },
        null,
      ],
      [
        'row-04',
        'Large integer formatting check',
        'ok',
        'segment_four_value',
        1234567,
        '+42.0%',
        60500,
        ['numbers', 'tabular'],
        { ratio: 0.3333 },
        '<script>not executed</script>',
      ],
      [
        'row-05',
        'Unicode punctuation check — em dash, ellipsis…',
        'idle',
        'alpha·beta·gamma',
        55.25,
        '-0.5%',
        812,
        ['unicode'],
        { ok: false },
        'Plain text with quotes "a" & \'b\'',
      ],
      [
        'row-06',
        'Repeated row for vertical rhythm',
        'ok',
        LONG_PATH,
        88.1,
        '+0.8%',
        310,
        ['layout', 'scroll'],
        { step: 6 },
        'Consistent spacing under every theme.',
      ],
      [
        'row-07',
        'Empty string note row',
        'ok',
        'compact',
        100,
        '+0.0%',
        19,
        ['empty-cell'],
        {},
        '',
      ],
      [
        'row-08',
        'Final wide-table anchor row',
        'running',
        `end_${LONG_WORD}`,
        61.75,
        '+2.1%',
        15420,
        ['tail', 'wide-table'],
        { items: [1, 2, 3] },
        'Checks horizontal overflow containment.',
      ],
    ],
  },
  key_value: {
    kind: 'key_value',
    entries: [
      { label: 'Fixture', value: 'view-gallery v1.0.0' },
      { label: 'Count', value: '1,234,567' },
      { label: 'Ratio', value: '98.6%' },
      { label: 'Unbroken identifier', value: LONG_WORD },
      { label: `LongKey_${LONG_WORD.slice(0, 36)}`, value: 'Value paired with an unusually long label.' },
      { label: 'Plain markup', value: '<b>literal angle brackets</b> & **literal asterisks**' },
      { label: 'Empty value', value: '' },
      { label: 'Sample path', value: LONG_PATH },
    ],
  },
  cards: {
    kind: 'cards',
    cards: [
      {
        title: 'Standard card with badges',
        body: 'Short description verifying card elevation, border contrast, and badge spacing.',
        badges: ['fixture', 'ok', 'contrast'],
      },
      {
        title: `Overflow_${LONG_WORD}`,
        body: `Body containing an unbroken token ${LONG_WORD} and **not markdown** beside <b>not html</b>.`,
        badges: ['long-word', 'wrap-check', 'badge-three', 'badge-four', 'badge-five'],
      },
      {
        title: 'Title-only card',
        body: null,
        badges: [],
      },
      {
        title: 'Multi-line body card',
        body: 'Line one describes the view slot.\nLine two verifies line height and vertical padding.\nLine three checks contrast on muted body text.',
        badges: ['multiline'],
      },
    ],
  },
  text: {
    kind: 'text',
    text: [
      'View Gallery plain-text fixture.',
      '',
      `Long unbroken token: ${LONG_WORD}`,
      `Long relative path: ${LONG_PATH}`,
      'Escaping check: <b>not bold</b> <script>not executed</script> **not markdown**',
      '',
      `Simulated error detail: Gallery check failed with code ERR_SYNTHETIC_SAMPLE_FAILURE on target ${LONG_WORD}.`,
    ].join('\n'),
  },
  diff: {
    kind: 'diff',
    path: LONG_PATH,
    before: [
      'export function formatSummary(label, count) {',
      '  return label + ": " + String(count);',
      '}',
      `// old_token = "${LONG_WORD}"`,
    ].join('\n'),
    after: [
      'export function formatSummary(label, count) {',
      '  const safe = count < 0 ? 0 : count;',
      '  return `${label}: ${String(safe)}`;',
      '}',
      `// new_token = "${LONG_WORD}_updated"`,
    ].join('\n'),
  },
  trace: {
    kind: 'trace',
    steps: [
      {
        label: 'Load fixture manifest',
        detail: `Validated gallery schema for ${LONG_WORD}.`,
        at_utc_ms: 1735400000000,
      },
      {
        label: 'Generate wide table rows',
        detail: 'Prepared 8 rows across 10 columns with mixed JSON values and HTML-like strings.',
        at_utc_ms: 1735400001250,
      },
      {
        label: 'Minimal step without detail or timestamp',
        detail: null,
        at_utc_ms: null,
      },
      {
        label: 'Record simulated warning',
        detail: 'Plain text only: <em>not italic</em> and `not code`.',
        at_utc_ms: 1735400002900,
      },
    ],
  },
  graph: {
    kind: 'graph',
    nodes: [
      { id: 'n_start', label: 'Start fixture node' },
      { id: 'n_wide', label: `Wide_${LONG_WORD.slice(0, 48)}` },
      { id: 'n_mid', label: 'Middle synthesis node' },
      { id: 'n_branch', label: 'Alternate branch node' },
      { id: 'n_end', label: 'End fixture node' },
      { id: 'n_isolated', label: 'Isolated node (no edges)' },
    ],
    edges: [
      { from: 'n_start', to: 'n_wide', label: 'payload' },
      { from: 'n_start', to: 'n_mid', label: null },
      { from: 'n_wide', to: 'n_branch', label: 'overflow_check' },
      { from: 'n_mid', to: 'n_end', label: 'summary' },
      { from: 'n_branch', to: 'n_end', label: 'merge' },
      { from: 'n_branch', to: 'n_mid', label: 'retry_loop' },
    ],
  },
  form: {
    kind: 'form',
    description: 'Fixture form exercising segmented select, multiline text, switches, checkboxes, and list items.',
    values: { mode: 'full', strict: true, tags: ['contrast'] },
    submit: { action: 'submit_form', label: 'Save gallery sample' },
    fields: [
      {
        key: 'mode',
        label: 'Evaluation mode',
        field: {
          type: 'select',
          segmented: true,
          options: [
            { value: 'quick', label: 'Quick' },
            { value: 'full', label: 'Full' },
          ],
        },
      },
      {
        key: 'notes',
        label: 'Notes',
        required: true,
        default_value: `Sample text for ${LONG_WORD.slice(0, 32)}`,
        field: { type: 'text', multiline: true, rows: 3, min_length: 2 },
      },
      {
        key: 'rounds',
        label: 'Rounds',
        default_value: 2,
        visible_when: { key: 'mode', is_one_of: ['full'] },
        field: { type: 'number', integer: true, min: 1, max: 5 },
      },
      {
        key: 'strict',
        label: 'Strict mode',
        default_value: true,
        field: { type: 'boolean' },
      },
      {
        key: 'tags',
        label: 'Checks',
        field: {
          type: 'multi_select',
          options: [
            { value: 'contrast', label: 'Contrast', description: 'Verify foreground and surface pairs.' },
            { value: 'wrap', label: 'Word wrap', description: 'Verify long unbroken tokens wrap cleanly.' },
          ],
        },
      },
    ],
  },
  matrix: {
    kind: 'matrix',
    corner_label: 'Case',
    empty_cell_text: 'Not run',
    columns: [
      { id: 'v1', label: 'Baseline v1' },
      { id: 'v2', label: 'Candidate v2', badges: [{ label: 'draft', tone: 'warning' }] },
    ],
    rows: [
      {
        id: 'c1',
        label: 'Long unbroken token check',
        notes: [{ title: 'Note', text: 'Each score is shown separately.', tone: 'info' }],
      },
      { id: 'c2', label: 'Escaping and missing-cell check' },
    ],
    cells: [
      {
        row: 'c1',
        column: 'v1',
        status: { label: 'Done', tone: 'success' },
        scores: [
          { label: 'Clarity', value: 4, out_of: 5, tone: 'success', reason: 'Readable.' },
          { label: 'Pairwise', text: 'won' },
        ],
        metrics: [
          { label: 'Cost', value: 0.04, format: 'usd' },
          { label: 'Tokens', value: 840, format: 'tokens' },
        ],
        text: `<b>not html</b> ${LONG_WORD.slice(0, 36)}`,
      },
      {
        row: 'c1',
        column: 'v2',
        status: { label: 'Warning', tone: 'warning' },
        scores: [{ label: 'Clarity', value: 3, out_of: 5 }],
        text: 'Slightly verbose output across narrow columns.',
      },
      {
        row: 'c2',
        column: 'v1',
        status: { label: 'Failed', tone: 'danger' },
        metrics: [{ label: 'Duration', missing_reason: 'not measured' }],
        text: '<script>not executed</script>',
      },
    ],
  },
  stack: {
    kind: 'stack',
    sections: [
      {
        title: 'Summary tiles',
        badge: { label: '12 kinds', tone: 'info' },
        view: {
          kind: 'key_value',
          format: 'tiles',
          entries: [
            { label: 'Views', value: '12' },
            { label: 'Slots', value: '5' },
          ],
        },
      },
      {
        title: 'Collapsed detail section',
        collapsed: true,
        view: {
          kind: 'text',
          text: `Expanded detail inside stack view (${LONG_WORD.slice(0, 32)}).`,
        },
      },
    ],
  },
  runs: {
    kind: 'runs',
    group: 'gallery',
    empty_text: 'No fixture run batches yet.',
  },
  proposals: {
    kind: 'proposals',
    group: 'gallery',
    statuses: null,
    empty_text: 'No fixture proposals yet.',
  },
};

export const EMPTY_VIEWS = {
  table: {
    kind: 'table',
    columns: ['ID', 'Label', 'Status'],
    rows: [],
  },
  key_value: {
    kind: 'key_value',
    entries: [],
  },
  cards: {
    kind: 'cards',
    cards: [],
  },
  text: {
    kind: 'text',
    text: '',
  },
  diff: {
    kind: 'diff',
    path: null,
    before: '',
    after: '',
  },
  trace: {
    kind: 'trace',
    steps: [],
  },
  graph: {
    kind: 'graph',
    nodes: [],
    edges: [],
  },
  form: FULL_VIEWS.form,
  matrix: {
    kind: 'matrix',
    columns: [],
    rows: [],
    cells: [],
    empty_text: 'No matrix results yet.',
  },
  stack: {
    kind: 'stack',
    sections: [],
  },
  runs: FULL_VIEWS.runs,
  proposals: FULL_VIEWS.proposals,
};

export const ERROR_MESSAGE =
  `Simulated gallery error: ERR_SYNTHETIC_SAMPLE_FAILURE while loading ${LONG_WORD}.`;

export function buildViewFiles(mode = 'full') {
  const active = mode === 'empty' ? EMPTY_VIEWS : FULL_VIEWS;
  return {
    'table.json': active.table,
    'key_value.json': active.key_value,
    'cards.json': active.cards,
    'text.json': active.text,
    'diff.json': active.diff,
    'trace.json': active.trace,
    'graph.json': active.graph,
    'form.json': active.form,
    'matrix.json': active.matrix,
    'stack.json': active.stack,
    'runs.json': active.runs,
    'proposals.json': active.proposals,
    'empty_table.json': EMPTY_VIEWS.table,
    'empty_cards.json': EMPTY_VIEWS.cards,
    'empty_trace.json': EMPTY_VIEWS.trace,
    'empty_graph.json': EMPTY_VIEWS.graph,
    'empty_matrix.json': EMPTY_VIEWS.matrix,
    'empty_stack.json': EMPTY_VIEWS.stack,
  };
}

export function getViewByKey(key) {
  switch (key) {
    case 'table':
    case 'key_value':
    case 'cards':
    case 'text':
    case 'diff':
    case 'trace':
    case 'graph':
    case 'form':
    case 'matrix':
    case 'stack':
    case 'runs':
    case 'proposals':
      return FULL_VIEWS[key];
    case 'empty_table':
      return EMPTY_VIEWS.table;
    case 'empty_cards':
      return EMPTY_VIEWS.cards;
    case 'empty_trace':
      return EMPTY_VIEWS.trace;
    case 'empty_graph':
      return EMPTY_VIEWS.graph;
    case 'empty_matrix':
      return EMPTY_VIEWS.matrix;
    case 'empty_stack':
      return EMPTY_VIEWS.stack;
    default:
      return null;
  }
}
