import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  ChildSessionLink,
  CompiledThemePack,
  Project,
  Session,
  ThemeSlotValues,
  Value,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  useAttentionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import {
  clearActiveThemePack,
  setActiveThemePack,
  setLanguagePack,
  setLocale,
} from '@prometheon/ui';
import {
  buildHeroCopy,
  capitalizeHeroStart,
  countHeroSessions,
  formatHeroNumber,
  heroPluralForm,
  parseHeroFirstLine,
} from './heroWords';
import { HomeHero } from './HomeHero';
import { HomeOverviewPage } from './HomeOverviewPage';
import { RunningNowSection } from './RunningNowSection';

const NOW = 1_750_000_000_000;
const PNG_DATA_URL = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

function makePack(
  slots: Partial<ThemeSlotValues>,
  art?: Readonly<Record<string, Value>>,
  assets?: CompiledThemePack['assets'],
): CompiledThemePack {
  return {
    id: 'test-home-hero',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_alts_02',
    stylesheet: '',
    runtime: {
      slots,
      ...(art !== undefined ? { art } : {}),
    },
    ...(assets !== undefined ? { assets } : {}),
  };
}

function makeRunningSession(overrides: Partial<Session> = {}): Session {
  const id = overrides.id ?? 'ses_run_1';
  return makeSession({
    id,
    project_id: 'prj_site',
    project_name: 'Site',
    title: 'Sound effects',
    status: 'Running',
    created_at_utc_ms: NOW - 20 * 60_000,
    updated_at_utc_ms: NOW - 60_000,
    active_turn_id: `${id}_t2`,
    turns: [
      makeTurn({
        id: `${id}_t1`,
        session_id: id,
        order_index: 0,
        status: 'Done',
        agents: [makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev', status: 'Done' })],
      }),
      makeTurn({
        id: `${id}_t2`,
        session_id: id,
        order_index: 1,
        status: 'Running',
        started_at_utc_ms: NOW - 12 * 60_000,
        agents: [makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev', status: 'Running' })],
      }),
    ],
    ...overrides,
  });
}

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: 'prj_site',
    name: 'Site',
    description: 'Stand-in site project',
    root_path: '/tmp/site',
    asset_output_subdir: 'outputs',
    linked_folders: [],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: NOW - 86_400_000,
    updated_at_utc_ms: NOW - 60_000,
    ...overrides,
  };
}

function childLink(parent: string): ChildSessionLink {
  return {
    parent_session_id: parent,
    top_session_id: parent,
    parent_node_id: 'n_art',
    parent_run_key: `s=${parent}/n=n_art`,
    attempt: 1,
    depth: 1,
    session_path: [parent],
    start_commits: {},
  };
}

function makeAttention(overrides: Partial<AttentionRow> = {}): AttentionRow {
  return {
    id: 'att_1',
    kind: 'AgentQuestion',
    session_id: 'ses_wait_1',
    session_title: 'Ask design',
    project_name: 'Site',
    sentence: 'Needs an answer',
    action_label: 'Answer',
    waiting_since_utc_ms: NOW - 5 * 60_000,
    ...overrides,
  };
}

beforeEach(() => {
  window.localStorage.clear();
  setLanguagePack(null);
  setLocale('en');
  clearActiveThemePack();
  useAttentionStore.setState({ items: [], notices: [], activity: [], loaded: true });
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setLanguagePack(null);
  setLocale('en');
  vi.restoreAllMocks();
});

describe('heroWords pure helpers', () => {
  it('picks .none, .one, and .other plural suffixes safely', () => {
    expect(heroPluralForm(0)).toBe('none');
    expect(heroPluralForm(1)).toBe('one');
    expect(heroPluralForm(2)).toBe('other');
    expect(heroPluralForm(12)).toBe('other');
    expect(heroPluralForm(-3)).toBe('none');
    expect(heroPluralForm(Number.NaN)).toBe('none');
    expect(heroPluralForm(1.8)).toBe('one');
  });

  it('formats number words in lower case for 0..12 and figures above 12 in English and an installed language pack', () => {
    expect(formatHeroNumber(0, 'en', true)).toBe('zero');
    expect(formatHeroNumber(1, 'en', true)).toBe('one');
    expect(formatHeroNumber(4, 'en', true)).toBe('four');
    expect(formatHeroNumber(12, 'en', true)).toBe('twelve');
    expect(formatHeroNumber(13, 'en', true)).toBe('13');
    expect(formatHeroNumber(4, 'en', false)).toBe('4');

    setLanguagePack({
      language: 'qps',
      name: 'Pseudo',
      messages_hash: 'h-hero',
      messages: {
        'number.word.1': 'una',
        'number.word.4': 'cuatro',
        'number.word.12': 'doce',
      },
    });
    expect(formatHeroNumber(1, 'qps', true)).toBe('una');
    expect(formatHeroNumber(4, 'qps', true)).toBe('cuatro');
    expect(formatHeroNumber(12, 'qps', true)).toBe('doce');
    expect(formatHeroNumber(13, 'qps', true)).toBe('13');
  });

  it('capitalizes only the start of a line and parses {n} and {word}...{word} marks', () => {
    expect(capitalizeHeroStart('', 'en')).toBe('');
    expect(capitalizeHeroStart('four', 'en')).toBe('Four');
    expect(capitalizeHeroStart('una', 'es')).toBe('Una');
    expect(capitalizeHeroStart('4', 'en')).toBe('4');

    expect(parseHeroFirstLine('{n} sessions are {word}running{word}.', 'four', 'en')).toEqual([
      { kind: 'numeral', text: 'Four' },
      { kind: 'text', text: ' sessions are ' },
      { kind: 'word', text: 'running' },
      { kind: 'text', text: '.' },
    ]);

    // When {n} is not at the start of the line, it stays lower-case.
    expect(parseHeroFirstLine('hay {n} sesiones {word}en curso{word}.', 'cuatro', 'es')).toEqual([
      { kind: 'text', text: 'Hay ' },
      { kind: 'numeral', text: 'cuatro' },
      { kind: 'text', text: ' sesiones ' },
      { kind: 'word', text: 'en curso' },
      { kind: 'text', text: '.' },
    ]);

    // A template marking neither {n} nor {word} is set whole as plain text.
    expect(parseHeroFirstLine('all quiet.', '0', 'en')).toEqual([
      { kind: 'text', text: 'All quiet.' },
    ]);

    // Stray unpaired {word} never leaks into visible text.
    expect(parseHeroFirstLine('nothing {word}running', '0', 'en')).toEqual([
      { kind: 'text', text: 'Nothing running' },
    ]);
  });

  it('builds count, sentence, and count-sentence copy for none, one, and many running, waiting, and failed', () => {
    // count voice (bitfire)
    const countNone = buildHeroCopy({ running: 0, waiting: 0, failed: 0 }, 'count', 'en');
    expect(countNone.firstKey).toBe('home.hero.count.none');
    expect(countNone.firstStatus).toBe('idle');
    expect(countNone.firstText).toBe('Nothing running');
    expect(countNone.firstSegments.some((s) => s.kind === 'numeral')).toBe(false);
    expect(countNone.secondKey).toBe('home.hero.waitingCount.none');
    expect(countNone.secondStatus).toBe('idle');
    expect(countNone.secondText).toBe('Nothing waiting on you');

    const countManyWait = buildHeroCopy({ running: 4, waiting: 1, failed: 2 }, 'count', 'en');
    expect(countManyWait.firstKey).toBe('home.hero.count.other');
    expect(countManyWait.firstStatus).toBe('running');
    expect(countManyWait.firstText).toBe('4 running');
    expect(countManyWait.secondKey).toBe('home.hero.waitingCount.one');
    expect(countManyWait.secondStatus).toBe('blocked');
    expect(countManyWait.secondText).toBe('1 waiting on you');

    const countFailed = buildHeroCopy({ running: 1, waiting: 0, failed: 3 }, 'count', 'en');
    expect(countFailed.firstKey).toBe('home.hero.count.one');
    expect(countFailed.firstText).toBe('1 running');
    expect(countFailed.secondKey).toBe('home.hero.failedCount.other');
    expect(countFailed.secondStatus).toBe('failed');
    expect(countFailed.secondText).toBe('3 failed');

    // count-sentence voice (kiln / faceplate)
    const countSentence = buildHeroCopy({ running: 4, waiting: 0, failed: 0 }, 'count-sentence', 'en');
    expect(countSentence.firstKey).toBe('home.hero.count.other');
    expect(countSentence.firstText).toBe('4 running');
    expect(countSentence.secondKey).toBe('home.hero.waiting.none');
    expect(countSentence.secondStatus).toBe('idle');
    expect(countSentence.secondText).toBe('Nothing is waiting on you.');

    const countSentenceWait = buildHeroCopy({ running: 2, waiting: 2, failed: 0 }, 'count-sentence', 'en');
    expect(countSentenceWait.secondKey).toBe('home.hero.waiting.other');
    expect(countSentenceWait.secondStatus).toBe('blocked');
    expect(countSentenceWait.secondText).toBe('2 sessions are waiting on you.');

    const countSentenceFail = buildHeroCopy({ running: 0, waiting: 0, failed: 1 }, 'count-sentence', 'en');
    expect(countSentenceFail.secondKey).toBe('home.hero.failed.one');
    expect(countSentenceFail.secondStatus).toBe('failed');
    expect(countSentenceFail.secondText).toBe('1 session has failed.');

    // sentence voice (galley)
    const sentenceNone = buildHeroCopy({ running: 0, waiting: 0, failed: 0 }, 'sentence', 'en');
    expect(sentenceNone.firstKey).toBe('home.hero.running.none');
    expect(sentenceNone.firstText).toBe('Nothing is running.');
    expect(sentenceNone.secondText).toBe('Nothing is waiting on you.');

    const sentenceOne = buildHeroCopy({ running: 1, waiting: 1, failed: 0 }, 'sentence', 'en');
    expect(sentenceOne.firstKey).toBe('home.hero.running.one');
    expect(sentenceOne.firstText).toBe('One session is running.');
    expect(sentenceOne.secondKey).toBe('home.hero.waiting.one');
    expect(sentenceOne.secondText).toBe('One session is waiting on you.');

    const sentenceFour = buildHeroCopy({ running: 4, waiting: 0, failed: 0 }, 'sentence', 'en');
    expect(sentenceFour.firstKey).toBe('home.hero.running.other');
    expect(sentenceFour.firstText).toBe('Four sessions are running.');
    expect(sentenceFour.secondText).toBe('Nothing is waiting on you.');

    const sentenceFailed = buildHeroCopy({ running: 13, waiting: 0, failed: 2 }, 'sentence', 'en');
    expect(sentenceFailed.firstText).toBe('13 sessions are running.');
    expect(sentenceFailed.secondKey).toBe('home.hero.failed.other');
    expect(sentenceFailed.secondStatus).toBe('failed');
    expect(sentenceFailed.secondText).toBe('Two sessions have failed.');

    // Installed language pack sentence voice with number.word.1 = "una"
    setLanguagePack({
      language: 'qps',
      name: 'Pseudo',
      messages_hash: 'h-hero-copy',
      messages: {
        'number.word.1': 'una',
        'home.hero.running.one': '{n} sesión está {word}en curso{word}.',
        'home.hero.failed.one': '{n} sesión ha fallado.',
      },
    });
    const esOne = buildHeroCopy({ running: 1, waiting: 0, failed: 1 }, 'sentence', 'qps');
    expect(esOne.firstText).toBe('Una sesión está en curso.');
    expect(esOne.secondText).toBe('Una sesión ha fallado.');
  });

  it('counts top-level running, waiting, and failed sessions without double-counting', () => {
    const sessions: Session[] = [
      makeRunningSession({ id: 'ses_r1', status: 'Running' }),
      makeRunningSession({ id: 'ses_r2', status: 'BetweenRounds' }),
      makeRunningSession({ id: 'ses_child', child_of: childLink('ses_r1'), status: 'Running' }),
      makeRunningSession({ id: 'ses_w1', status: 'NeedsYou' }),
      makeRunningSession({ id: 'ses_f1', status: 'Failed' }),
    ];
    const attention: AttentionRow[] = [
      // Same session already marked NeedsYou -> deduplicated
      makeAttention({ id: 'att_dup', kind: 'HumanReviewGate', session_id: 'ses_w1' }),
      // FailedTurn on an already-Failed session -> counted as failed, not waiting
      makeAttention({ id: 'att_fail', kind: 'FailedTurn', session_id: 'ses_f1' }),
      // Non-session attention item (quota) -> adds to waiting
      makeAttention({ id: 'att_quota', kind: 'QuotaExhausted', session_id: '' }),
    ];
    expect(countHeroSessions(sessions, attention)).toEqual({
      running: 2,
      waiting: 2,
      failed: 1,
    });
  });
});

describe('HomeHero component', () => {
  it('renders hero parts, statuses, and sentence voice correctly', () => {
    setActiveThemePack(makePack({ 'home.layout': 'hero', 'voice.hero': 'sentence', 'hero.art': 'none' }));
    const sessions = [
      makeRunningSession({ id: 'ses_1', title: 'Sound effects' }),
      makeRunningSession({ id: 'ses_2', title: 'Level two art' }),
      makeRunningSession({ id: 'ses_3', title: 'Hop physics' }),
      makeRunningSession({ id: 'ses_4', title: 'Title screen art' }),
    ];

    render(<HomeHero sessions={sessions} />);

    const hero = screen.getByTestId('home-hero');
    expect(hero.getAttribute('data-part')).toBe('hero');
    expect(screen.getByTestId('home-hero-value').getAttribute('data-part')).toBe('hero-value');
    expect(screen.getByTestId('home-hero-value').textContent).toBe('Four sessions are running.');

    const numeral = screen.getByTestId('home-hero-numeral');
    expect(numeral.getAttribute('data-part')).toBe('hero-numeral');
    expect(numeral.getAttribute('data-status')).toBe('running');
    expect(numeral.textContent).toBe('Four');

    const word = screen.getByTestId('home-hero-word');
    expect(word.getAttribute('data-part')).toBe('hero-word');
    expect(word.getAttribute('data-status')).toBe('running');
    expect(word.textContent).toBe('running');

    const line = screen.getByTestId('home-hero-line');
    expect(line.getAttribute('data-part')).toBe('hero-line');
    expect(line.getAttribute('data-status')).toBe('idle');
    expect(line.textContent).toBe('Nothing is waiting on you.');
    expect(screen.queryByTestId('home-hero-art')).toBeNull();
  });

  it('omits hero-numeral when nothing runs and reflects blocked/failed status on hero-line', () => {
    setActiveThemePack(makePack({ 'home.layout': 'hero', 'voice.hero': 'count-sentence' }));
    const { rerender } = render(<HomeHero sessions={[makeRunningSession({ id: 'ses_f', status: 'Failed' })]} />);

    expect(screen.queryByTestId('home-hero-numeral')).toBeNull();
    expect(screen.getByTestId('home-hero-word').getAttribute('data-status')).toBe('idle');
    expect(screen.getByTestId('home-hero-value').textContent).toBe('Nothing running');
    expect(screen.getByTestId('home-hero-line').getAttribute('data-status')).toBe('failed');
    expect(screen.getByTestId('home-hero-line').textContent).toBe('1 session has failed.');

    rerender(<HomeHero sessions={[makeRunningSession({ id: 'ses_w', status: 'NeedsYou' })]} />);
    expect(screen.getByTestId('home-hero-line').getAttribute('data-status')).toBe('blocked');
    expect(screen.getByTestId('home-hero-line').textContent).toBe('1 session is waiting on you.');
  });

  it('renders hero.home picture and sprite art only when hero.art requests it', () => {
    const pictureArt = { 'hero.home': { image: 'hero_robot', fit: 'contain' } };
    const assets = [{ id: 'hero_robot', hash: 'a'.repeat(64), media_type: 'image/png', path: PNG_DATA_URL }];

    setActiveThemePack(makePack({ 'home.layout': 'hero', 'hero.art': 'none' }, pictureArt, assets));
    const { rerender } = render(<HomeHero sessions={[makeRunningSession()]} />);
    expect(screen.queryByTestId('home-hero-art')).toBeNull();

    act(() => {
      setActiveThemePack(makePack({ 'home.layout': 'hero', 'hero.art': 'picture' }, pictureArt, assets));
    });
    rerender(<HomeHero sessions={[makeRunningSession()]} />);
    const img = screen.getByTestId('home-hero-art');
    expect(img.getAttribute('data-fx-art')).toBe('hero.home');
    expect(img.getAttribute('data-fx-art-kind')).toBe('picture');

    const spriteArt = { 'hero.home': { sprite: { image: 'hero_fire', frames: 8, axis: 'y', fps: 12, rendering: 'pixelated' } } };
    const spriteAssets = [{ id: 'hero_fire', hash: 'b'.repeat(64), media_type: 'image/png', path: PNG_DATA_URL }];
    act(() => {
      setActiveThemePack(makePack({ 'home.layout': 'hero', 'hero.art': 'sprite' }, spriteArt, spriteAssets));
    });
    rerender(<HomeHero sessions={[makeRunningSession()]} />);
    const sprite = screen.getByTestId('home-hero-art');
    expect(sprite.getAttribute('data-frames')).toBe('8');
    expect(sprite.getAttribute('data-axis')).toBe('y');

    // The sprite is a band above the headline only in a narrow hero; a wide hero sets it beside
    // the headline (last in the row) so it adds no row of its own.
    const band = sprite.closest('[data-fx-art="hero.home"]');
    const bandTokens = band?.className.split(/\s+/) ?? [];
    expect(bandTokens).toContain('basis-full');
    expect(bandTokens).toContain('@4xl/hero:order-last');
    expect(bandTokens).toContain('@4xl/hero:flex-1');
    const headline = screen.getByTestId('home-hero-value').closest('.space-y-2');
    expect(headline?.className.split(/\s+/)).toContain('@4xl/hero:max-w-2/5');
    expect(screen.getByTestId('home-hero').className).not.toContain('flex-col');
  });

  it('scopes break-words to @max-2xl/hero so wide desktop themes never split hero words mid-word', () => {
    render(<HomeHero sessions={[makeRunningSession()]} />);
    const valueTokens = screen.getByTestId('home-hero-value').className.split(/\s+/);
    const lineTokens = screen.getByTestId('home-hero-line').className.split(/\s+/);

    expect(valueTokens).toContain('@max-2xl/hero:break-words');
    expect(valueTokens).not.toContain('break-words');
    expect(lineTokens).toContain('@max-2xl/hero:break-words');
    expect(lineTokens).not.toContain('break-words');
  });
});

describe('RunningNowSection presentations (rows, tiles, table)', () => {
  const agents = createStarterAgents();
  const runningSessions: Session[] = [
    makeRunningSession({ id: 'ses_a', title: 'Sound effects', project_name: 'Site' }),
    makeRunningSession({ id: 'ses_b', title: 'Hop physics', project_name: 'Hop' }),
    makeRunningSession({ id: 'ses_c', title: 'Title screen art', project_name: 'Hop' }),
    makeRunningSession({ id: 'ses_d', title: 'Level two art', project_name: 'Site' }),
  ];

  it.each(['rows', 'table', 'tiles'] as const)(
    'carries the same session test ids and opens the clicked session under home.sessions=%s',
    (mode) => {
      setActiveThemePack(makePack({ 'home.sessions': mode, 'tiles.columns': 4 }));
      const onOpenSession = vi.fn();
      render(<RunningNowSection sessions={runningSessions} agents={agents} onOpenSession={onOpenSession} />);

      const section = screen.getByTestId('home-section-running-now');
      expect(section.getAttribute('data-sessions-presentation')).toBe(mode);

      for (const session of runningSessions) {
        const item = screen.getByTestId(`home-running-${session.id}`);
        expect(item).toBeTruthy();
        expect(screen.getByTestId(`home-running-agents-${session.id}`)).toBeTruthy();
        expect(screen.getByTestId(`home-running-progress-${session.id}`).getAttribute('aria-valuenow')).toBe('50');
        expect(screen.getByTestId(`home-running-elapsed-${session.id}`)).toBeTruthy();

        const btn = item.querySelector('button');
        expect(btn).not.toBeNull();
        expect(btn?.textContent).toBe(session.title);
      }

      const targetBtn = screen.getByTestId('home-running-ses_b').querySelector('button');
      expect(targetBtn).not.toBeNull();
      if (targetBtn !== null) fireEvent.click(targetBtn);
      expect(onOpenSession).toHaveBeenCalledWith('ses_b');
    },
  );

  it('tags session-tile, session-tile-title, first/last states and column count in tiles mode', () => {
    for (const columns of [2, 3, 4] as const) {
      cleanup();
      setActiveThemePack(makePack({ 'home.sessions': 'tiles', 'tiles.columns': columns }));
      render(<RunningNowSection sessions={runningSessions} agents={agents} onOpenSession={vi.fn()} />);

      const grid = screen.getByTestId('home-running-tiles');
      expect(grid.getAttribute('data-columns')).toBe(String(columns));

      const first = screen.getByTestId('home-running-ses_a');
      expect(first.getAttribute('data-part')).toBe('session-tile');
      expect(first.getAttribute('data-status')).toBe('running');
      expect(first.getAttribute('data-state')).toContain('first');
      expect(first.querySelector('[data-part="session-tile-title"]')?.textContent).toBe('Sound effects');

      const last = screen.getByTestId('home-running-ses_d');
      expect(last.getAttribute('data-state')).toContain('last');
    }
  });

  it('tags table, table-row, and table-cell parts in table mode', () => {
    setActiveThemePack(makePack({ 'home.sessions': 'table' }));
    render(<RunningNowSection sessions={runningSessions} agents={agents} onOpenSession={vi.fn()} />);

    const table = screen.getByTestId('home-running-table');
    expect(table.getAttribute('data-part')).toBe('table');
    expect(table.querySelectorAll('[data-part="table-cell"][data-variant="head"]')).toHaveLength(5);

    const row = screen.getByTestId('home-running-ses_a');
    expect(row.getAttribute('data-part')).toBe('table-row');
    expect(row.getAttribute('data-state')).toContain('current');
    expect(row.querySelectorAll('[data-part="table-cell"][data-variant="body"]')).toHaveLength(5);
  });
});

describe('HomeOverviewPage layout switching and state preservation', () => {
  const agents = createStarterAgents();
  const running = [
    makeRunningSession({ id: 'ses_r1', title: 'Sound effects' }),
    makeRunningSession({ id: 'ses_r2', title: 'Hop physics' }),
  ];
  const paused = makeRunningSession({ id: 'ses_p1', title: 'Draft notes', status: 'Paused', turns: [] });
  const projects = [makeProject()];

  it('keeps Home unchanged with sections default and shows every section + each running session once in hero layout', () => {
    render(
      <HomeOverviewPage
        sessions={[...running, paused]}
        agents={agents}
        projects={projects}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn()}
      />,
    );

    expect(screen.getByTestId('home-overview-page').getAttribute('data-home-layout')).toBe('sections');
    expect(screen.queryByTestId('home-hero')).toBeNull();

    // Switch to hero + tiles + sentence voice
    act(() => {
      setActiveThemePack(makePack({
        'home.layout': 'hero',
        'voice.hero': 'sentence',
        'home.sessions': 'tiles',
        'tiles.columns': 4,
      }));
    });

    expect(screen.getByTestId('home-overview-page').getAttribute('data-home-layout')).toBe('hero');
    expect(screen.getByTestId('home-hero-value').textContent).toBe('Two sessions are running.');
    expect(screen.getByTestId('home-hero-line').textContent).toBe('Nothing is waiting on you.');

    // Required Home sections remain (AGENTS.md §6.2)
    expect(screen.getByTestId('home-section-needs-you')).toBeTruthy();
    expect(screen.getByTestId('home-section-running-now')).toBeTruthy();
    expect(screen.getByTestId('home-section-continue')).toBeTruthy();
    expect(screen.getByTestId('home-section-last-30-days')).toBeTruthy();
    expect(screen.getByTestId('home-section-projects')).toBeTruthy();
    expect(screen.getByTestId('home-section-flows')).toBeTruthy();

    // Each running session appears once (in Running now tiles, never duplicated in Continue)
    expect(screen.getAllByTestId('home-running-ses_r1')).toHaveLength(1);
    expect(screen.getAllByTestId('home-running-ses_r2')).toHaveLength(1);
    expect(within(screen.getByTestId('home-section-continue')).queryByTestId('home-continue-card-ses_r1')).toBeNull();
    expect(within(screen.getByTestId('home-section-continue')).queryByTestId('home-continue-card-ses_r2')).toBeNull();
    expect(within(screen.getByTestId('home-section-continue')).getByTestId('home-continue-card-ses_p1')).toBeTruthy();
  });

  it('keeps BuilderStarter and FlowsSection mounted in one place when switching between sections and hero layouts', () => {
    render(
      <HomeOverviewPage
        sessions={[...running, paused]}
        agents={agents}
        projects={projects}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn()}
      />,
    );

    const builderInputBefore = screen.getByTestId('home-builder-prompt-input');
    if (!(builderInputBefore instanceof HTMLInputElement)) {
      throw new Error('Expected builder prompt input element');
    }
    const flowsSectionBefore = screen.getByTestId('home-section-flows');
    fireEvent.change(builderInputBefore, { target: { value: 'Build a release pipeline' } });
    expect(builderInputBefore.value).toBe('Build a release pipeline');

    // Switch sections -> hero
    act(() => {
      setActiveThemePack(makePack({ 'home.layout': 'hero', 'home.sessions': 'tiles' }));
    });
    expect(screen.getByTestId('home-hero')).toBeTruthy();
    expect(screen.getByTestId('home-builder-prompt-input')).toBe(builderInputBefore);
    expect(builderInputBefore.value).toBe('Build a release pipeline');
    expect(screen.getByTestId('home-section-flows')).toBe(flowsSectionBefore);

    // Switch hero -> sections
    act(() => {
      clearActiveThemePack();
    });
    expect(screen.queryByTestId('home-hero')).toBeNull();
    expect(screen.getByTestId('home-builder-prompt-input')).toBe(builderInputBefore);
    expect(builderInputBefore.value).toBe('Build a release pipeline');
    expect(screen.getByTestId('home-section-flows')).toBe(flowsSectionBefore);
  });

  it('numbers table rows and opens the session on digit key when list.hotkeys=numbered', () => {
    setActiveThemePack(makePack({ 'home.sessions': 'table', 'list.hotkeys': 'numbered' }));
    const onOpenSession = vi.fn();
    const sessions = [
      makeRunningSession({ id: 'ses_1', title: 'Sound effects' }),
      makeRunningSession({ id: 'ses_2', title: 'Hop physics' }),
    ];
    render(<RunningNowSection sessions={sessions} agents={createStarterAgents()} onOpenSession={onOpenSession} />);

    expect(screen.getByTestId('home-running-hotkey-ses_1').textContent).toBe('1');
    expect(screen.getByTestId('home-running-hotkey-ses_2').textContent).toBe('2');

    fireEvent.keyDown(window, { key: '2' });
    expect(onOpenSession).toHaveBeenCalledWith('ses_2');
  });
});
