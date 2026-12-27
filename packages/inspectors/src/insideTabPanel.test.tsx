import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InsideChangedEvent, InvocationDetailResponse } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { InvocationInspectorDrawer } from './InvocationInspectorDrawer';
import { InsideTabPanel } from './InsideTabPanel';
import type { InsideCommandRead, InsideProcess, InsideRead, InsideReadState, InsideSubRun, InsideSubRunDetail, InsideTabSource, InsideTreeNode } from './InsideTabPanel';

afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); });

const T0 = 1_700_000_000_000;
const TOKEN_VIOLATION = /#[0-9a-fA-F]{3,8}\b|transition-all|(bg|text|border)-(zinc|slate|gray|neutral|black|white)\b|dark:/;

const sub = (id: string, over: Partial<InsideSubRun> = {}): InsideSubRun => ({
  id, invocation_id: 'inv_1', depth: 1, state: 'done', mode: 'sync', started_at_utc_ms: T0, ended_at_utc_ms: T0 + 12_000,
  tokens_incomplete: false, ...over,
});
const proc = (pid: number, over: Partial<InsideProcess> = {}): InsideProcess => ({
  pid, kind: 'shell', command: 'zsh', first_seen_utc_ms: T0, last_seen_utc_ms: T0 + 8_000, left_running: false, ...over,
});
const inside = (over: Partial<InsideRead> = {}): InsideReadState => ({
  status: 'ready',
  inside: { invocation_id: 'inv_1', recorded: true, cli_reports_sub_agents: true, started_while_off: false, sub_runs: [], usage: null, consult_invocation_ids: [], processes: [], processes_more: 0, ...over },
});
const ARGS = ['node', 'server.js', '--port', '3000', 'my notes.txt'];
const shown: InsideCommandRead = { status: 'shown', command: { arguments: ARGS, cut: false, more: 2 } };
const node = (subRun: InsideSubRun, children: readonly InsideTreeNode[] = [], hiddenBelow = 0): InsideTreeNode => ({ subRun, live: null, children, hiddenBelow });
const flatTree: InsideTabSource['buildTree'] = (subRuns, working) =>
  subRuns.map((r) => ({ ...node(r), live: working.find((w) => w.sub_run_id === r.id) ?? null }));

function makeSource(over: Partial<InsideTabSource> = {}): InsideTabSource & { readonly release: ReturnType<typeof vi.fn> } {
  const release = vi.fn();
  return {
    read: inside(), live: undefined, watch: vi.fn((): (() => void) => release),
    loadSubRun: vi.fn(async (id: string): Promise<InsideSubRunDetail> => ({ sub_run: sub(id) })), buildTree: flatTree,
    readCommand: vi.fn(async (): Promise<InsideCommandRead> => shown), release, ...over,
  };
}

const detail = (id = 'inv_1'): InvocationDetailResponse => ({
  id, run_id: 'run_1', node_id: 'node_dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: true,
  started_at_utc_ms: T0, duration_ms: 30_000, input_tokens: 15_000, output_tokens: 2_917, cost_usd: null, incomplete_metrics: false,
  kind: 'work', session_agent_names: { agt_dev: 'Builder' },
});

function openInside(source: InsideTabSource, extra: { readonly onInspectInvocation?: (id: string) => void; readonly id?: string } = {}): ReturnType<typeof render> {
  const view = render(<InvocationInspectorDrawer invocationId={extra.id ?? 'inv_1'} detail={detail(extra.id)} inside={source} apiBaseUrl="" onInspectInvocation={extra.onInspectInvocation} onClose={vi.fn()} />);
  fireEvent.click(screen.getByRole('tab', { name: 'Inside' }));
  return view;
}

describe('Inside tab of the run inspector (1440x900)', () => {
  it.each([
    ['Not recorded for this run', { recorded: false }],
    ['This CLI does not report its sub-agents', { cli_reports_sub_agents: false }],
    ['This run started no sub-agents', {}],
  ] as const)('says "%s" when there is nothing to show', (sentence, over) => {
    openInside(makeSource({ read: inside(over) }));
    expect(screen.getByTestId('inside-empty').textContent).toBe(sentence);
    expect(screen.queryByTestId('inside-summary')).toBeNull();
  });

  it('says sub-agents started while turned off as a plain fact, and the CLI sentence only with none listed', () => {
    openInside(makeSource({ read: inside({ cli_reports_sub_agents: false, started_while_off: true, sub_runs: [sub('s1'), sub('s2')] }) }));
    expect(screen.getByTestId('inside-turned-off').textContent).toBe('Sub-agents are turned off for this agent, and it started 2');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByText('This CLI does not report its sub-agents')).toBeNull();
  });

  it.each([
    ['included_in_parent', '2 sub-agents · 1 still working · 17,917 tokens, of which sub-agents 11,052'],
    ['added_separately', '2 sub-agents · 1 still working · 17,917 tokens with its sub-agents (11,052 added)'],
    ['not_reported', "2 sub-agents · 1 still working · Sub-agents' tokens not reported"],
    [null, "2 sub-agents · 1 still working · Sub-agents' tokens not reported"],
  ] as const)('sums up the sub-agents under %s, never a 0 that looks measured', (accounting, line) => {
    const subRuns = [sub('s1', { tokens: { input_tokens: 11_000, output_tokens: 52 } }), sub('s2', { state: 'working', ended_at_utc_ms: null })];
    const tokens = accounting === 'not_reported' || accounting === null ? null : { input_tokens: 11_000, output_tokens: 52 };
    openInside(makeSource({ read: inside({ sub_runs: subRuns, usage: { sub_agents: 2, reported: 2, accounting, tokens } }) }));
    expect(screen.getByTestId('inside-summary').textContent).toBe(line);
    expect(screen.getByTestId('inside-summary').className).toContain('tabular-nums');
  });

  it('shows a sub-agent without tokens as "Not reported" and one at work with the live picture and a pulsing dot', () => {
    const subRuns = [sub('s1', { name: 'reader', tokens: null }), sub('s2', { name: 'checker', state: 'working', ended_at_utc_ms: null })];
    const live: InsideChangedEvent = { active_subagents: 1, working: [{ sub_run_id: 's2', state: { kind: 'tool_call', tool_name: 'Read' } }] };
    const { container } = openInside(makeSource({ read: inside({ sub_runs: subRuns }), live }));
    expect(screen.getByTestId('inside-sub-run-s1-facts').textContent).toBe('Done · 12 s · Not reported');
    expect(screen.getByTestId('inside-sub-run-s2-facts').textContent).toBe('Working, calling Read');
    expect(container.querySelectorAll('.animate-pulse')).toHaveLength(1);
    expect(TOKEN_VIOLATION.test(container.innerHTML)).toBe(false);
  });

  it('nests three levels from the domain tree and counts the rest as "N more inside"', () => {
    const a = sub('a', { name: 'planner' }), b = sub('b', { name: 'reader', parent_sub_run_id: 'a', depth: 2 });
    const c = sub('c', { name: 'checker', parent_sub_run_id: 'b', depth: 3 });
    const buildTree = vi.fn((): readonly InsideTreeNode[] => [node(a, [node(b, [node(c, [], 2)])])]);
    openInside(makeSource({ read: inside({ sub_runs: [a, b, c] }), buildTree }));
    expect(buildTree).toHaveBeenCalledWith([a, b, c], [], 3);
    expect(screen.getByTestId('inside-sub-run-c').getAttribute('data-level')).toBe('3');
    expect(screen.getByTestId('inside-sub-run-c-more').textContent).toBe('2 more inside');
  });

  it('opens a row in place, reads its detail once, says who started it and cuts a long text with "Show more"', async () => {
    const long = Array.from({ length: 40 }, (_, i) => `line ${String(i)}`).join('\n');
    const loadSubRun = vi.fn(async (): Promise<InsideSubRunDetail> => ({
      sub_run: { ...sub('s1', { name: 'reader', mode: 'background' }), prompt: 'Read the specs.', result: long },
      tool_calls: [{ seq: 1, name: 'Grep', summary: 'TODO in src', ok: true }], transcript: 'Looked at three files.',
    }));
    openInside(makeSource({ read: inside({ sub_runs: [sub('s1', { name: 'reader', mode: 'background' })] }), loadSubRun }));
    const open = screen.getByRole('button', { name: /reader/ });
    fireEvent.click(open);
    expect(open.getAttribute('aria-expanded')).toBe('true');
    const panel = screen.getByTestId('inside-sub-run-s1-detail');
    await waitFor(() => { expect(within(panel).getByTestId('inside-sub-run-s1-prompt').textContent).toBe('Read the specs.'); });
    expect(panel.textContent).toContain('Started by Builder · Ran beside');
    expect(panel.textContent).toContain('Grep');
    expect(panel.textContent).toContain('Looked at three files.');
    expect(screen.getByTestId('inside-sub-run-s1-result').textContent).not.toContain('line 39');
    fireEvent.click(screen.getByTestId('inside-sub-run-s1-result-more'));
    expect(screen.getByTestId('inside-sub-run-s1-result').textContent).toContain('line 39');
    fireEvent.click(open);
    fireEvent.click(open);
    expect(loadSubRun).toHaveBeenCalledTimes(1);
  });

  it('folds the processes: program name and kind only, the one left running marked, the cut list counted', () => {
    const processes = [
      proc(11, { kind: 'cli', command: 'claude', left_running: true, ended_by: 'run' }),
      proc(12, { kind: 'server', command: 'node', left_running: true }),
      proc(13, { kind: 'git', command: 'git' }),
    ];
    openInside(makeSource({ read: inside({ processes, processes_more: 12 }) }));
    expect(screen.queryByTestId('inside-process-11')).toBeNull();
    fireEvent.click(screen.getByTestId('inside-processes-toggle'));
    expect(screen.getByTestId('inside-process-12-program').textContent).toBe('node');
    expect(screen.getByTestId('inside-process-12').textContent).toBe('nodeserver8 sLeft running');
    expect(screen.getByTestId('inside-process-12-left').className).toContain('text-status-warning');
    expect(screen.queryByTestId('inside-process-11-left')).toBeNull();
    expect(screen.getByTestId('inside-process-11').textContent).toContain('Expected to end with its run');
    expect(screen.queryByTestId('inside-process-13-left')).toBeNull();
    expect(screen.getByTestId('inside-processes-more').textContent).toBe('12 more not listed');
  });

  it('nests each process under its parent, the latest earlier row with its pid, in the order of time', () => {
    const processes = [proc(10), proc(11, { parent_pid: 10 }), proc(13, { parent_pid: 99 }), proc(12, { parent_pid: 11 }), proc(14, { parent_pid: 10 })];
    openInside(makeSource({ read: inside({ processes }) }));
    fireEvent.click(screen.getByTestId('inside-processes-toggle'));
    const rows = Array.from(screen.getByTestId('inside-processes').querySelectorAll('li[data-level]'));
    expect(rows.map((li) => `${String(li.getAttribute('data-testid'))}:${String(li.getAttribute('data-level'))}`)).toEqual([
      'inside-process-10:1', 'inside-process-11:2', 'inside-process-12:3', 'inside-process-14:2', 'inside-process-13:1',
    ]);
  });

  it('shows a sub-agent\'s kind, task and tool calls in its row, and a timeline with a lane each when it opens', () => {
    const s1 = sub('s1', { name: 'reader', kind: 'Explore', task: 'Find the specs', tool_calls: 3, started_at_utc_ms: T0 + 3_000, ended_at_utc_ms: T0 + 15_000 });
    const c1 = sub('c1', { parent_sub_run_id: 's1', depth: 2, state: 'working', started_at_utc_ms: T0 + 6_000, ended_at_utc_ms: null });
    openInside(makeSource({ read: inside({ sub_runs: [s1, c1], started_while_off: true }) }));
    expect(screen.getByTestId('inside-sub-run-s1-kind').textContent).toBe('Explore');
    expect(screen.getByTestId('inside-sub-run-s1-task').textContent).toBe('Find the specs');
    expect(screen.getByTestId('inside-sub-run-s1-facts').textContent).toBe('Done · 12 s · 3 tool calls · Not reported');
    const turnedOff = screen.getByTestId('inside-turned-off');
    expect([turnedOff.classList.contains('tabular-nums'), turnedOff.textContent?.endsWith('started 2')]).toEqual([true, true]);
    fireEvent.click(screen.getByTestId('inside-sub-run-s1-open'));
    const lane = (id: string): string => screen.getByTestId(`inside-sub-run-s1-lane-${id}`).getAttribute('style') ?? '';
    // The run went from T0 for 30 s: the main agent is the whole axis, the sub-agent 3 s to 15 s.
    expect(within(screen.getByTestId('inside-sub-run-s1-timeline')).getByText('Builder')).toBeTruthy();
    expect(lane('main')).toBe('left: 0.0%; width: 100.0%;');
    expect(lane('s1')).toBe('left: 10.0%; width: 40.0%;');
    expect(lane('c1')).toBe('left: 20.0%; width: 80.0%;');
    expect(screen.getByTestId('inside-sub-run-s1-lane-c1').getAttribute('title')).toBe('Still working');
  });

  it('opens a question the run asked through the existing handler', () => {
    const onInspectInvocation = vi.fn();
    openInside(makeSource({ read: inside({ consult_invocation_ids: ['inv_q1'] }) }), { onInspectInvocation });
    fireEvent.click(screen.getByRole('button', { name: 'Open question 1' }));
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_q1');
  });

  it('is a real tab strip that returns to "Run" for another run, and opens on Inside when asked', () => {
    const source = makeSource();
    const { rerender } = openInside(source);
    expect(screen.getByRole('tab', { name: 'Inside' }).getAttribute('aria-selected')).toBe('true');
    fireEvent.keyDown(screen.getByRole('tab', { name: 'Inside' }), { key: 'ArrowLeft' });
    expect(screen.getByRole('tab', { name: 'Run' }).getAttribute('aria-selected')).toBe('true');
    fireEvent.keyDown(screen.getByRole('tab', { name: 'Run' }), { key: 'ArrowRight' });
    expect(screen.getByTestId('inside-tab-panel')).toBeTruthy();
    rerender(<InvocationInspectorDrawer invocationId="inv_2" detail={detail('inv_2')} inside={source} apiBaseUrl="" onClose={vi.fn()} />);
    expect(screen.getByRole('tab', { name: 'Run' }).getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('invocation-snapshot-panel')).toBeTruthy();
    cleanup();
    render(<InvocationInspectorDrawer invocationId="inv_1" detail={detail()} inside={source} initialTab="inside" apiBaseUrl="" onClose={vi.fn()} />);
    expect(screen.getByTestId('inside-tab-panel')).toBeTruthy();
  });

  it('watches only while the tab is shown: hiding it or closing the drawer stops the watch', () => {
    const source = makeSource();
    const { unmount } = openInside(source);
    expect(source.watch).toHaveBeenCalledWith('inv_1');
    fireEvent.click(screen.getByRole('tab', { name: 'Run' }));
    expect(source.release).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('tab', { name: 'Inside' }));
    unmount();
    expect(source.watch).toHaveBeenCalledTimes(2);
    expect(source.release).toHaveBeenCalledTimes(2);
  });

  it('says a failed read in one sentence with a way to try again, and "Run" still works', () => {
    const source = makeSource({ read: { status: 'failed', message: 'HTTP 500' } });
    openInside(source);
    expect(screen.getByTestId('inside-error').textContent).toContain('What happened inside this run could not be read.');
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(source.release).toHaveBeenCalledTimes(1);
    expect(source.watch).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole('tab', { name: 'Run' }));
    expect(screen.getByTestId('invocation-snapshot-panel')).toBeTruthy();
  });

  it('shows a name with markup in it as text', () => {
    const { container } = openInside(makeSource({ read: inside({ sub_runs: [sub('s1', { name: '<b>bold</b>' })] }) }));
    expect(screen.getByTestId('inside-sub-run-s1').textContent).toContain('<b>bold</b>');
    expect(container.querySelector('b')).toBeNull();
  });

  describe('the command of a process, on demand', () => {
    const running = proc(12, { kind: 'server', command: 'node', left_running: true });
    function openProcesses(over: Partial<InsideTabSource> = {}, processes: readonly InsideProcess[] = [running]): InsideTabSource {
      const source = makeSource({ read: inside({ processes: [...processes] }), ...over });
      openInside(source);
      fireEvent.click(screen.getByTestId('inside-processes-toggle'));
      return source;
    }

    it('counts a still-going process up to now while the run goes', () => {
      vi.useFakeTimers();
      vi.setSystemTime(T0 + 9_000);
      const going = proc(14, { command: 'node', first_seen_utc_ms: T0, last_seen_utc_ms: T0 + 6_000 });
      const source = makeSource({ read: inside({ processes: [going] }) });
      const live = { stateLabel: 'Working', elapsedLabel: '9 s', tokens: null, lastAction: null, text: '', reasoning: '', toolCalls: [], toolCallsTotal: null, incomplete: false };
      render(<InvocationInspectorDrawer invocationId="inv_1" detail={detail()} live={live} inside={source} apiBaseUrl="" onClose={vi.fn()} />);
      fireEvent.click(screen.getByRole('tab', { name: 'Inside' }));
      fireEvent.click(screen.getByTestId('inside-processes-toggle'));
      expect(screen.getByTestId('inside-process-14').textContent).toContain('9 s');
      act(() => { vi.advanceTimersByTime(3_000); });
      expect(screen.getByTestId('inside-process-14').textContent).toContain('12 s');
    });

    it('opens when the pointer rests half a second, asks then, shows each argument as a monospace token with copy, and closes on leaving', async () => {
      vi.useFakeTimers();
      const source = openProcesses();
      const trigger = screen.getByTestId('inside-process-12-program');
      fireEvent.pointerEnter(trigger);
      act(() => { vi.advanceTimersByTime(499); });
      expect(source.readCommand).not.toHaveBeenCalled();
      await act(async () => { vi.advanceTimersByTime(1); await Promise.resolve(); });
      expect(source.readCommand).toHaveBeenCalledWith('inv_1', { pid: 12, first_seen_utc_ms: T0 });
      const text = screen.getByTestId('inside-process-12-command-text');
      expect(Array.from(text.children, (el) => el.textContent)).toEqual(ARGS);
      expect(text.className).toContain('font-mono');
      expect(text.className).toContain('overflow-y-auto');
      expect(screen.getByTestId('inside-process-12-command').textContent).toContain('2 more not shown');
      expect(screen.getByRole('button', { name: 'Copy command' })).toBeTruthy();
      expect(TOKEN_VIOLATION.test(screen.getByTestId('inside-process-12-command').outerHTML)).toBe(false);
      fireEvent.pointerLeave(trigger);
      act(() => { vi.advanceTimersByTime(150); });
      expect(screen.queryByTestId('inside-process-12-command')).toBeNull();
    });

    it('opens on Enter and on click, asks again at each opening, and keeps nothing after closing', async () => {
      const setItem = vi.spyOn(Storage.prototype, 'setItem');
      const href = window.location.href;
      const source = openProcesses();
      const trigger = screen.getByTestId('inside-process-12-program');
      trigger.focus();
      fireEvent.keyDown(trigger, { key: 'Enter' });
      expect(trigger.getAttribute('aria-expanded')).toBe('true');
      await screen.findByTestId('inside-process-12-command-text');
      fireEvent.keyDown(trigger, { key: 'Escape' });
      expect(screen.queryByTestId('inside-process-12-command')).toBeNull();
      expect(document.body.textContent).not.toContain('server.js');
      expect(setItem).not.toHaveBeenCalled();
      expect(window.location.href).toBe(href);
      fireEvent.click(trigger);
      await screen.findByTestId('inside-process-12-command-text');
      expect(source.readCommand).toHaveBeenCalledTimes(2);
    });

    it.each([
      ['ended by the cleanup', proc(13, { left_running: true, ended_by: 'orphan_cleanup' })],
      ['ended during its run', proc(13, { left_running: false })],
    ] as const)('says a process %s keeps no command, and asks the daemon nothing', (_, ended) => {
      const source = openProcesses({}, [ended]);
      fireEvent.click(screen.getByTestId('inside-process-13-program'));
      expect(screen.getByTestId('inside-process-13-command-sentence').textContent).toBe('The command of a process that has ended is not kept.');
      expect(source.readCommand).not.toHaveBeenCalled();
    });

    it('says a refusal in one sentence inside the floating popover, so the row keeps its place', async () => {
      const sentence = 'The command of this process is never shown.';
      openProcesses({ readCommand: vi.fn(async (): Promise<InsideCommandRead> => ({ status: 'refused', sentence })) });
      fireEvent.click(screen.getByTestId('inside-process-12-program'));
      await waitFor(() => { expect(screen.getByTestId('inside-process-12-command-sentence').textContent).toBe(sentence); });
      expect(screen.getByTestId('inside-process-12-command').className).toContain('absolute');
      expect(screen.queryByRole('button', { name: 'Copy command' })).toBeNull();
    });
  });

  it('says the inside of a run in Spanish: summary, tokens, processes and what was left running', () => {
    setLocale('es');
    try {
      const read = inside({
        sub_runs: [sub('s1', { name: 'lector' }), sub('s2', { state: 'working', ended_at_utc_ms: null })],
        usage: { sub_agents: 2, reported: 1, accounting: 'included_in_parent', tokens: { total_tokens: 400 } },
        processes: [proc(7, { kind: 'package_manager', command: 'npm', left_running: true })], processes_more: 3,
      });
      render(<InsideTabPanel invocationId="inv_1" source={makeSource({ read })} agentName="Builder" runTokens={1000} running={false} />);
      expect(screen.getByTestId('inside-summary').textContent).toBe('2 subagentes · 1 siguen trabajando · 1,000 tokens, de ellos subagentes 400 (1 de 2 informados)');
      fireEvent.click(screen.getByTestId('inside-processes-toggle'));
      const rows = [
        screen.getByTestId('inside-processes-toggle').textContent, screen.getByTestId('inside-process-7').textContent,
        screen.getByTestId('inside-processes-more').textContent,
      ];
      expect(rows).toEqual(['Procesos4· 1 siguieron en marcha', 'npmgestor de paquetes8 sSiguió en marcha', '3 más sin listar']);
      fireEvent.click(screen.getByTestId('inside-sub-run-s1-open'));
      expect(screen.getByTestId('inside-sub-run-s1-detail').textContent).toContain('Iniciado por Builder · Se le esperó');
    } finally {
      setLocale(null);
    }
  });
});
