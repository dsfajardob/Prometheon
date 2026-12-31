import { createRef, useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, SearchHit, SearchResponse, SettingsSectionPlugin, ThemeSlotValues, UserQuestion } from '@prometheon/contracts';
import { THEME_GUARDED_SLOTS } from '@prometheon/contracts';
import {
  KEYBOARD_PREFS_STORAGE_KEY,
  KEYBOARD_SHORTCUTS,
  useQuestionStore,
} from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import {
  Button,
  Protected,
  clearActiveThemePack,
  setActiveThemePack,
  useListHotkeys,
} from '@prometheon/ui';
import { GlobalCommandPalette } from './search/GlobalCommandPalette';
import type { PaletteEntry } from './search/GlobalCommandPalette';
import { KeyboardShortcutsModal, useAppShortcuts } from './search/KeyboardShortcutsModal';
import type { ThisSessionCommands } from './search/sessionCommands';
import { QuestionSpotlight } from './session/QuestionSpotlight';
import { ShellLayout } from './shell/ShellLayout';

const WAITING_ITEM: AttentionRow = {
  id: 'att_1',
  kind: 'HumanReviewGate',
  session_id: 'ses_1',
  session_title: 'Checkout',
  project_name: 'Shop',
  turn_id: 'trn_1',
  sentence: 'Turn “Review” waits for you',
  action_label: 'Review',
  waiting_since_utc_ms: 1,
};

const APPEARANCE_SECTION: SettingsSectionPlugin = {
  id: 'appearance',
  label: 'Appearance',
  order: 1,
  loadComponent: () => Promise.resolve({ default: (): ReactElement => <div /> }),
  searchEntries: () => [{ id: 'theme', label: 'Theme mode', keywords: ['dark', 'light', 'theme'] }],
};

const CARD_HIT: SearchHit = {
  kind: 'card',
  title: 'Luhn check',
  snippet: 'Validate the luhn digit',
  matches: [{ start: 13, end: 17 }],
  location_label: 'Shop › Checkout › C-1',
  target: { project_id: 'prj_1', session_id: 'ses_1', card_id: 'crd_1' },
  updated_at_utc_ms: 1,
};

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

const SECOND_QUESTION: UserQuestion = {
  ...QUESTION,
  id: 'qst_2',
  dedup_key: 'k_2',
  prompt_text: 'Which border style?',
  choices: ['Solid', 'Dashed'],
  default_answer: 'Solid',
};

function makePack(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'bitfire',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_bitfire_alts06',
    stylesheet: '',
    runtime: { slots },
  };
}

function ShellHarness(props: {
  readonly calls: string[];
  readonly search?: (q: string) => Promise<SearchResponse>;
  readonly entries?: readonly PaletteEntry[];
  readonly onEnterSafeTheme?: () => void;
  readonly thisSession?: ThisSessionCommands;
}): ReactElement {
  const [open, setOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  useAppShortcuts({
    onPalette: () => { setOpen((was) => !was); },
    onShortcuts: () => { setShortcutsOpen(true); },
    onSidebar: () => undefined,
    onGo: (page) => { props.calls.push(`go:${page}`); },
  });
  return (
    <ShellLayout
      main={
        <div>
          <button type="button" data-testid="opener-btn">Opener</button>
          <input aria-label="Notes" data-testid="notes-input" />
        </div>
      }
      overlays={
        <>
          <GlobalCommandPalette
            open={open}
            onOpenChange={setOpen}
            search={props.search}
            settingsSections={[APPEARANCE_SECTION]}
            needsYou={[WAITING_ITEM]}
            onGoTo={(page) => { props.calls.push(`page:${page}`); }}
            onStartSession={() => { props.calls.push('new-session'); }}
            onOpenSettings={(sectionId) => { props.calls.push(`settings:${sectionId}`); }}
            onOpenNeedsYou={(item) => { props.calls.push(`needs:${item.id}`); }}
            onOpenHit={(hit) => { props.calls.push(`hit:${hit.kind}:${hit.target.card_id ?? ''}`); }}
            onEnterSafeTheme={props.onEnterSafeTheme}
            entries={props.entries}
            thisSession={props.thisSession}
          />
          <KeyboardShortcutsModal open={shortcutsOpen} onOpenChange={setShortcutsOpen} />
        </>
      }
    />
  );
}

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
  useQuestionStore.setState({ sessions: {} });
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  useQuestionStore.setState({ sessions: {} });
  vi.useRealTimers();
  vi.doUnmock('@prometheon/contracts');
  vi.resetModules();
});

describe('ALTS-06 command.model: line, kbd.hints, and list.hotkeys', () => {
  it('registers command-line shortcut and keeps defaults unchanged', () => {
    const entry = KEYBOARD_SHORTCUTS.find((s) => s.id === 'command-line');
    expect(entry).toEqual({
      id: 'command-line',
      scope: 'everywhere',
      keys: ['/'],
      description: 'Type a command in the command line',
      singleKey: true,
    });

    const calls: string[] = [];
    render(<ShellHarness calls={calls} />);
    expect(screen.queryByTestId('command-line')).toBeNull();
    expect(document.querySelector('[data-shell-region="footer"]')).toBeNull();

    // `/` does not open the modal palette when command.model is palette.
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.queryByTestId('global-command-palette')).toBeNull();

    // `?` shortcuts modal renders the catalog label for command-line.
    fireEvent.keyDown(window, { key: '?' });
    expect(screen.getByTestId('shortcut-command-line').textContent).toContain('Type a command in the command line');
  });

  it('portals CommandLine into ShellLayout footer, never shows modal dialog, and handles Mod+K, /, guards, and Escape focus return', () => {
    setActiveThemePack(makePack({ 'command.model': 'line' }));
    const calls: string[] = [];
    const canvasSlash = vi.fn();
    window.addEventListener('keydown', canvasSlash);

    render(<ShellHarness calls={calls} />);

    const footer = document.querySelector('[data-shell-region="footer"]');
    const line = screen.getByTestId('command-line');
    expect(footer).not.toBeNull();
    expect(footer?.getAttribute('data-command-model')).toBe('line');
    expect(footer?.contains(line)).toBe(true);
    expect(line.getAttribute('data-part')).toBe('command-line');
    expect(screen.queryByTestId('global-command-palette')).toBeNull();
    expect(screen.getByTestId('command-line-hint').textContent).toContain('/');
    expect(screen.queryByTestId('command-line-results')).toBeNull();

    const opener = screen.getByTestId('opener-btn');
    opener.focus();

    // `/` opens the command line, focuses input, and stops propagation before canvas listeners.
    fireEvent.keyDown(opener, { key: '/' });
    expect(canvasSlash).not.toHaveBeenCalled();
    expect(screen.queryByTestId('global-command-palette')).toBeNull();
    expect(screen.getByTestId('command-line-results')).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByTestId('global-command-input'));
    expect(line.getAttribute('data-state')).toContain('open');

    // Escape closes and returns focus to opener.
    fireEvent.keyDown(screen.getByTestId('global-command-input'), { key: 'Escape' });
    expect(screen.queryByTestId('command-line-results')).toBeNull();
    expect(document.activeElement).toBe(opener);

    // `/` is ignored inside editable inputs and when single-key shortcuts are off.
    const notes = screen.getByTestId('notes-input');
    notes.focus();
    fireEvent.keyDown(notes, { key: '/' });
    expect(screen.queryByTestId('command-line-results')).toBeNull();
    notes.blur();

    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.queryByTestId('command-line-results')).toBeNull();
    window.localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);

    // Mod+K opens the command line even from an editable field.
    notes.focus();
    fireEvent.keyDown(notes, { key: 'k', metaKey: true });
    expect(screen.getByTestId('command-line-results')).toBeTruthy();
    expect(screen.queryByTestId('global-command-palette')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('global-command-input'));

    window.removeEventListener('keydown', canvasSlash);
  });

  it('navigates and executes commands with ArrowDown, ArrowUp, Home, End, Enter, click, and debounced search', async () => {
    setActiveThemePack(makePack({ 'command.model': 'line' }));
    const calls: string[] = [];
    const onEnterSafeTheme = vi.fn();
    const entries: PaletteEntry[] = [
      { id: 'tpl_fix', group: 'Templates', label: 'Small fix', keywords: ['small fix', 'template'], hint: 'Use template', onSelect: () => { calls.push('template'); } },
    ];
    const search = vi.fn((q: string) => Promise.resolve<SearchResponse>({
      hits: q === 'luhn' ? [CARD_HIT] : [],
      next_cursor: null,
      index: { stale: true, behind_count: 2, rebuilding: false, last_rebuilt_utc_ms: 1 },
    }));

    render(<ShellHarness calls={calls} search={search} entries={entries} onEnterSafeTheme={onEnterSafeTheme} />);

    // Arrow navigation + Enter selects the second row (after Home).
    fireEvent.keyDown(window, { key: '/' });
    const input = screen.getByTestId('global-command-input');
    const results = screen.getByTestId('command-line-results');
    expect(results.querySelector('[data-part="menu-label"]')).not.toBeNull();
    expect(screen.getByTestId('command-line-count').textContent).toMatch(/match/i);

    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'ArrowUp' });
    fireEvent.keyDown(input, { key: 'Home' });
    const firstOption = results.querySelectorAll('[role="option"]')[0];
    expect(firstOption?.getAttribute('aria-selected')).toBe('true');

    fireEvent.keyDown(input, { key: 'End' });
    const allOptions = results.querySelectorAll('[role="option"]');
    expect(allOptions[allOptions.length - 1]?.getAttribute('aria-selected')).toBe('true');

    fireEvent.keyDown(input, { key: 'Enter' });
    expect(calls).toEqual(['needs:att_1']);
    expect(screen.queryByTestId('command-line-results')).toBeNull();

    // Filter custom entry and execute via mouseDown + click.
    fireEvent.keyDown(window, { key: '/' });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'small' } });
    const tplRow = screen.getByTestId('palette-entry-tpl_fix');
    fireEvent.mouseDown(tplRow);
    fireEvent.click(tplRow);
    expect(calls).toEqual(['needs:att_1', 'template']);

    // Filter safe-theme action and execute via Enter.
    fireEvent.keyDown(window, { key: '/' });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'safe' } });
    fireEvent.keyDown(screen.getByTestId('global-command-input'), { key: 'Enter' });
    expect(onEnterSafeTheme).toHaveBeenCalledTimes(1);

    // Filter settings hit.
    fireEvent.keyDown(window, { key: '/' });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'dark' } });
    fireEvent.click(screen.getByTestId('palette-setting-appearance-theme'));
    expect(calls).toEqual(['needs:att_1', 'template', 'settings:appearance']);

    // No-match empty message.
    fireEvent.keyDown(window, { key: '/' });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'zzzz-no-such-cmd' } });
    expect(screen.getByTestId('command-line-empty').textContent).toContain('zzzz-no-such-cmd');

    // Debounced daemon search hit + stale index notice.
    vi.useFakeTimers();
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'luhn' } });
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    vi.useRealTimers();
    const hit = await screen.findByTestId('palette-hit-card-0');
    expect(screen.getByTestId('palette-index-stale')).toBeTruthy();
    fireEvent.click(hit);
    expect(calls).toEqual(['needs:att_1', 'template', 'settings:appearance', 'hit:card:crd_1']);

    await waitFor(() => { expect(search).toHaveBeenCalledWith('luhn'); });
  });

  it('lists the open session views first as the palette does, and runs Board on boa + Enter (R17)', () => {
    setActiveThemePack(makePack({ 'command.model': 'line' }));
    const opened: string[] = [];
    const thisSession: ThisSessionCommands = {
      views: [
        { id: 'session-view-summary', viewId: 'summary', label: 'Summary', keywords: ['Summary', 'summary'], current: true },
        { id: 'session-view-board', viewId: 'board', label: 'Board', keywords: ['Board', 'board'], current: false },
      ],
      onOpenView: (viewId) => { opened.push(viewId); },
    };
    render(<ShellHarness calls={[]} thisSession={thisSession} />);
    fireEvent.keyDown(window, { key: '/' });
    const results = screen.getByTestId('command-line-results');
    const first = results.querySelector('[role="group"]');
    expect(first?.getAttribute('aria-label')).toBe('This session');
    expect([...(first?.querySelectorAll('[role="option"]') ?? [])].map((row) => row.getAttribute('data-testid')))
      .toEqual(['palette-session-view-summary', 'palette-session-view-board']);
    expect(screen.getByTestId('palette-session-view-summary').textContent).toContain('Shown now');
    // Enter on the view on screen only closes the line.
    const input = screen.getByTestId('global-command-input');
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(opened).toEqual([]);
    expect(screen.queryByTestId('command-line-results')).toBeNull();

    fireEvent.keyDown(window, { key: '/' });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'boa' } });
    expect(screen.queryByTestId('palette-session-view-summary')).toBeNull();
    fireEvent.keyDown(screen.getByTestId('global-command-input'), { key: 'Enter' });
    expect(opened).toEqual(['board']);
    expect(screen.queryByTestId('command-line-results')).toBeNull();
  });

  it('shows shortcut hints on Button only when kbd.hints is actions and respects icon sizes and Protected', () => {
    render(
      <>
        <Button testId="btn-off" shortcut="⌘S">Save</Button>
        <Button testId="btn-off-icon" size="icon" shortcut="⌘R" ariaLabel="Refresh">R</Button>
      </>,
    );
    expect(screen.getByTestId('btn-off').querySelector('kbd')).toBeNull();
    expect(screen.getByTestId('btn-off').getAttribute('title')).toBeNull();

    cleanup();
    setActiveThemePack(makePack({ 'kbd.hints': 'actions' }));
    render(
      <>
        <Button testId="btn-on" shortcut="⌘S">Save</Button>
        <Button testId="btn-titled" shortcut="⌘S" title="Custom title">Save</Button>
        <Button testId="btn-icon" size="icon" shortcut="⌘R" ariaLabel="Refresh">R</Button>
        <Protected level="locked" as="div">
          <Button testId="btn-locked" shortcut="⌘S">Locked</Button>
        </Protected>
      </>,
    );

    const on = screen.getByTestId('btn-on');
    const kbd = on.querySelector('kbd[data-shortcut-hint="true"]');
    expect(kbd?.getAttribute('data-part')).toBe('kbd');
    expect(kbd?.textContent).toBe('⌘S');
    expect(on.getAttribute('title')).toBe('Shortcut: ⌘S');

    expect(screen.getByTestId('btn-titled').getAttribute('title')).toBe('Custom title');

    // Icon-only button keeps square box clean while exposing the title hint.
    const iconBtn = screen.getByTestId('btn-icon');
    expect(iconBtn.querySelector('kbd')).toBeNull();
    expect(iconBtn.getAttribute('title')).toBe('Shortcut: ⌘R');

    // Locked protected surface ignores kbd.hints.
    expect(screen.getByTestId('btn-locked').querySelector('kbd')).toBeNull();
  });

  it('numbers up to 9 rows with useListHotkeys and guards editable focus, modifiers, and dialogs', () => {
    const picks: number[] = [];
    function ChoiceList(props: { readonly count: number; readonly canTrigger?: () => boolean }): ReactElement {
      const hotkeys = useListHotkeys({
        count: props.count,
        canTrigger: props.canTrigger,
        onSelect: (index) => { picks.push(index); },
      });
      return (
        <div>
          <input data-testid="list-input" />
          <ul data-testid="choice-list" data-active={String(hotkeys.active)} data-numbered={String(hotkeys.numberedCount)}>
            {Array.from({ length: props.count }, (_, i) => {
              const key = hotkeys.hotkeyFor(i);
              return (
                <li key={i} data-testid={`row-${String(i)}`}>
                  {key !== null ? <kbd data-testid={`badge-${String(i)}`}>{key}</kbd> : null}
                  Item {i}
                </li>
              );
            })}
          </ul>
        </div>
      );
    }

    // Off by default.
    render(<ChoiceList count={12} />);
    expect(screen.getByTestId('choice-list').getAttribute('data-active')).toBe('false');
    fireEvent.keyDown(window, { key: '1' });
    expect(picks).toEqual([]);

    // Active when numbered: caps badges and handling at 9 rows.
    act(() => {
      setActiveThemePack(makePack({ 'list.hotkeys': 'numbered' }));
    });
    expect(screen.getByTestId('choice-list').getAttribute('data-active')).toBe('true');
    expect(screen.getByTestId('choice-list').getAttribute('data-numbered')).toBe('9');
    expect(screen.getByTestId('badge-0').textContent).toBe('1');
    expect(screen.getByTestId('badge-8').textContent).toBe('9');
    expect(screen.queryByTestId('badge-9')).toBeNull();

    fireEvent.keyDown(window, { key: '1' });
    fireEvent.keyDown(window, { key: '9' });
    fireEvent.keyDown(window, { key: '0' });
    expect(picks).toEqual([0, 8]);

    // Guards editable focus and modifier keys.
    const input = screen.getByTestId('list-input');
    input.focus();
    fireEvent.keyDown(input, { key: '2' });
    input.blur();
    fireEvent.keyDown(window, { key: '2', ctrlKey: true });
    fireEvent.keyDown(window, { key: '2', metaKey: true });
    fireEvent.keyDown(window, { key: '2', altKey: true });
    fireEvent.keyDown(window, { key: '2', shiftKey: true });
    expect(picks).toEqual([0, 8]);

    // Guards open dialogs.
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.appendChild(dialog);
    fireEvent.keyDown(window, { key: '3' });
    dialog.remove();
    expect(picks).toEqual([0, 8]);

    // Respects canTrigger callback.
    cleanup();
    render(<ChoiceList count={4} canTrigger={() => false} />);
    fireEvent.keyDown(window, { key: '1' });
    expect(picks).toEqual([0, 8]);
  });

  it('numbers only the first pending question in QuestionSpotlight when list.hotkeys is numbered', () => {
    setActiveThemePack(makePack({ 'list.hotkeys': 'numbered' }));
    const onDraftChange = vi.fn();
    render(
      <QuestionSpotlight
        baseId="q-hotkeys"
        headingRef={createRef<HTMLParagraphElement>()}
        pending={[QUESTION, SECOND_QUESTION]}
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
        onDraftChange={onDraftChange}
        onAskMoreChange={vi.fn()}
        onSend={vi.fn()}
      />,
    );

    const first = screen.getByTestId('answer-question-qst_1');
    const second = screen.getByTestId('answer-question-qst_2');
    expect(first.querySelectorAll('[data-list-hotkey]')).toHaveLength(5);
    expect(second.querySelectorAll('[data-list-hotkey]')).toHaveLength(0);

    fireEvent.keyDown(window, { key: '2' });
    expect(onDraftChange).toHaveBeenCalledWith('qst_1', { pick: 'choice:1' });
  });

  it('keeps list.hotkeys off inside guarded AnswerGatePanel until THEME_GUARDED_SLOTS allows it', async () => {
    expect(THEME_GUARDED_SLOTS).toEqual([]);
    const uiStatic = await import('@prometheon/ui');
    const domainStatic = await import('@prometheon/domain');
    const panelStatic = await import('./session/AnswerGatePanel');
    domainStatic.useQuestionStore.setState({
      sessions: { ses_1: { questions: [QUESTION], loaded: true, error: null, refusal: null } },
    });
    render(
      <uiStatic.ThemePreviewProvider pack={makePack({ 'list.hotkeys': 'numbered' })} mode="dark">
        <panelStatic.AnswerContext
          value={{ client: domainStatic.createFakeQuestionApiClient({ questions: [QUESTION] }), focusQuestionId: null, focusQuestion: vi.fn() }}
        >
          <panelStatic.AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
        </panelStatic.AnswerContext>
      </uiStatic.ThemePreviewProvider>,
    );
    expect(screen.getByTestId('answer-panel').querySelectorAll('[data-list-hotkey]')).toHaveLength(0);
    cleanup();
    domainStatic.useQuestionStore.setState({ sessions: {} });

    vi.resetModules();
    vi.doMock('@prometheon/contracts', async (importOriginal) => {
      const actual = await importOriginal<typeof import('@prometheon/contracts')>();
      return { ...actual, THEME_GUARDED_SLOTS: ['list.hotkeys'] };
    });

    const ui = await import('@prometheon/ui');
    const domain = await import('@prometheon/domain');
    const panelModule = await import('./session/AnswerGatePanel');

    domain.useQuestionStore.setState({
      sessions: { ses_1: { questions: [QUESTION], loaded: true, error: null, refusal: null } },
    });

    const pack = makePack({ 'list.hotkeys': 'numbered' });
    render(
      <ui.ThemePreviewProvider pack={pack} mode="dark">
        <panelModule.AnswerContext
          value={{ client: domain.createFakeQuestionApiClient({ questions: [QUESTION] }), focusQuestionId: null, focusQuestion: vi.fn() }}
        >
          <panelModule.AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
        </panelModule.AnswerContext>
      </ui.ThemePreviewProvider>,
    );

    const panel = screen.getByTestId('answer-panel');
    expect(panel.getAttribute('data-protected')).toBe('guarded');
    expect(panel.querySelectorAll('[data-list-hotkey]')).toHaveLength(5);

    fireEvent.keyDown(window, { key: '3' });
    const radios = screen.getAllByRole('radio');
    expect(radios[2]?.matches(':checked')).toBe(true);

    domain.useQuestionStore.setState({ sessions: {} });
  });
});
