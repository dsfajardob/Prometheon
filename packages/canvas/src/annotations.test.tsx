import { createRef } from 'react';
import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_ANNOTATION_KEYS,
  THEME_GUARDED_ANCHORS,
  THEME_GUARDED_SURFACE_ANCHORS,
} from '@prometheon/contracts';
import type {
  CompiledThemePack,
  Session,
  SessionTurn,
  ThemeAnnotationAnchor,
  ThemeSlotValues,
  UserQuestion,
} from '@prometheon/contracts';
import {
  createFakeQuestionApiClient,
  createStarterAgents,
  useAttentionStore,
  useConnectionStore,
  useQuestionStore,
} from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import {
  ANNOTATION_MESSAGE_KEYS,
  Annotation,
  AnnotationBudgetProvider,
  Empty,
  EmptyTitle,
  Protected,
  annotationFitsLayout,
  clearActiveThemePack,
  resolveAnnotationText,
  setActiveThemePack,
  setLanguagePack,
  setLocale,
  turnProgressAnchor,
} from '@prometheon/ui';
import { HomeHero } from './home/HomeHero';
import { RunningNowSection } from './home/RunningNowSection';
import { AnswerContext, AnswerGatePanel } from './session/AnswerGatePanel';
import { QuestionSpotlight } from './session/QuestionSpotlight';
import type { QuestionViewProps } from './session/QuestionSpotlight';
import { TurnView } from './session/TurnView';

function makeAnnotationsPack(options?: {
  readonly enabled?: boolean;
  readonly maxPerView?: number;
  readonly anchors?: readonly ThemeAnnotationAnchor[];
  readonly slots?: Partial<ThemeSlotValues>;
}): CompiledThemePack {
  const slots: Partial<ThemeSlotValues> = {
    annotations: options?.enabled === false ? 'off' : 'on',
    ...(options?.maxPerView !== undefined ? { 'annotations.max-per-view': options.maxPerView } : {}),
    ...options?.slots,
  };
  return {
    id: 'test-annotations',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_fx_03',
    stylesheet: '',
    runtime: {
      slots,
      ...(options?.anchors !== undefined ? { annotations: [...options.anchors] } : {}),
    },
  };
}

function makeRunningSession(id: string, title: string): Session {
  return makeSession({
    id,
    title,
    status: 'Running',
    turns: [
      makeTurn({ id: `${id}_t1`, order_index: 0, status: 'Done', title: 'Plan' }),
      makeTurn({
        id: `${id}_t2`,
        order_index: 1,
        status: 'Running',
        title: 'Build',
        agents: [makeExec({ agent_id: 'agt_1', agent_name: 'Builder', status: 'Running' })],
      }),
    ],
  });
}

function makeRect(left: number, top: number, width: number, height: number): DOMRect {
  return {
    x: left,
    y: top,
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    toJSON: (): Record<string, number> => ({ left, top, width, height }),
  };
}

const QUESTION: UserQuestion = {
  id: 'qst_fx03',
  session_id: 'ses_fx03',
  turn_id: 'trn_fx03',
  node_id: 'n_1',
  invocation_id: 'inv_1',
  round_number: 1,
  dedup_key: 'k_fx03',
  prompt_text: 'Which style should we ship?',
  rationale: 'Both meet contrast.',
  choices: ['Paper', 'Carbon'],
  default_answer: 'Paper',
  asked_at_utc_ms: 1,
};

function makeQuestionViewProps(): QuestionViewProps {
  return {
    baseId: 'q-fx03',
    headingRef: createRef<HTMLParagraphElement>(),
    pending: [QUESTION],
    drafts: {},
    busy: false,
    askMore: false,
    cardId: null,
    answerCount: 0,
    waitsForAll: false,
    refusal: null,
    refusedId: undefined,
    footRefusal: null,
    pictureHost: null,
    onDraftChange: vi.fn(),
    onAskMoreChange: vi.fn(),
    onSend: vi.fn(),
  };
}

describe('FX-03 margin notes (Annotation)', () => {
  beforeEach(() => {
    setLanguagePack(null);
    setLocale('en');
    clearActiveThemePack();
    useAttentionStore.setState({ items: [] });
    useConnectionStore.setState({ reach: 'online' });
    useQuestionStore.setState({ sessions: {} });
  });

  afterEach(() => {
    cleanup();
    clearActiveThemePack();
    setLanguagePack(null);
    setLocale('en');
    vi.restoreAllMocks();
  });

  it('covers all 15 contract annotation anchors and matches THEME_ANNOTATION_KEYS', () => {
    expect(THEME_ANNOTATION_ANCHORS).toHaveLength(15);
    expect(Object.keys(ANNOTATION_MESSAGE_KEYS).sort()).toEqual([...THEME_ANNOTATION_ANCHORS].sort());
    for (const anchor of THEME_ANNOTATION_ANCHORS) {
      const contractKey = THEME_ANNOTATION_KEYS[anchor];
      const mappedKey = ANNOTATION_MESSAGE_KEYS[anchor];
      expect(mappedKey === contractKey || mappedKey === `${contractKey}.none`).toBe(true);
    }
    expect(THEME_GUARDED_SURFACE_ANCHORS).toContain('question.recommended');
    expect(THEME_GUARDED_ANCHORS).toEqual([]);
  });

  it('resolves English and installed language pack copy including plural forms', () => {
    expect(resolveAnnotationText('home.live', 'en', 0)).toBe('nothing live');
    expect(resolveAnnotationText('home.live', 'en', 1)).toBe('1 live');
    expect(resolveAnnotationText('home.live', 'en', 4)).toBe('4 live');
    expect(resolveAnnotationText('flow.loop', 'en', 0)).toBe('loops back');
    expect(resolveAnnotationText('flow.loop', 'en', 1)).toBe('up to 1 round');
    expect(resolveAnnotationText('flow.loop', 'en', 3)).toBe('up to 3 rounds');
    expect(resolveAnnotationText('question.recommended', 'en')).toBe('recommended');
    expect(resolveAnnotationText('turns.started', 'en')).toBe('just started');
    expect(resolveAnnotationText('turns.halfway', 'en')).toBe('halfway there');
    expect(resolveAnnotationText('turns.nearly-done', 'en')).toBe('nearly done');

    setLanguagePack({
      language: 'qps',
      name: 'Pseudo',
      messages_hash: 'h-ann',
      messages: {
        'note.home.live.other': '{n} en vivo',
        'note.flow.loop.other': 'hasta {n} rondas',
        'note.question.recommended': 'recomendada',
        'note.turns.halfway': 'a mitad de camino',
        'note.empty.sessions': 'aquí llegarán tus sesiones',
      },
    });
    expect(resolveAnnotationText('home.live', 'qps', 4)).toBe('4 en vivo');
    expect(resolveAnnotationText('flow.loop', 'qps', 2)).toBe('hasta 2 rondas');
    expect(resolveAnnotationText('question.recommended', 'qps')).toBe('recomendada');
    expect(resolveAnnotationText('turns.halfway', 'qps')).toBe('a mitad de camino');
    expect(resolveAnnotationText('empty.sessions', 'qps')).toBe('aquí llegarán tus sesiones');
  });

  it('picks the turn progress anchor from the finished turns, in thirds, and none once all are finished', () => {
    expect(turnProgressAnchor(-1, 3)).toBeNull();
    expect(turnProgressAnchor(0, 0)).toBeNull();
    // Every turn finished: nothing more to say.
    expect(turnProgressAnchor(1, 1)).toBeNull();
    expect(turnProgressAnchor(3, 3)).toBeNull();
    // A one-turn session under way has just started; turn 2 of 2 under way is halfway.
    expect(turnProgressAnchor(0, 1)).toBe('turns.started');
    expect([0, 1].map((done) => turnProgressAnchor(done, 2))).toEqual(['turns.started', 'turns.halfway']);
    expect([0, 1, 2].map((done) => turnProgressAnchor(done, 3))).toEqual([
      'turns.started',
      'turns.halfway',
      'turns.nearly-done',
    ]);
    expect([0, 1, 2, 3, 4, 5].map((done) => turnProgressAnchor(done, 6))).toEqual([
      'turns.started',
      'turns.started',
      'turns.halfway',
      'turns.halfway',
      'turns.nearly-done',
      'turns.nearly-done',
    ]);
  });

  it('checks layout bounds and control overlap in annotationFitsLayout', () => {
    const zero = makeRect(0, 0, 0, 0);
    expect(annotationFitsLayout(zero, zero, [])).toBe(true);

    const bounds = makeRect(0, 0, 400, 100);
    const note = makeRect(120, 20, 80, 20);
    const farControl = makeRect(10, 20, 90, 24);
    const overlappingControl = makeRect(180, 18, 80, 24);
    const overflowingNote = makeRect(350, 20, 80, 20);

    expect(annotationFitsLayout(note, bounds, [farControl])).toBe(true);
    expect(annotationFitsLayout(note, bounds, [overlappingControl])).toBe(false);
    expect(annotationFitsLayout(overflowingNote, bounds, [])).toBe(false);
    expect(annotationFitsLayout(makeRect(200, 20, 80, 20), bounds, [makeRect(100, 20, 100, 20)])).toBe(true);
  });

  it('renders nothing when annotations slot is off (default)', () => {
    render(<Annotation anchor="quota.lowest" testId="note" />);
    expect(screen.queryByTestId('note')).toBeNull();

    setActiveThemePack(makeAnnotationsPack({ enabled: false }));
    render(<Annotation anchor="quota.lowest" testId="note-off" />);
    expect(screen.queryByTestId('note-off')).toBeNull();
  });

  it('renders note with contract part, font-note token, arrow SVG, and repeatsVisibleText aria-hidden', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true }));
    render(
      <AnnotationBudgetProvider>
        <Annotation anchor="quota.lowest" arrow="left" repeatsVisibleText testId="note-hidden" />
        <Annotation anchor="live.streaming" arrow="none" repeatsVisibleText={false} testId="note-visible" />
      </AnnotationBudgetProvider>,
    );

    const hiddenNote = screen.getByTestId('note-hidden');
    expect(hiddenNote.getAttribute('data-part')).toBe('annotation');
    expect(hiddenNote.getAttribute('data-annotation-anchor')).toBe('quota.lowest');
    expect(hiddenNote.getAttribute('aria-hidden')).toBe('true');
    expect(hiddenNote.className).toContain('font-note');
    expect(hiddenNote.className).toContain('text-note');
    expect(hiddenNote.className).toContain('text-primary');
    expect(hiddenNote.className).toContain('pointer-events-none');
    expect(hiddenNote.textContent).toBe('least left');
    expect(hiddenNote.querySelector('svg[data-annotation-arrow="left"]')).not.toBeNull();

    const visibleNote = screen.getByTestId('note-visible');
    expect(visibleNote.getAttribute('aria-hidden')).toBeNull();
    expect(visibleNote.textContent).toBe('streaming');
    expect(visibleNote.querySelector('svg')).toBeNull();
  });

  it('filters anchors by runtime.annotations and enforces annotations.max-per-view with promotion on unmount', () => {
    setActiveThemePack(makeAnnotationsPack({
      enabled: true,
      maxPerView: 2,
      anchors: ['quota.lowest', 'quota.halfway', 'live.streaming'],
    }));

    const tree = (showFirst: boolean): React.ReactElement => (
      <AnnotationBudgetProvider>
        {showFirst ? <Annotation anchor="quota.lowest" testId="n1" /> : null}
        <Annotation anchor="quota.halfway" testId="n2" />
        <Annotation anchor="live.streaming" testId="n3" />
        <Annotation anchor="empty.flows" testId="n-filtered" />
      </AnnotationBudgetProvider>
    );

    const { rerender } = render(tree(true));
    expect(screen.getByTestId('n1')).toBeTruthy();
    expect(screen.getByTestId('n2')).toBeTruthy();
    expect(screen.queryByTestId('n3')).toBeNull();
    expect(screen.queryByTestId('n-filtered')).toBeNull();

    rerender(tree(false));
    expect(screen.queryByTestId('n1')).toBeNull();
    expect(screen.getByTestId('n2')).toBeTruthy();
    expect(screen.getByTestId('n3')).toBeTruthy();
  });

  it('hides an annotation when it overflows its container or overlaps a control', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true }));
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement): DOMRect {
      if (this.dataset['testid'] === 'fit-box') return makeRect(0, 0, 200, 50);
      if (this.dataset['testid'] === 'fit-control') return makeRect(100, 10, 80, 24);
      if (this.dataset['testid'] === 'fit-note') return makeRect(120, 12, 70, 20);
      return makeRect(0, 0, 0, 0);
    });

    render(
      <div data-testid="fit-box">
        <button type="button" data-testid="fit-control">Action</button>
        <Annotation anchor="quota.lowest" testId="fit-note" />
      </div>,
    );

    const note = screen.getByTestId('fit-note');
    expect(note.getAttribute('data-annotation-fit')).toBe('overflow');
    expect(note.getAttribute('aria-hidden')).toBe('true');
    expect(note.className).toContain('invisible');
  });

  it('suppresses question.recommended under <Protected level="guarded"> and all notes under locked (PARTS-05 #99)', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true, maxPerView: 3 }));
    render(
      <AnnotationBudgetProvider>
        <Protected level="guarded" as="div">
          <Annotation anchor="question.recommended" testId="guarded-question" />
        </Protected>
        <Protected level="locked" as="div">
          <Annotation anchor="home.live" count={2} testId="locked-home" />
        </Protected>
        <Annotation anchor="question.recommended" testId="unguarded-question" />
      </AnnotationBudgetProvider>,
    );

    expect(screen.queryByTestId('guarded-question')).toBeNull();
    expect(screen.queryByTestId('locked-home')).toBeNull();
    expect(screen.getByTestId('unguarded-question').textContent).toBe('recommended');
  });

  it('renders translated margin notes when an installed language pack is active', () => {
    setLanguagePack({
      language: 'qps',
      name: 'Pseudo',
      messages_hash: 'h-ann',
      messages: {
        'note.home.live.other': '{n} en vivo',
        'note.turns.halfway': 'a mitad de camino',
      },
    });
    setLocale('qps');
    setActiveThemePack(makeAnnotationsPack({ enabled: true, maxPerView: 2 }));
    render(
      <AnnotationBudgetProvider>
        <Annotation anchor="home.live" count={3} testId="es-home" />
        <Annotation anchor="turns.halfway" testId="es-turn" />
      </AnnotationBudgetProvider>,
    );

    expect(screen.getByTestId('es-home').textContent).toBe('3 en vivo');
    expect(screen.getByTestId('es-turn').textContent).toBe('a mitad de camino');
  });

  it('wires home.live into HomeHero and RunningNowSection without duplicating in hero layout', () => {
    const sessions = [
      makeRunningSession('ses_1', 'One'),
      makeRunningSession('ses_2', 'Two'),
    ];
    const agents = createStarterAgents();

    setActiveThemePack(makeAnnotationsPack({ enabled: true, slots: { 'home.layout': 'hero' } }));
    const heroRender = render(
      <AnnotationBudgetProvider>
        <HomeHero sessions={sessions} />
        <RunningNowSection sessions={sessions} agents={agents} onOpenSession={vi.fn()} />
      </AnnotationBudgetProvider>,
    );
    expect(screen.getByTestId('annotation-home-live').textContent).toBe('2 live');
    expect(screen.getByTestId('annotation-home-live').getAttribute('aria-hidden')).toBe('true');
    expect(screen.queryByTestId('annotation-running-live')).toBeNull();
    heroRender.unmount();

    act(() => {
      setActiveThemePack(makeAnnotationsPack({ enabled: true, slots: { 'home.layout': 'sections' } }));
    });
    render(
      <AnnotationBudgetProvider>
        <RunningNowSection sessions={sessions} agents={agents} onOpenSession={vi.fn()} />
      </AnnotationBudgetProvider>,
    );
    expect(screen.getByTestId('annotation-running-live').textContent).toBe('2 live');
  });

  it('suppresses question.recommended in AnswerGatePanel (guarded) and shows it in unguarded QuestionSpotlight', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true, slots: { 'question.layout': 'spotlight' } }));
    useQuestionStore.setState({
      sessions: { ses_fx03: { questions: [QUESTION], loaded: true, error: null, refusal: null } },
    });
    const client = createFakeQuestionApiClient({ questions: [QUESTION] });

    const guardedRender = render(
      <AnswerContext.Provider value={{ client, focusQuestionId: null, focusQuestion: vi.fn() }}>
        <AnswerGatePanel sessionId="ses_fx03" scope={{ kind: 'turn', turnId: 'trn_fx03' }} />
      </AnswerContext.Provider>,
    );
    expect(screen.getByTestId('answer-panel')).toBeTruthy();
    expect(screen.queryByTestId(`annotation-question-recommended-${QUESTION.id}`)).toBeNull();
    guardedRender.unmount();

    render(<QuestionSpotlight {...makeQuestionViewProps()} />);
    expect(screen.getByTestId(`annotation-question-recommended-${QUESTION.id}`).textContent).toBe('recommended');
  });

  it('wires empty.* margin notes into Empty while staying plain inside Protected', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true, maxPerView: 3 }));
    render(
      <AnnotationBudgetProvider>
        <Empty artSlot="empty.default" testId="e-default"><EmptyTitle>None</EmptyTitle></Empty>
        <Empty artSlot="empty.sessions" testId="e-sessions"><EmptyTitle>No sessions</EmptyTitle></Empty>
        <Empty annotationAnchor="empty.board" testId="e-board"><EmptyTitle>No cards</EmptyTitle></Empty>
        <Protected level="guarded" as="div">
          <Empty artSlot="empty.sessions" testId="e-guarded"><EmptyTitle>Err</EmptyTitle></Empty>
        </Protected>
      </AnnotationBudgetProvider>,
    );

    expect(screen.getByTestId('e-default').querySelector('[data-part="annotation"]')).toBeNull();
    expect(screen.getByTestId('e-sessions').querySelector('[data-annotation-anchor="empty.sessions"]')?.textContent)
      .toBe('your sessions land here');
    expect(screen.getByTestId('e-board').querySelector('[data-annotation-anchor="empty.board"]')?.textContent)
      .toBe('cards land here');
    expect(screen.getByTestId('e-guarded').querySelector('[data-part="annotation"]')).toBeNull();
  });

  it('notes in the TurnView header how far the session got, beside a step under way only', () => {
    setActiveThemePack(makeAnnotationsPack({ enabled: true, maxPerView: 3 }));
    const sessionOf = (statuses: readonly SessionTurn['status'][]) => makeSession({
      id: 'ses_turn_notes',
      turns: statuses.map((status, i) => makeTurn({ id: `t${String(i + 1)}`, order_index: i, title: `Step ${String(i + 1)}`, status })),
    });
    const props = (session: Session, selectedTurnId: string) => ({
      session,
      selectedTurnId,
      agents: createStarterAgents(),
      flows: [],
      visibleViewIds: ['turn'] as const,
      onOpenView: vi.fn(),
      onSelectTurn: vi.fn(),
      onAddTurn: vi.fn(),
    });
    const note = (): string | null => document.querySelector('[data-testid^="annotation-turn-"]')?.textContent ?? null;

    // A one-turn session: just started while it runs; nothing once it is done or failed.
    const { rerender } = render(<TurnView {...props(sessionOf(['Running']), 't1')} />);
    expect(screen.getByTestId('annotation-turn-turns.started').textContent).toBe('just started');
    rerender(<TurnView {...props(sessionOf(['Done']), 't1')} />);
    expect(note()).toBeNull();
    rerender(<TurnView {...props(sessionOf(['Failed']), 't1')} />);
    expect(note()).toBeNull();

    // Turn 2 of 2 waits for you after turn 1 is done: halfway, not nearly done.
    rerender(<TurnView {...props(sessionOf(['Done', 'WaitingForYou']), 't2')} />);
    expect(screen.getByTestId('annotation-turn-turns.halfway').textContent).toBe('halfway there');

    // Two of three done and the last one runs: nearly done; a step still to come says nothing.
    rerender(<TurnView {...props(sessionOf(['Done', 'Done', 'Running']), 't3')} />);
    expect(screen.getByTestId('annotation-turn-turns.nearly-done').textContent).toBe('nearly done');
    rerender(<TurnView {...props(sessionOf(['Done', 'Running', 'Pending']), 't3')} />);
    expect(note()).toBeNull();
  });
});
