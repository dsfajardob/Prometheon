import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowAgentBindingDef, FlowConfigFile, FlowGraph } from '@prometheon/contracts';
import { createBlankTurnAwareFlow, turnRoundFlowEngine, useFlowGraphStore } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { DedicatedFlowGraphView } from './flows/DedicatedFlowGraphView';
import { createDefaultPluginRegistry } from './registry';

/** A flow with two agents (one in two steps), a gate and a switched-off agent. */
function chatFlow(responder?: string, fileFields: Partial<FlowConfigFile> = {}): FlowGraph {
  const base = turnRoundFlowEngine.extractConfigFile(createBlankTurnAwareFlow('Chat flow'));
  const agent = (node_id: string, label: string, agent_id: string, extra: Partial<FlowAgentBindingDef> = {}): FlowAgentBindingDef => ({
    node_id, label, agent_id, turn_id: base.turns[0]?.id ?? null, position: { x: 320, y: 120 }, ...extra,
  });
  return turnRoundFlowEngine.compileConfigToGraph({
    ...base,
    agents: [
      agent('n_writer', 'Writer', 'agt_writer'),
      agent('n_writer_again', 'Writer again', 'agt_writer'),
      agent('n_reviewer', 'Reviewer', 'agt_reviewer'),
      agent('n_gate', 'Approval', 'agt_gate', { gate_role: 'HumanReview' }),
      agent('n_off', 'Switched off', 'agt_off', { enabled: false }),
    ],
    ...(responder !== undefined ? { default_responder_agent_id: responder } : {}),
    ...fileFields,
  });
}

function renderGraphView(graph: FlowGraph): void {
  useFlowGraphStore.getState().loadFlow(graph);
  render(
    <DedicatedFlowGraphView
      registry={createDefaultPluginRegistry()}
      apiBaseUrl="http://127.0.0.1:4100"
      rosterAgents={[]} savedFlows={[]}
      edgeMode="Forward" edgeInteraction="OutputHandoff"
      activeTurnFilter={null} hideTalkLines={false}
      isSaving={false} isStartingRun={false} isCancellingRun={false}
      selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
      onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()}
      onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()} onRefreshSavedFlows={vi.fn()}
      onSave={vi.fn()} onRun={vi.fn(() => Promise.resolve())} onCancel={vi.fn()}
      onBrowseDirectory={vi.fn(() => Promise.reject(new Error('unused')))}
      onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
    />,
  );
}

/** Opens the flow's session defaults from the toolbar's menu and answers the chat select. */
async function openResponderSelect(): Promise<HTMLSelectElement> {
  fireEvent.click(screen.getByTestId('toolbar-more-actions'));
  fireEvent.click(await screen.findByTestId('toolbar-default-pins'));
  const select = screen.getByLabelText('Answers the chat');
  if (!(select instanceof HTMLSelectElement)) throw new Error('the responder control is not a select');
  expect(screen.getByTestId('flow-default-pins-dialog').textContent).not.toContain('agt_');
  return select;
}

function chooseAndSave(select: HTMLSelectElement, value: string): void {
  fireEvent.change(select, { target: { value } });
  fireEvent.click(screen.getByTestId('default-pins-save-btn'));
}

const savedFile = (): ReturnType<typeof turnRoundFlowEngine.extractConfigFile> =>
  turnRoundFlowEngine.extractConfigFile(useFlowGraphStore.getState().toFlowGraph());

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
});

afterEach(() => {
  cleanup();
});

describe('who answers the session chat of a flow (1440x900)', () => {
  it('offers the flow\'s own agents, keeps the choice through save, duplicate and export, and clears the key', async () => {
    renderGraphView(chatFlow());
    let select = await openResponderSelect();
    expect(Array.from(select.options, (o) => o.textContent)).toEqual(['Orchestrator', 'Writer', 'Reviewer']);
    expect(select.value).toBe('');

    chooseAndSave(select, 'agt_reviewer');
    const graph = useFlowGraphStore.getState().toFlowGraph();
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(savedFile().default_responder_agent_id).toBe('agt_reviewer');
    expect(turnRoundFlowEngine.duplicateFlowGraph(graph).ui_meta?.default_responder_agent_id).toBe('agt_reviewer');
    const exported: unknown = JSON.parse(turnRoundFlowEngine.buildConfigFileDocument(graph).raw_json);
    expect(exported).toHaveProperty('default_responder_agent_id', 'agt_reviewer');

    select = await openResponderSelect();
    expect(select.value).toBe('agt_reviewer');
    chooseAndSave(select, '');
    expect(Object.hasOwn(savedFile(), 'default_responder_agent_id')).toBe(false);

    useFlowGraphStore.getState().undoGraphMutation();
    expect(savedFile().default_responder_agent_id).toBe('agt_reviewer');
  });

  it('shows an id that matches none of its agents as no longer in this flow, keeps it on open, and lets the user clear it', async () => {
    renderGraphView(chatFlow('agt_removed'));
    let select = await openResponderSelect();
    expect(select.value).toBe('agt_removed');
    expect(select.selectedOptions[0]?.textContent).toBe('No longer in this flow');

    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(savedFile().default_responder_agent_id).toBe('agt_removed');

    select = await openResponderSelect();
    chooseAndSave(select, '');
    expect(Object.hasOwn(savedFile(), 'default_responder_agent_id')).toBe(false);

    select = await openResponderSelect();
    expect(Array.from(select.options, (o) => o.textContent)).toEqual(['Orchestrator', 'Writer', 'Reviewer']);
  });
});

/** Opens the flow's session defaults from the toolbar's menu. */
async function openSessionDefaults(): Promise<HTMLElement> {
  fireEvent.click(screen.getByTestId('toolbar-more-actions'));
  fireEvent.click(await screen.findByTestId('toolbar-default-pins'));
  return screen.getByTestId('flow-default-pins-dialog');
}

function selectLabelled(label: string, scope: HTMLElement = document.body): HTMLSelectElement {
  const select = within(scope).getByLabelText(label);
  if (!(select instanceof HTMLSelectElement)) throw new Error(`${label} is not a select`);
  return select;
}

const optionWords = (select: HTMLSelectElement): (string | null)[] => Array.from(select.options, (o) => o.textContent);
const exportedFile = (): string => turnRoundFlowEngine.buildConfigFileDocument(useFlowGraphStore.getState().toFlowGraph()).raw_json;
const saveDialog = (): void => { fireEvent.click(screen.getByTestId('default-pins-save-btn')); };

describe('whether a flow\'s agents may ask you (1440x900)', () => {
  it('speaks Spanish in Session defaults, its pin problems included', async () => {
    setLocale('es');
    try {
      renderGraphView(chatFlow());
      const dialog = await openSessionDefaults();
      expect(dialog.textContent).toContain('Valores predeterminados de sesión');
      expect(optionWords(selectLabelled('Los agentes pueden preguntarte'))).toEqual(['Nunca', 'Cuando algo no esté claro', 'Siempre']);
      fireEvent.click(screen.getByTestId('default-pins-add-btn'));
      saveDialog();
      expect(screen.getByTestId('default-pins-error').textContent).toBe('El indicador n.º 1 necesita un nombre.');
    } finally {
      setLocale(null);
    }
  });

  it('shows Never for a flow without the key, offers the cap only while agents may ask, and keeps both through save, duplicate and export', async () => {
    renderGraphView(chatFlow());
    let dialog = await openSessionDefaults();
    const mayAsk = selectLabelled('Agents may ask you');
    expect(optionWords(mayAsk)).toEqual(['Never', 'When unclear', 'Always']);
    expect(mayAsk.value).toBe('never');
    expect(screen.queryByLabelText('Questions at once')).toBeNull();

    fireEvent.change(mayAsk, { target: { value: 'when_unclear' } });
    const atOnce = selectLabelled('Questions at once');
    expect(optionWords(atOnce)).toEqual(['1', '2', '3', '4', '5', '6', '7', '8']);
    expect(atOnce.value).toBe('5');
    expect(dialog.textContent).not.toMatch(/policy|asking|batch|when_unclear/i);
    fireEvent.change(atOnce, { target: { value: '3' } });
    saveDialog();

    const graph = useFlowGraphStore.getState().toFlowGraph();
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);
    expect(savedFile()).toMatchObject({ question_policy: 'when_unclear', max_questions_per_asking: 3 });
    expect(turnRoundFlowEngine.duplicateFlowGraph(graph).ui_meta).toMatchObject({ question_policy: 'when_unclear', max_questions_per_asking: 3 });
    const exported: unknown = JSON.parse(exportedFile());
    expect(exported).toMatchObject({ question_policy: 'when_unclear', max_questions_per_asking: 3 });

    dialog = await openSessionDefaults();
    expect(selectLabelled('Agents may ask you', dialog).value).toBe('when_unclear');
    expect(selectLabelled('Questions at once', dialog).value).toBe('3');
  });

  it('writes nothing on a Save that changed nothing: no key, no undo step, the file byte for byte the same', async () => {
    renderGraphView(chatFlow('agt_writer', { default_pins: [{ name: 'pass_rate', source: { kind: 'kpi', kpi_name: 'pass_rate' }, unit: ' % ' }] }));
    const before = exportedFile();
    await openSessionDefaults();
    saveDialog();
    expect(exportedFile()).toBe(before);
    expect(Object.hasOwn(savedFile(), 'question_policy')).toBe(false);
    expect(useFlowGraphStore.getState().isDirty).toBe(false);
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(0);
  });

  it('makes one Save that changes pins, responder, who may ask and the cap one undo step, and one Undo gives all of it back', async () => {
    renderGraphView(chatFlow());
    const before = exportedFile();
    await openSessionDefaults();
    fireEvent.click(screen.getByTestId('default-pins-add-btn'));
    fireEvent.change(screen.getByTestId('default-pin-name-0'), { target: { value: 'pass_rate' } });
    fireEvent.change(screen.getByTestId('default-pin-kpi-name-0'), { target: { value: 'pass_rate' } });
    fireEvent.change(selectLabelled('Answers the chat'), { target: { value: 'agt_reviewer' } });
    fireEvent.change(selectLabelled('Agents may ask you'), { target: { value: 'always' } });
    fireEvent.change(selectLabelled('Questions at once'), { target: { value: '8' } });
    saveDialog();

    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);
    expect(savedFile()).toMatchObject({
      default_pins: [{ name: 'pass_rate' }], default_responder_agent_id: 'agt_reviewer', question_policy: 'always', max_questions_per_asking: 8,
    });
    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    expect(exportedFile()).toBe(before);
  });

  it('shows a value written by hand that it does not offer as it is, and keeps it until the user changes it', async () => {
    const graph = chatFlow(undefined, { max_questions_per_asking: 9 });
    if (graph.ui_meta == null) throw new Error('the flow has no meta');
    Reflect.set(graph.ui_meta, 'question_policy', 'sometimes');
    renderGraphView(graph);
    const before = exportedFile();
    await openSessionDefaults();
    const mayAsk = selectLabelled('Agents may ask you');
    expect(mayAsk.value).toBe('sometimes');
    expect(mayAsk.selectedOptions[0]?.textContent).toBe('sometimes');
    expect(screen.queryByLabelText('Questions at once')).toBeNull();
    saveDialog();
    expect(exportedFile()).toBe(before);

    await openSessionDefaults();
    fireEvent.change(selectLabelled('Agents may ask you'), { target: { value: 'always' } });
    const atOnce = selectLabelled('Questions at once');
    expect(atOnce.value).toBe('9');
    expect(atOnce.selectedOptions[0]?.textContent).toBe('9');
    saveDialog();
    expect(savedFile()).toMatchObject({ question_policy: 'always', max_questions_per_asking: 9 });
  });

  it('lets a step say otherwise in the step inspector, and Same as the flow removes the step\'s key', async () => {
    renderGraphView(chatFlow());
    const stepId = useFlowGraphStore.getState().flowUiMeta?.turns[0]?.id ?? '';
    fireEvent.click(screen.getByTestId(`timeline-turn-${stepId}`));
    const stepAsk = (): HTMLSelectElement => selectLabelled('Agents may ask you', screen.getByTestId('step-inspector-drawer'));
    expect(optionWords(stepAsk())).toEqual(['Same as the flow', 'Never', 'When unclear', 'Always']);
    expect(stepAsk().value).toBe('');

    fireEvent.change(stepAsk(), { target: { value: 'never' } });
    const graph = useFlowGraphStore.getState().toFlowGraph();
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);
    expect(savedFile().turns[0]?.question_policy).toBe('never');
    expect(turnRoundFlowEngine.duplicateFlowGraph(graph).ui_meta?.turns[0]?.question_policy).toBe('never');
    const exported: unknown = JSON.parse(exportedFile());
    expect(exported).toMatchObject({ turns: [{ question_policy: 'never' }] });
    expect(stepAsk().value).toBe('never');

    // A step that lets its agents ask is bounded by the flow's cap, so the cap shows while the flow says Never.
    fireEvent.change(stepAsk(), { target: { value: 'always' } });
    const dialog = await openSessionDefaults();
    expect(selectLabelled('Agents may ask you', dialog).value).toBe('never');
    expect(selectLabelled('Questions at once', dialog).value).toBe('5');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    fireEvent.change(stepAsk(), { target: { value: '' } });
    expect(Object.hasOwn(savedFile().turns[0] ?? {}, 'question_policy')).toBe(false);
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(3);
  });
});
