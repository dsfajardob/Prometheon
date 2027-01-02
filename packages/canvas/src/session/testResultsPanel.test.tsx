import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { LinkedFolder, Project, Session, TestRunReport } from '@prometheon/contracts';
import {
  createSpec002ApiClient,
  createSpec003ApiClient,
  parseTestResultsResponse,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { TestResultsPanel, formatTestDeltaLabel } from '@prometheon/inspectors';
import { FoldersTab } from '../workspace/FoldersTab';
import { linkedFolderToInput } from '../workspace/shared';
import { BoardView } from './BoardView';
import { CardReviewPanel } from './CardReviewPanel';
import { SummaryView } from './SummaryView';
import { TurnView } from './TurnView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const urlOf = (input: RequestInfo | URL): string =>
  typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;

function forbiddenClassesInDom(): readonly string[] {
  return Array.from(document.querySelectorAll('[class]'))
    .flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/))
    .filter((cls) => FORBIDDEN_CLASSES.test(cls));
}

function makeRun(over: Partial<TestRunReport> = {}): TestRunReport {
  return {
    id: 'trs_1',
    session_id: 'ses_t',
    run_id: 'run_01JTEST',
    card_id: 'crd_1',
    turn_id: 'trn_int',
    folder_id: 'fld_api',
    iteration: 2,
    command: 'cargo test',
    runner_format: 'cargo_test',
    exit_code: 1,
    passed: false,
    parsed: true,
    total_count: 3,
    passed_count: 1,
    failed_count: 1,
    skipped_count: 1,
    delta: { fixed: 2, broken: 1 },
    raw_output_hash: null,
    raw_output: null,
    entries: [
      { name: 'tests::passes_fast', state: 'passed', duration_ms: 12, message: null },
      { name: 'tests::skipped_case', state: 'skipped', duration_ms: null, message: 'ignored' },
      { name: 'tests::fails_auth', state: 'failed', duration_ms: 1450, message: 'expected 200, got 401' },
    ],
    recorded_at_utc_ms: 1_760_000_000_000,
    ...over,
  };
}

const FOLDER: LinkedFolder = {
  id: 'fld_api',
  path: '/repo/api',
  label: 'API',
  is_primary_output: true,
  access: 'ReadWrite',
  is_writable_on_disk: true,
  description: 'Backend repo',
  check_command: 'cargo test',
  junit_report_path: 'target/junit.xml',
  is_git_repo: true,
  link_status: 'Ready',
};

function makeFixtureSession(): Session {
  const card = makeCard({
    id: 'crd_1',
    session_id: 'ses_t',
    code: 'C-1',
    title: 'Implement auth check',
    column: 'HumanReview',
    iteration: 2,
    folder_id: 'fld_api',
  });
  return makeSession({
    id: 'ses_t',
    project_id: 'prj_t',
    project_name: 'demo',
    status: 'Running',
    folder_bindings: [{ folder_id: 'fld_api', target_branch: 'main', session_branch: null }],
    turns: [makeTurn({ id: 'trn_int', session_id: 'ses_t', title: 'Integration', status: 'Running' })],
    cards: [card],
  });
}

describe('TestResultsPanel, JUnit folder setting, and session wiring (RESULTS-03)', () => {
  beforeEach(() => {
    useProjectStore.setState({ projects: [], activeProjectId: null });
    useSessionStore.setState({ client: null, sessions: [], gates: [], cardMoves: {}, errorMessage: null });
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it('renders failures-first entries, tabular-nums delta badge, exit-code pass authority, run badge, and verbatim fallback', () => {
    expect(formatTestDeltaLabel({ fixed: 2, broken: 1 })).toBe('2 fixed, 1 broke');
    expect(formatTestDeltaLabel({ fixed: 3, broken: 0 })).toBe('3 fixed');
    expect(formatTestDeltaLabel({ fixed: 0, broken: 0 })).toBeNull();

    const parsedRun = makeRun();
    const exitOverrideRun = makeRun({
      id: 'trs_override',
      card_id: 'crd_2',
      run_id: 'run_01JEXIT',
      exit_code: 2,
      passed: false,
      total_count: 1,
      passed_count: 1,
      failed_count: 0,
      skipped_count: 0,
      delta: null,
      entries: [{ name: 'tests::green_unit', state: 'passed', duration_ms: 8, message: null }],
    });
    const rawRun = makeRun({
      id: 'trs_raw',
      card_id: 'crd_3',
      run_id: 'run_01JRAW',
      exit_code: 1,
      passed: false,
      parsed: false,
      delta: null,
      entries: [],
      raw_output: 'fatal: panic at line 42\nunparsed runner stream',
    });

    render(<TestResultsPanel runs={[parsedRun, exitOverrideRun, rawRun]} testIdPrefix="panel" />);

    const entryItems = screen.getByTestId('panel-entries-trs_1').querySelectorAll('li');
    expect(Array.from(entryItems).map((li) => li.getAttribute('data-state'))).toEqual(['failed', 'passed', 'skipped']);
    expect(screen.getByTestId('panel-entry-duration-trs_1-0').textContent).toBe('1.45 s');
    expect(screen.getByTestId('panel-entry-message-trs_1-0').textContent).toContain('expected 200, got 401');

    const deltaBadge = screen.getByTestId('panel-delta-trs_1');
    expect(deltaBadge.textContent).toBe('2 fixed, 1 broke');
    expect(deltaBadge.className).toContain('tabular-nums');
    expect(screen.getByTestId('panel-run-id-trs_1').textContent).toBe('run_01JTEST');

    expect(screen.getByTestId('panel-status-trs_override').textContent).toBe('Failed · exit 2');
    expect(screen.getByTestId('panel-raw-trs_raw').textContent).toContain('fatal: panic at line 42');
    expect(forbiddenClassesInDom()).toEqual([]);
  });

  it('saves junit_report_path in FoldersTab and preserves it through linkedFolderToInput and parseLinkedFolder', async () => {
    const project: Project = {
      id: 'prj_t',
      name: 'Demo',
      description: 'Test workspace',
      root_path: '/repo/api',
      asset_output_subdir: 'outputs',
      linked_folders: [FOLDER],
      core_instruction: DEFAULT_CORE_INSTRUCTION,
      created_at_utc_ms: 1_760_000_000_000,
      updated_at_utc_ms: 1_760_000_000_000,
    };
    const savedRequests: unknown[] = [];
    const onUpdateFolders = vi.fn(async (req: unknown): Promise<void> => {
      savedRequests.push(req);
    });

    render(<FoldersTab project={project} onUpdateFolders={onUpdateFolders} />);
    expect(screen.getByTestId('linked-folder-junit-path-fld_api').textContent).toContain('target/junit.xml');

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_api'));
    fireEvent.click(screen.getByTestId('edit-linked-folder-fld_api'));
    const input = screen.getByTestId('dialog-folder-junit-report-path');
    if (!(input instanceof HTMLInputElement)) throw new Error('expected HTMLInputElement');
    expect(input.value).toBe('target/junit.xml');
    fireEvent.change(input, { target: { value: 'reports/junit-out.xml' } });
    fireEvent.submit(screen.getByTestId('folder-editor-form'));

    await waitFor(() => {
      expect(savedRequests.length).toBe(1);
    });
    expect(savedRequests[0]).toMatchObject({
      linked_folders: [expect.objectContaining({ id: 'fld_api', junit_report_path: 'reports/junit-out.xml' })],
    });
    expect(linkedFolderToInput(FOLDER).junit_report_path).toBe('target/junit.xml');

    vi.stubGlobal('fetch', vi.fn((): Promise<Response> => Promise.resolve(json(project))));
    const parsedProject = await createSpec002ApiClient('http://127.0.0.1:0').getProject('prj_t');
    expect(parsedProject.linked_folders[0]?.junit_report_path).toBe('target/junit.xml');
    expect(forbiddenClassesInDom()).toEqual([]);
  });

  it('wires TestResultsPanel across BoardView, CardReviewPanel, Integration TurnView, and SummaryView', async () => {
    const cardRun = makeRun({ id: 'trs_card', card_id: 'crd_1', turn_id: 'trn_work', run_id: 'run_CARD' });
    const integrationRun = makeRun({
      id: 'trs_int',
      card_id: null,
      turn_id: 'trn_int',
      run_id: 'run_INT',
      exit_code: 0,
      passed: true,
      failed_count: 0,
      passed_count: 2,
      total_count: 2,
      skipped_count: 0,
      delta: { fixed: 1, broken: 0 },
      entries: [{ name: 'integration::smoke', state: 'passed', duration_ms: 95, message: null }],
    });
    const session = makeFixtureSession();
    const parsedResp = parseTestResultsResponse({ runs: [cardRun, integrationRun] });
    expect(parsedResp.runs).toHaveLength(2);

    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL): Promise<Response> => {
      const url = urlOf(input);
      if (url.includes('/cards/crd_1/test-results')) return Promise.resolve(json({ runs: [cardRun] }));
      if (url.includes('/api/sessions/ses_t/test-results')) return Promise.resolve(json({ runs: [cardRun, integrationRun] }));
      if (url.includes('/diff')) {
        return Promise.resolve(json({
          base_sha: 'a', head_sha: 'b', since_last_review: false, from_saved_artifact: false,
          summary: { files: [], insertions: 0, deletions: 0 }, files: [],
        }));
      }
      if (url.includes('/reviews') || url.includes('/advice') || url.includes('/comments') || url.endsWith('/api/attention')) {
        return Promise.resolve(json([]));
      }
      if (url.includes('/dashboard')) return Promise.resolve(json({ session_id: 'ses_t', pins: [], points: [] }));
      return Promise.resolve(json(session));
    }));

    const client = createSpec003ApiClient('http://127.0.0.1:0');
    useSessionStore.setState({ client, sessions: [session], gates: [] });
    const noop = (): void => undefined;
    const viewProps = {
      session,
      agents: [],
      flows: [],
      selectedTurnId: 'trn_int',
      visibleViewIds: ['summary', 'turn', 'board'] as const,
      onSelectTurn: noop,
      onOpenView: noop,
      onAddTurn: noop,
    };

    const board = render(<BoardView {...viewProps} />);
    await waitFor(() => {
      // The card's tests chip: the newest run's count, its delta in the title.
      expect(screen.getByTestId('board-card-tests-C-1').title).toMatch(/ · 2 fixed, 1 broke$/);
    });
    expect(forbiddenClassesInDom()).toEqual([]);
    board.unmount();

    const firstCard = session.cards[0];
    if (firstCard === undefined) throw new Error('expected fixture card');
    const review = render(
      <CardReviewPanel
        session={session}
        card={firstCard}
        folders={[FOLDER]}
        client={client}
        expanded={false}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('card-review-tests-run-id-trs_card').textContent).toBe('run_CARD');
    });
    expect(forbiddenClassesInDom()).toEqual([]);
    review.unmount();

    const turnView = render(<TurnView {...viewProps} />);
    await waitFor(() => {
      expect(screen.getByTestId('turn-test-results')).toBeTruthy();
      expect(screen.getByTestId('turn-tests-status-trs_int').textContent).toBe('Passed');
    });
    expect(forbiddenClassesInDom()).toEqual([]);
    turnView.unmount();

    render(<SummaryView {...viewProps} />);
    await waitFor(() => {
      expect(screen.getByTestId('summary-test-results')).toBeTruthy();
      expect(screen.getByTestId('summary-tests-run-id-trs_card').textContent).toBe('run_CARD');
      expect(screen.getByTestId('summary-tests-run-id-trs_int').textContent).toBe('run_INT');
    });
    expect(forbiddenClassesInDom()).toEqual([]);
  });
});
