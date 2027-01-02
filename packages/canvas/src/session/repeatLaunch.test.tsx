import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CreateSessionRequest, FieldValidationError, FlowGraph, FlowRepeat, Project, SessionPreflightResponse } from '@prometheon/contracts';
import { createSpec003ApiClient } from '@prometheon/domain';
import { NewSessionModal } from './NewSessionModal';
import { formatLaunchSummary } from './launchFormHelpers';

const RULES: FlowRepeat['rules'] = [{ when: 'risk.verdict == "fail"', ends: 'round', reason: 'Rejected.' }];
const TRADING: FlowRepeat = { mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 30, rules: RULES };
const WARNING = 'This session runs up to 20 rounds. Each round runs Writer (ClaudeCode).';

function flowOf(repeat: FlowRepeat | null, perCard = false): FlowGraph {
  return {
    id: 'flw_repeat', name: 'Repeat flow', description: '', edges: [],
    nodes: [{ id: 'n_writer', label: 'Writer', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_a', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
    ui_meta: {
      is_template: false,
      turns: [{ id: 's0', order_index: 1, title: 'Step', description: '', ...(perCard ? { step_mode: 'per_card_loop' as const } : {}) }],
      ...(repeat !== null ? { repeat } : {}),
    },
  };
}

const project: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
const preflight: SessionPreflightResponse = {
  report: { can_launch: true, skipped_step_ids: [], checks: [{ id: 'repeat_rounds', status: 'Warn', summary: WARNING, remediation: 'Lower the number of rounds under Repeat if that is too many.' }] },
  defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
  inputs: [],
};

const TOO_MANY: FieldValidationError = { field: 'repeat.mode', code: 'repeat_rounds_too_many', message: 'A flow repeats at most 10,000 rounds.' };
/** The daemon's checks refuse 10,001 rounds. */
const refuse10001 = (body: string): FieldValidationError | null => (body.includes('"max_rounds":10001') ? TOO_MANY : null);

/** Opens the start dialog on `flow` against a fake daemon; returns the bodies posted to start a session. */
async function renderStart(
  flow: FlowGraph,
  refused: readonly FieldValidationError[] = [],
  refuseChecks: (body: string) => FieldValidationError | null = () => null,
  refusalDelayMs = 0,
): Promise<Array<Record<string, unknown>>> {
  const created: Array<Record<string, unknown>> = [];
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/sessions/preflight')) {
      const refusal = typeof init?.body === 'string' ? refuseChecks(init.body) : null;
      if (refusal !== null) {
        const answer422 = (): Response => new Response(JSON.stringify({ status: 422, detail: 'Session launch validation failed', fields: [refusal] }), { status: 422 });
        return new Promise((resolve) => { setTimeout(() => { resolve(answer422()); }, refusalDelayMs); });
      }
      return Promise.resolve(new Response(JSON.stringify(preflight)));
    }
    if (url.endsWith('/api/sessions') && init?.method === 'POST' && typeof init.body === 'string') {
      const body: unknown = JSON.parse(init.body);
      created.push(typeof body === 'object' && body !== null ? Object.fromEntries(Object.entries(body)) : {});
      return Promise.resolve(new Response(JSON.stringify({ status: 422, detail: 'Session launch validation failed', fields: refused }), { status: 422 }));
    }
    return Promise.resolve(new Response('[]'));
  });
  render(<NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[]} flows={[flow]} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />);
  fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Trade' } });
  fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_repeat' } });
  await screen.findByTestId('new-session-preflight-repeat_rounds');
  return created;
}

const field = (testId: string): HTMLInputElement | HTMLSelectElement => {
  const el = screen.getByTestId(testId);
  if (!(el instanceof HTMLInputElement) && !(el instanceof HTMLSelectElement)) throw new Error(`${testId} is not a field`);
  return el;
};
const modeButton = (label: string): HTMLElement => within(screen.getByTestId('new-session-repeat-mode')).getByText(label);

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('starting a session that repeats (ROUND-04C)', () => {
  it("shows the flow's repeat for this start, and the round cap only for a flow that runs per card", async () => {
    const cases: ReadonlyArray<[FlowGraph, string | null, string | null]> = [
      [flowOf(TRADING), 'Until stopped', '20'],
      [flowOf(null), 'Once', null],
      [flowOf(null, true), null, null],
    ];
    for (const [flow, mode, rounds] of cases) {
      await renderStart(flow);
      fireEvent.click(screen.getByTestId('new-session-change-toggle'));
      expect(screen.queryByTestId('new-session-max-rounds') !== null).toBe(mode === null);
      if (mode !== null) expect(modeButton(mode).getAttribute('aria-pressed')).toBe('true');
      if (rounds !== null) {
        expect(field('new-session-repeat-rounds').value).toBe(rounds);
        expect(field('new-session-repeat-wait').value).toBe('30');
        expect(screen.getByLabelText('Unit of the wait')).toHaveProperty('value', 'seconds');
      }
      cleanup();
    }
  });

  it('sends repeat only when this start changes it, as the whole repeat with the flow rules', async () => {
    const cases: ReadonlyArray<[string, () => void, FlowRepeat | null]> = [
      ['nothing changed', () => undefined, null],
      ['fewer rounds', () => { fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '5' } }); }, { ...TRADING, mode: { kind: 'until_stopped', max_rounds: 5 } }],
      ['changed back', () => { for (const value of ['5', '20']) fireEvent.change(field('new-session-repeat-rounds'), { target: { value } }); }, null],
      ['once', () => { fireEvent.click(modeButton('Once')); }, { ...TRADING, mode: { kind: 'once' } }],
      ['minutes apart', () => { fireEvent.change(screen.getByLabelText('Unit of the wait'), { target: { value: 'minutes' } }); }, { ...TRADING, delay_secs: 1_800 }],
    ];
    for (const [label, edit, sent] of cases) {
      const created = await renderStart(flowOf(TRADING));
      fireEvent.click(screen.getByTestId('new-session-change-toggle'));
      edit();
      fireEvent.click(screen.getByTestId('new-session-submit'));
      await waitFor(() => expect(created).toHaveLength(1));
      const body = created[0] ?? {};
      expect(body['repeat'] ?? null, label).toEqual(sent);
      expect('repeat' in body, label).toBe(sent !== null);
      expect(body['max_rounds'] ?? null, label).toBeNull();
      cleanup();
    }
  });

  it('says what will happen, and no more "Stops after N rounds and asks you."', () => {
    const base: CreateSessionRequest = { title: '', brief: '', yolo_enabled: false, turns: [] };
    const cases: ReadonlyArray<[FlowRepeat | null, Partial<CreateSessionRequest>, string]> = [
      [TRADING, {}, 'Runs 20 rounds at most, 30 s apart.'],
      [TRADING, { repeat: { mode: { kind: 'rounds', count: 5 } } }, 'Runs 5 rounds.'],
      [TRADING, { repeat: { mode: { kind: 'once' } } }, 'Runs once.'],
      [{ mode: { kind: 'until_stopped', max_rounds: 10_000 }, delay_secs: 7_200 }, {}, 'Runs 10,000 rounds at most, 2 h apart.'],
      [{ mode: { kind: 'rounds', count: 3 }, delay_secs: 120 }, {}, 'Runs 3 rounds, 2 min apart.'],
      [null, { max_rounds: 3 }, 'Runs 3 rounds at most.'],
    ];
    for (const [flowRepeat, req, line] of cases) {
      const lines = formatLaunchSummary({ ...base, ...req }, null, new Map(), flowRepeat);
      expect(lines).toContain(line);
      expect(lines.some((l) => l.includes('and asks you'))).toBe(false);
    }
    // A number the start refuses is never printed as what will happen.
    const refused = formatLaunchSummary({ ...base, repeat: { mode: { kind: 'rounds', count: 10_001 } } }, null, new Map(), TRADING);
    expect(refused.some((l) => l.includes('10,001'))).toBe(false);
  });

  it('shows the warning as the daemon sends it, above the start button, with no second click', async () => {
    const created = await renderStart(flowOf(TRADING));
    const warning = screen.getByTestId('new-session-preflight-repeat_rounds');
    const submit = screen.getByTestId('new-session-submit');
    expect(warning.textContent).toContain(WARNING);
    expect(warning.compareDocumentPosition(submit) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('new-session-launch-summary').textContent).toContain('Runs 20 rounds at most, 30 s apart.');
    fireEvent.click(submit);
    await waitFor(() => expect(created).toHaveLength(1));
  });

  it('at a number of rounds the daemon refuses, drops the old answer, says the refusal and keeps Start off', async () => {
    await renderStart(flowOf(TRADING), [], refuse10001);
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '10001' } });
    expect((await screen.findByTestId('new-session-preflight-refused')).textContent).toContain(TOO_MANY.message);
    expect(screen.queryByTestId('new-session-preflight-repeat_rounds')).toBeNull();
    const summary = screen.getByTestId('new-session-launch-summary').textContent ?? '';
    expect(summary).not.toContain('10,001');
    expect(summary).not.toContain('can still start');
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', true);
    fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '6' } });
    await screen.findByTestId('new-session-preflight-repeat_rounds');
    expect(screen.queryByTestId('new-session-preflight-refused')).toBeNull();
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', false);
  });

  it('drops a refusal that comes back after the number was changed again', async () => {
    await renderStart(flowOf(TRADING), [], refuse10001, 60);
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '10001' } });
    fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '6' } });
    await new Promise((resolve) => { setTimeout(resolve, 150); });
    expect(screen.queryByTestId('new-session-preflight-refused')).toBeNull();
    expect(screen.getByTestId('new-session-preflight-repeat_rounds')).not.toBeNull();
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', false);
  });

  it('says a refused repeat at its field', async () => {
    const cases: ReadonlyArray<[FieldValidationError, string]> = [
      [{ field: 'repeat.mode', code: 'repeat_rounds_too_many', message: 'A flow repeats at most 10,000 rounds.' }, 'new-session-repeat-rounds-error'],
      [{ field: 'repeat.delay_secs', code: 'repeat_delay_too_long', message: 'The wait between rounds is at most 24 hours.' }, 'new-session-repeat-wait-error'],
      [{ field: 'repeat.rules', code: 'break_rules_too_many', message: 'A flow has at most 20 break rules.' }, 'new-session-repeat-error'],
    ];
    for (const [refused, testId] of cases) {
      await renderStart(flowOf(TRADING), [refused]);
      fireEvent.click(screen.getByTestId('new-session-submit'));
      expect((await screen.findByTestId(testId)).textContent).toBe(refused.message);
      expect(screen.queryByTestId('new-session-launch-error')).toBeNull();
      fireEvent.change(field('new-session-repeat-rounds'), { target: { value: '6' } });
      expect(screen.queryByTestId(testId)).toBeNull();
      cleanup();
    }
  });
});
