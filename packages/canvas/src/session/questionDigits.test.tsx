import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, UserQuestion } from '@prometheon/contracts';
import { KEYBOARD_PREFS_STORAGE_KEY, createFakeQuestionApiClient, useConnectionStore, useQuestionStore } from '@prometheon/domain';
import { ThemePreviewProvider, useListHotkeys } from '@prometheon/ui';
import { AnswerContext, AnswerGatePanel } from './AnswerGatePanel';

const q = (id: string, choices: readonly string[]): UserQuestion => ({
  id, session_id: 'ses_1', turn_id: 'trn_1', node_id: 'n_1', invocation_id: 'inv_1', round_number: 1, dedup_key: `k_${id}`,
  prompt_text: `Which ${id}?`, rationale: `Why ${id}`, choices: [...choices], default_answer: choices[0] ?? 'Ask', asked_at_utc_ms: Number(id.slice(-1)),
});
const COLOR = q('qst_1', ['Ember', 'Slate', 'Sage']);
const SIZE = q('qst_2', ['Small', 'Large']);

/** A theme that numbers lists, as `bitfire` does: a page's numbered list takes the digits from the window. */
const NUMBERED: CompiledThemePack = {
  id: 'numbered', version: '1.0.0', modes: ['light', 'dark'], compiled_hash: 'h_numbered', stylesheet: '', assets: [],
  runtime: { slots: { 'list.hotkeys': 'numbered' }, annotations: [], graph: {}, terminal: {}, art: {}, sounds: {}, icons: {} },
};

/** Stands for Home's numbered sessions table: a window listener on the digits. */
function PageList(props: { readonly onSelect: (index: number) => void }): ReactElement {
  useListHotkeys({ count: 6, onSelect: props.onSelect });
  return <p>sessions</p>;
}

function renderPanel(questions: readonly UserQuestion[], extra?: ReactElement) {
  const fake = createFakeQuestionApiClient({ questions });
  const client = { ...fake, answerQuestions: vi.fn(fake.answerQuestions) };
  useQuestionStore.setState({ sessions: { ses_1: { questions, loaded: true, error: null, refusal: null } } });
  render(
    <ThemePreviewProvider pack={NUMBERED} mode="dark">
      {extra}
      <AnswerContext value={{ client, focusQuestionId: null, focusQuestion: vi.fn() }}>
        <AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
      </AnswerContext>
    </ThemePreviewProvider>,
  );
  return { client };
}

const radio = (questionId: string, name: string | RegExp): HTMLInputElement => {
  const found = within(screen.getByTestId(`answer-question-${questionId}`)).getByRole('radio', { name });
  if (!(found instanceof HTMLInputElement)) throw new Error('not a radio');
  return found;
};

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  window.localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);
  useConnectionStore.setState({ reach: 'online' });
});
afterEach(() => {
  cleanup();
  window.localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);
  useQuestionStore.setState({ sessions: {} });
});

describe('digits in the question form', () => {
  it('picks the second choice from the first radio, moves the focus there and sends nothing', () => {
    const { client } = renderPanel([COLOR]);
    const first = radio('qst_1', /^Ember/);
    first.focus();
    expect(fireEvent.keyDown(first, { key: '2' })).toBe(false);
    expect(radio('qst_1', 'Slate').checked).toBe(true);
    expect(document.activeElement).toBe(radio('qst_1', 'Slate'));
    expect(client.answerQuestions).not.toHaveBeenCalled();
    // A digit past the options, or with a modifier, picks nothing.
    expect(fireEvent.keyDown(radio('qst_1', 'Slate'), { key: '9' })).toBe(true);
    expect(fireEvent.keyDown(radio('qst_1', 'Slate'), { key: '1', metaKey: true })).toBe(true);
    expect(radio('qst_1', 'Slate').checked).toBe(true);
  });

  it('types a digit in the free-text field instead of picking', () => {
    renderPanel([COLOR]);
    const first = radio('qst_1', /^Ember/);
    first.focus();
    // "Something else" is the fourth option.
    fireEvent.keyDown(first, { key: '4' });
    expect(radio('qst_1', 'Something else').checked).toBe(true);
    const box = screen.getByTestId('answer-text-qst_1');
    expect(fireEvent.keyDown(box, { key: '2' })).toBe(true);
    expect(radio('qst_1', 'Something else').checked).toBe(true);
  });

  it('gives the digit to the question holding the focus, and to the first one from a button', () => {
    renderPanel([COLOR, SIZE]);
    const small = radio('qst_2', /^Small/);
    small.focus();
    fireEvent.keyDown(small, { key: '2' });
    expect(radio('qst_2', 'Large').checked).toBe(true);
    expect([/^Ember/, 'Slate', 'Sage'].some((name) => radio('qst_1', name).checked)).toBe(false);
    fireEvent.keyDown(screen.getByTestId('answer-you-decide-rest'), { key: '3' });
    expect(radio('qst_1', 'Sage').checked).toBe(true);
    expect(radio('qst_2', 'Large').checked).toBe(true);
  });

  it('works in a numbered theme inside the guarded card, and a numbered list of the page never takes the same key', () => {
    const onSelect = vi.fn();
    renderPanel([COLOR], <PageList onSelect={onSelect} />);
    // The guarded card draws no numbers (D-099): the keys work without them.
    expect(screen.getByTestId('answer-panel').querySelector('kbd')).toBeNull();
    const first = radio('qst_1', /^Ember/);
    first.focus();
    fireEvent.keyDown(first, { key: '2' });
    expect(radio('qst_1', 'Slate').checked).toBe(true);
    expect(onSelect).not.toHaveBeenCalled();
    // Outside the card the page's list still has its digits.
    fireEvent.keyDown(document.body, { key: '2' });
    expect(onSelect).toHaveBeenCalledWith(1);
  });

  it('picks nothing while single-key shortcuts are off', () => {
    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    renderPanel([COLOR]);
    const first = radio('qst_1', /^Ember/);
    first.focus();
    expect(fireEvent.keyDown(first, { key: '2' })).toBe(true);
    expect(radio('qst_1', 'Slate').checked).toBe(false);
  });
});
