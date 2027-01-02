import { createRef } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, UserQuestion } from '@prometheon/contracts';
import { THEME_GUARDED_SLOTS } from '@prometheon/contracts';
import { createFakeQuestionApiClient, useConnectionStore, useQuestionStore } from '@prometheon/domain';
import {
  AttachmentHostContext,
  ThemePreviewProvider,
  clearActiveThemePack,
  setActiveThemePack,
} from '@prometheon/ui';
import type { AttachmentHost } from '@prometheon/ui';
import { AnswerContext, AnswerGatePanel } from './AnswerGatePanel';
import { QUESTION_ANSWER_MAX_CHARS, QuestionSpotlight } from './QuestionSpotlight';
import type { QuestionDraft } from './QuestionSpotlight';

const QUESTION: UserQuestion = {
  id: 'qst_1',
  session_id: 'ses_1',
  turn_id: 'trn_1',
  node_id: 'n_1',
  invocation_id: 'inv_1',
  round_number: 1,
  dedup_key: 'k_1',
  prompt_text: 'Which color should the button use?',
  rationale: 'Both pass contrast.',
  choices: ['Ember', 'Slate', 'Sage'],
  default_answer: 'Ember',
  asked_at_utc_ms: 1,
};

function makeSpotlightPack(overrides?: {
  readonly layout?: 'form' | 'spotlight';
  readonly art?: 'none' | 'picture';
  readonly includeArtAsset?: boolean;
}): CompiledThemePack {
  const layout = overrides?.layout ?? 'spotlight';
  const art = overrides?.art ?? 'none';
  const includeArtAsset = overrides?.includeArtAsset ?? false;
  return {
    id: 'kiln',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_kiln_spotlight',
    stylesheet: '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.7 0.2 35); } }',
    assets: includeArtAsset
      ? [{ id: 'q_art', hash: 'h_art', media_type: 'image/webp', path: '/api/themes/kiln/assets/q_art.webp' }]
      : [],
    runtime: {
      slots: {
        'question.layout': layout,
        'question.art': art,
      },
      annotations: [],
      graph: {},
      terminal: {},
      art: includeArtAsset ? { 'question.art': { image: 'q_art' } } : {},
      sounds: {},
      icons: {},
    },
  };
}

function renderAnswerPanel(pack: CompiledThemePack): ReturnType<typeof render> {
  useQuestionStore.setState({
    sessions: { ses_1: { questions: [QUESTION], loaded: true, error: null, refusal: null } },
  });
  return render(
    <ThemePreviewProvider pack={pack} mode="dark" resolveAsset={(path) => `http://127.0.0.1:4199${path}`}>
      <AnswerContext value={{ client: createFakeQuestionApiClient({ questions: [QUESTION] }), focusQuestionId: null, focusQuestion: vi.fn() }}>
        <AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
      </AnswerContext>
    </ThemePreviewProvider>,
  );
}

beforeEach(() => {
  useConnectionStore.setState({ reach: 'online' });
  useQuestionStore.setState({ sessions: {} });
  clearActiveThemePack();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  useQuestionStore.setState({ sessions: {} });
  useConnectionStore.setState({ reach: 'online' });
  vi.doUnmock('@prometheon/contracts');
  vi.resetModules();
});

describe('QuestionSpotlight', () => {
  it('renders question-title, two-column answer-key tiles, default marker, and keeps same test ids', () => {
    const onDraftChange = vi.fn();
    const onAskMoreChange = vi.fn();
    const onSend = vi.fn();
    render(
      <QuestionSpotlight
        baseId="q-base"
        headingRef={createRef<HTMLParagraphElement>()}
        pending={[QUESTION]}
        drafts={{ qst_1: { pick: 'choice:0', text: '', pictures: [] } }}
        busy={false}
        askMore={false}
        cardId={null}
        answerCount={1}
        waitsForAll={false}
        refusal={null}
        refusedId={undefined}
        footRefusal={null}
        pictureHost={null}
        onDraftChange={onDraftChange}
        onAskMoreChange={onAskMoreChange}
        onSend={onSend}
      />,
    );

    const root = screen.getByTestId('answer-question-qst_1');
    const title = root.querySelector('[data-part="question-title"]');
    expect(title).not.toBeNull();
    expect(title?.textContent).toBe(QUESTION.prompt_text);

    const radioGroup = screen.getByRole('radiogroup');
    expect(radioGroup.className).toContain('grid-cols-2');

    const keys = Array.from(root.querySelectorAll('[data-part="answer-key"]'));
    expect(keys).toHaveLength(5);
    expect(keys[0]?.getAttribute('data-state')).toBe('selected');
    expect(keys[1]?.getAttribute('data-state')).toBeNull();
    expect(keys[0]?.textContent).toContain('Default');

    fireEvent.click(screen.getByRole('radio', { name: 'Slate' }));
    expect(onDraftChange).toHaveBeenCalledWith('qst_1', { pick: 'choice:1' });

    fireEvent.click(screen.getByTestId('answer-send'));
    expect(onSend).toHaveBeenCalledWith(false);

    fireEvent.click(screen.getByTestId('answer-you-decide-rest'));
    expect(onSend).toHaveBeenCalledWith(true);

    fireEvent.click(screen.getByRole('checkbox', { name: 'Ask me more if needed' }));
    expect(onAskMoreChange).toHaveBeenCalledWith(true);
  });

  it('supports arrow-key navigation across answer keys', () => {
    const onDraftChange = vi.fn();
    render(
      <QuestionSpotlight
        baseId="q-nav"
        headingRef={createRef<HTMLParagraphElement>()}
        pending={[QUESTION]}
        drafts={{ qst_1: { pick: 'choice:0', text: '', pictures: [] } }}
        busy={false}
        askMore={false}
        cardId={null}
        answerCount={1}
        waitsForAll={false}
        refusal={null}
        refusedId={undefined}
        footRefusal={null}
        pictureHost={null}
        onDraftChange={onDraftChange}
        onAskMoreChange={vi.fn()}
        onSend={vi.fn()}
      />,
    );

    const first = screen.getByRole('radio', { name: /Ember/ });
    fireEvent.keyDown(first, { key: 'ArrowRight' });
    expect(onDraftChange).toHaveBeenCalledWith('qst_1', { pick: 'choice:1' });
  });

  it('renders free-text input, handles Ctrl/Cmd+Enter submit, validates length, and shows refusals', () => {
    const onSend = vi.fn();
    const onDraftChange = vi.fn();
    const overLimit = 'a'.repeat(QUESTION_ANSWER_MAX_CHARS + 1);
    const drafts: Readonly<Record<string, QuestionDraft>> = {
      qst_1: { pick: 'free_text', text: overLimit, pictures: [] },
    };
    const upload = vi.fn<AttachmentHost['upload']>();
    const pictureHost: AttachmentHost = { upload, url: (hash) => `http://daemon.test/api/assets/${hash}` };
    render(
      <AttachmentHostContext value={pictureHost}>
        <QuestionSpotlight
          baseId="q-free"
          headingRef={createRef<HTMLParagraphElement>()}
          pending={[QUESTION]}
          drafts={drafts}
          busy={false}
          askMore={false}
          cardId={null}
          answerCount={0}
          waitsForAll={true}
          refusal={{ kind: 'invalid', cardId: null, field: 'answers[0]', detail: 'Answer rejected by daemon' }}
          refusedId="qst_1"
          footRefusal="Session refused request"
          pictureHost={pictureHost}
          onDraftChange={onDraftChange}
          onAskMoreChange={vi.fn()}
          onSend={onSend}
        />
      </AttachmentHostContext>,
    );

    const textarea = screen.getByTestId('answer-text-qst_1');
    expect(textarea.getAttribute('aria-invalid')).toBe('true');
    expect(screen.getByTestId('answer-pictures-qst_1')).toBeTruthy();
    expect(screen.getByText(/at most 2000 characters/i)).toBeTruthy();
    expect(screen.getByText('Answer rejected by daemon')).toBeTruthy();
    expect(screen.getByText('Session refused request')).toBeTruthy();
    expect(screen.getByText(/once every question is answered/i)).toBeTruthy();
    expect(screen.getByTestId('answer-send').hasAttribute('disabled')).toBe(true);

    fireEvent.keyDown(textarea, { key: 'Enter', metaKey: true });
    expect(onSend).toHaveBeenCalledWith(false);
  });

  it('disables submit buttons while offline and hides askMore for card scope', () => {
    useConnectionStore.setState({ reach: 'offline' });
    render(
      <QuestionSpotlight
        baseId="q-offline"
        headingRef={createRef<HTMLParagraphElement>()}
        pending={[QUESTION]}
        drafts={{ qst_1: { pick: 'choice:0', text: '', pictures: [] } }}
        busy={false}
        askMore={false}
        cardId="crd_1"
        answerCount={1}
        waitsForAll={false}
        refusal={null}
        refusedId={undefined}
        footRefusal={null}
        pictureHost={null}
        onDraftChange={vi.fn()}
        onAskMoreChange={vi.fn()}
        onSend={vi.fn()}
      />,
    );

    expect(screen.getByTestId('answer-send').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('answer-you-decide-rest').hasAttribute('disabled')).toBe(true);
    expect(screen.queryByRole('checkbox')).toBeNull();
  });

  it('renders nothing-waiting state and question.art when the slot requests a picture', () => {
    const pack = makeSpotlightPack({ layout: 'spotlight', art: 'picture', includeArtAsset: true });
    render(
      <ThemePreviewProvider pack={pack} mode="dark" resolveAsset={(path) => `http://127.0.0.1:4199${path}`}>
        <QuestionSpotlight
          baseId="q-empty"
          headingRef={createRef<HTMLParagraphElement>()}
          pending={[]}
          drafts={{}}
          busy={false}
          askMore={false}
          cardId={null}
          answerCount={0}
          waitsForAll={false}
          refusal={null}
          refusedId={undefined}
          footRefusal={null}
          pictureHost={null}
          onDraftChange={vi.fn()}
          onAskMoreChange={vi.fn()}
          onSend={vi.fn()}
        />
      </ThemePreviewProvider>,
    );

    expect(screen.getByText('Nothing waits for your answer.')).toBeTruthy();
    expect(screen.getByTestId('question-art')).toBeTruthy();
  });
});

describe('AnswerGatePanel guarded layout slot', () => {
  it('keeps the form layout unchanged when question.layout is form', () => {
    renderAnswerPanel(makeSpotlightPack({ layout: 'form' }));
    const panel = screen.getByTestId('answer-panel');
    expect(panel.getAttribute('data-protected')).toBe('guarded');
    expect(panel.querySelector('[data-question-layout="spotlight"]')).toBeNull();
    expect(panel.querySelector('[data-part="question-title"]')).toBeNull();
    expect(panel.querySelector('[data-part="answer-key"]')).toBeNull();
  });

  it('ignores question.layout: spotlight while THEME_GUARDED_SLOTS ships empty (D-099 / §G Q1)', () => {
    expect(THEME_GUARDED_SLOTS).toEqual([]);
    renderAnswerPanel(makeSpotlightPack({ layout: 'spotlight', art: 'picture', includeArtAsset: true }));
    const panel = screen.getByTestId('answer-panel');
    expect(panel.getAttribute('data-protected')).toBe('guarded');
    expect(panel.querySelector('[data-question-layout="spotlight"]')).toBeNull();
    expect(panel.querySelector('[data-part="question-title"]')).toBeNull();
    expect(panel.querySelector('[data-part="answer-key"]')).toBeNull();
    expect(screen.queryByTestId('question-art')).toBeNull();
  });

  it('switches to QuestionSpotlight inside <Protected level="guarded"> once guarded.slots lists question.layout', async () => {
    vi.resetModules();
    vi.doMock('@prometheon/contracts', async (importOriginal) => {
      const actual = await importOriginal<typeof import('@prometheon/contracts')>();
      return { ...actual, THEME_GUARDED_SLOTS: ['question.layout', 'question.art'] };
    });

    const ui = await import('@prometheon/ui');
    const domain = await import('@prometheon/domain');
    const panelModule = await import('./AnswerGatePanel');

    const answerQuestions = vi.fn().mockResolvedValue({ answers: [], pending: [] });
    const fakeClient = { ...domain.createFakeQuestionApiClient({ questions: [QUESTION] }), answerQuestions };

    domain.useQuestionStore.setState({
      sessions: { ses_1: { questions: [QUESTION], loaded: true, error: null, refusal: null } },
    });

    const pack = makeSpotlightPack({ layout: 'spotlight', art: 'picture', includeArtAsset: true });
    act(() => {
      ui.setActiveThemePack(pack, { resolveAsset: (path) => `http://127.0.0.1:4199${path}` });
    });

    function App(): ReactElement {
      return (
        <panelModule.AnswerContext value={{ client: fakeClient, focusQuestionId: null, focusQuestion: vi.fn() }}>
          <panelModule.AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
        </panelModule.AnswerContext>
      );
    }

    render(<App />);
    const panel = screen.getByTestId('answer-panel');
    expect(panel.getAttribute('data-protected')).toBe('guarded');
    expect(panel.querySelector('[data-question-layout="spotlight"]')).not.toBeNull();
    expect(panel.querySelector('[data-part="question-title"]')?.textContent).toBe(QUESTION.prompt_text);
    expect(panel.querySelectorAll('[data-part="answer-key"]')).toHaveLength(5);
    expect(screen.getByTestId('question-art')).toBeTruthy();

    fireEvent.click(screen.getByRole('radio', { name: 'Sage' }));
    fireEvent.click(screen.getByTestId('answer-send'));
    await waitFor(() => {
      expect(answerQuestions).toHaveBeenCalledWith('ses_1', {
        answers: [{ question_id: 'qst_1', mode: 'choice', answer: 'Sage' }],
      });
    });

    act(() => {
      setActiveThemePack(pack);
      ui.clearActiveThemePack();
      clearActiveThemePack();
      domain.useQuestionStore.setState({ sessions: {} });
    });
  });
});
