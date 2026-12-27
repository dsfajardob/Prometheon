import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowRepeat } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { createStarterAgents, listBuiltInFlowGraphTemplates, useAgentRosterStore, useFlowGraphStore } from '@prometheon/domain';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';

function loadTemplate(id: string): void {
  const template = listBuiltInFlowGraphTemplates().find((graph) => graph.id === id);
  if (template === undefined) throw new Error(`${id} is missing from the bundle.`);
  useFlowGraphStore.getState().loadFlow(template);
}

function openRepeat(): HTMLElement {
  render(<FlowUpperTimelineHeader activeTurnFilter={null} onSelectTurn={vi.fn()} />);
  const buttons = screen.getAllByTestId('flow-repeat-button');
  expect(buttons).toHaveLength(1);
  fireEvent.click(screen.getByTestId('flow-repeat-button'));
  return screen.getByTestId('flow-repeat-drawer');
}

/** The value of an input or a select. */
function valueOf(element: HTMLElement): string {
  if (element instanceof HTMLInputElement || element instanceof HTMLSelectElement) return element.value;
  throw new Error('Not a field.');
}

const saveDisabled = (): boolean => {
  const save = screen.getByTestId('flow-repeat-save');
  return save instanceof HTMLButtonElement && save.disabled;
};

const type = (label: string, value: string): void => {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
};

describe('The Repeat panel of a flow', () => {
  beforeEach(() => {
    useAgentRosterStore.setState({ agents: [...createStarterAgents(1_700_000_000_000)], errorMessage: null, fieldErrors: {} });
  });
  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('opens from one toolbar control with every part, and the number of "until stopped" cannot be emptied', () => {
    loadTemplate('tpl_small_fix');
    const drawer = openRepeat();
    for (const name of ['Once', 'Rounds', 'Until stopped']) expect(within(drawer).getByRole('button', { name })).toBeTruthy();
    fireEvent.click(within(drawer).getByRole('button', { name: 'Until stopped' }));
    const max = screen.getByTestId('flow-repeat-max-rounds');
    expect(valueOf(max)).toBe('100');
    expect(max.className).toContain('tabular-nums');
    fireEvent.change(max, { target: { value: '' } });
    fireEvent.blur(max);
    expect(valueOf(max)).toBe('100');
    for (const label of ['Wait', 'Unit of the wait', 'When a step fails', 'Time limit', 'Unit of the time limit', 'Token limit']) {
      expect(screen.getByLabelText(label)).toBeTruthy();
    }
    fireEvent.click(screen.getByTestId('flow-repeat-add-rule'));
    expect(screen.getByLabelText('Rule 1 condition')).toBeTruthy();
    // Every control is a native, focusable one: reachable with Tab.
    for (const control of drawer.querySelectorAll<HTMLElement>('button, input, select')) expect(control.tabIndex).toBeGreaterThanOrEqual(0);
    // Out of bounds: the refusal sentence under the field, and nothing can be saved.
    fireEvent.change(max, { target: { value: '20000' } });
    expect(within(drawer).getByText('A flow repeats at most 10,000 rounds.')).toBeTruthy();
    type('Token limit', '0');
    expect(within(drawer).getByText('A limit of 0 would stop the session before it starts. Leave it empty for no limit.')).toBeTruthy();
    expect(saveDisabled()).toBe(true);
  });

  it('speaks Spanish', () => {
    setLocale('es');
    try {
      loadTemplate('tpl_small_fix');
      const drawer = openRepeat();
      for (const name of ['Una vez', 'Rondas', 'Hasta detenerlo']) expect(within(drawer).getByRole('button', { name })).toBeTruthy();
      fireEvent.click(within(drawer).getByRole('button', { name: 'Hasta detenerlo' }));
      for (const label of ['Espera', 'Unidad de la espera', 'Cuando un paso falla', 'Límite de tiempo', 'Límite de tokens']) expect(screen.getByLabelText(label)).toBeTruthy();
      fireEvent.click(screen.getByTestId('flow-repeat-add-rule'));
      expect(screen.getByLabelText('Condición de la regla 1')).toBeTruthy();
    } finally {
      setLocale(null);
    }
  });

  it("shows the sentence of a rule's problem under its condition and under its reason", () => {
    loadTemplate('tpl_small_fix');
    openRepeat();
    fireEvent.click(screen.getByTestId('flow-repeat-add-rule'));
    const rule = screen.getByTestId('flow-repeat-rule-1');
    expect(within(rule).getByText('Rule 1: write a condition.')).toBeTruthy();
    type('Rule 1 condition', 'nobody.verdict == "fail"');
    expect(within(rule).queryByText('Rule 1: write a condition.')).toBeNull();
    expect(within(rule).getByText(/^Rule 1: .*nobody/)).toBeTruthy();
    type('Rule 1 reason', 'x'.repeat(201));
    const reasonProblem = within(rule).getByText('Rule 1: the reason is longer than 200 characters.');
    // Under the reason: after the reason field, not after the condition.
    expect(screen.getByLabelText('Rule 1 reason').compareDocumentPosition(reasonProblem) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(saveDisabled()).toBe(true);
  });

  it('saves `repeat` into the flow and shows it when opened again', () => {
    loadTemplate('tpl_small_fix');
    openRepeat();
    fireEvent.click(screen.getByRole('button', { name: 'Until stopped' }));
    type('Stop after at most', '20');
    type('Wait', '30');
    fireEvent.change(screen.getByLabelText('Unit of the wait'), { target: { value: 'seconds' } });
    fireEvent.change(screen.getByLabelText('When a step fails'), { target: { value: 'go_on' } });
    fireEvent.click(screen.getByTestId('flow-repeat-add-rule'));
    type('Rule 1 condition', 'true');
    fireEvent.change(screen.getByLabelText('Rule 1 ends'), { target: { value: 'session' } });
    type('Rule 1 reason', 'Nothing left to sell.');
    type('Time limit', '2');
    fireEvent.change(screen.getByLabelText('Unit of the time limit'), { target: { value: 'hours' } });
    type('Token limit', '5000');
    fireEvent.click(screen.getByTestId('flow-repeat-save'));

    const expected: FlowRepeat = {
      mode: { kind: 'until_stopped', max_rounds: 20 },
      delay_secs: 30,
      on_failed_step: 'go_on',
      rules: [{ when: 'true', ends: 'session', reason: 'Nothing left to sell.' }],
      max_duration_ms: 7_200_000,
      max_tokens: 5_000,
    };
    expect(useFlowGraphStore.getState().flowUiMeta?.repeat).toEqual(expected);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(screen.queryByTestId('flow-repeat-drawer')).toBeNull();
    expect(screen.getByTestId('flow-repeat-button').textContent).toContain('Until stopped');

    fireEvent.click(screen.getByTestId('flow-repeat-button'));
    expect(screen.getByRole('button', { name: 'Until stopped' }).getAttribute('aria-pressed')).toBe('true');
    expect(valueOf(screen.getByLabelText('Stop after at most'))).toBe('20');
    expect(valueOf(screen.getByLabelText('Wait'))).toBe('30');
    expect(valueOf(screen.getByLabelText('Unit of the wait'))).toBe('seconds');
    expect(valueOf(screen.getByLabelText('When a step fails'))).toBe('go_on');
    expect(valueOf(screen.getByLabelText('Rule 1 reason'))).toBe('Nothing left to sell.');
    expect(valueOf(screen.getByLabelText('Time limit'))).toBe('2');
    expect(valueOf(screen.getByLabelText('Unit of the time limit'))).toBe('hours');
    expect(valueOf(screen.getByLabelText('Token limit'))).toBe('5000');
  });

  it('shows why a flow with a per-card step cannot repeat in place of the form', () => {
    loadTemplate('tpl_software_factory');
    const drawer = openRepeat();
    expect(within(drawer).getByTestId('flow-repeat-cards').textContent).toBe(
      'A flow with a step that runs once per card cannot repeat: its rounds already go on while cards are left.',
    );
    expect(within(drawer).queryByTestId('flow-repeat-mode')).toBeNull();
    expect(within(drawer).queryByTestId('flow-repeat-save')).toBeNull();
  });
});
