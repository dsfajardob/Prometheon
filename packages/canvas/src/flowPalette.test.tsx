import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AgentProfile,
  CompiledThemePack,
  FlowNode,
  Project,
  ProjectFlowView,
  ThemeSlotValues,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  Toaster,
  clearActiveThemePack,
  clearToasts,
  setActiveThemePack,
  toast,
} from '@prometheon/ui';
import { DedicatedFlowGraphView } from './flows/DedicatedFlowGraphView';
import { FLOW_PALETTE_MIME_TYPE } from './flows/FlowGraphPaletteSidebar';
import {
  FLOATING_AGENTS_PANEL_WIDTH_PX,
  FLOATING_NODES_PANEL_WIDTH_PX,
  FLOATING_PANEL_FIT_GAP_PX,
  FLOATING_PANEL_INSET_PX,
  FLOATING_PANEL_TOP_PX,
  FlowPaletteHost,
  computeFloatingPaletteFitPadding,
} from './flows/FlowPaletteHost';
import { parseFlowPaletteDropPayload } from './flows/paletteHelpers';
import { createDefaultPluginRegistry } from './registry';
import { BaseFlowCanvas } from './workspace/BaseFlowCanvas';
import { FlowCanvas } from './FlowCanvas';

function packWithSlots(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'test-alts-07',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_alts07',
    stylesheet: '',
    runtime: { slots },
  };
}

function makeAgent(id: string, name: string, category: 'Cli' | 'Writer'): AgentProfile {
  return {
    id,
    name,
    role: category === 'Cli' ? 'CLI worker' : 'Reviewer',
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'claude',
      model: 'claude-sonnet-4',
      system_prompt: '',
      main_prompt: '',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 300 },
    ui_meta: {
      category,
      archived: false,
      icon_color: 'indigo',
      stop_on_repeat: false,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
    },
    created_at_utc_ms: 1,
    updated_at_utc_ms: 1,
  };
}

function makeNode(id: string, x: number, y: number): FlowNode {
  return {
    id,
    label: id,
    kind: { Agent: { agent_id: 'agt_writer', output_globs: [] } },
    position: { x, y },
    inputs: [{ id: 'in', label: 'In', data_type: 'Text', required: false, is_loop_feedback: false }],
    outputs: [{ id: 'out', label: 'Out', data_type: 'Text', required: false, is_loop_feedback: false }],
  };
}

function makeDataTransfer(): {
  readonly dataTransfer: {
    data: Record<string, string>;
    effectAllowed: string;
    dropEffect: string;
    setData: (type: string, value: string) => void;
    getData: (type: string) => string;
  };
} {
  const data: Record<string, string> = {};
  return {
    dataTransfer: {
      data,
      effectAllowed: '',
      dropEffect: '',
      setData: (type: string, value: string): void => {
        data[type] = value;
      },
      getData: (type: string): string => data[type] ?? '',
    },
  };
}

function makeProjectView(): { readonly project: Project; readonly flowView: ProjectFlowView } {
  const project: Project = {
    id: 'prj_test',
    name: 'Test Project',
    description: 'ALTS-07 test project',
    root_path: '/tmp/test-project',
    linked_folders: [],
    asset_output_subdir: '.',
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1,
    updated_at_utc_ms: 1,
  };
  const flowView: ProjectFlowView = {
    template: {
      id: 'tpl_test',
      name: 'Test Template',
      summary: 'ALTS-07 test template',
      role_slots: [
        { slot_key: 'writer', label: 'Writer', description: 'Draft step', required_output: null, required: true },
      ],
      slot_edges: [],
      loop_backs: [],
    },
    binding: {
      project_id: project.id,
      flow_template_id: 'tpl_test',
      slot_assignments: {},
      updated_at_utc_ms: 1,
    },
    ready_to_run: true,
    slot_readiness: [],
  };
  return { project, flowView };
}

function renderDedicatedView(rosterAgents: readonly AgentProfile[]): void {
  const registry = createDefaultPluginRegistry();
  useFlowGraphStore.setState({
    flowId: 'flow_alts07',
    name: 'ALTS-07 Flow',
    description: '',
    nodes: [makeNode('n_1', 120, 120), makeNode('n_2', 420, 120)],
    edges: [],
  });
  render(
    <DedicatedFlowGraphView
      registry={registry}
      apiBaseUrl="http://127.0.0.1:0"
      handoversClient={{ listFlowUsages: vi.fn(async () => []) }}
      rosterAgents={rosterAgents}
      savedFlows={[]}
      edgeMode="Forward"
      edgeInteraction="OutputHandoff"
      activeTurnFilter={null}
      hideTalkLines={false}
      isSaving={false}
      isStartingRun={false}
      isCancellingRun={false}
      selectedNode={null}
      bannerTitle=""
      bannerMessages={[]}
      canDismissBanner={false}
      onBackToFlows={vi.fn()}
      onChangeEdgeMode={vi.fn()}
      onChangeEdgeInteraction={vi.fn()}
      onChangeTurnFilter={vi.fn()}
      onToggleHideTalkLines={vi.fn()}
      onRefreshSavedFlows={vi.fn()}
      onSave={vi.fn()}
      onRun={vi.fn()}
      onCancel={vi.fn()}
      onBrowseDirectory={vi.fn()}
      onCheckDirectory={vi.fn()}
      onCreateDirectory={vi.fn()}
      onCloseInspector={vi.fn()}
      onUpdateNode={vi.fn()}
      onDeleteNode={vi.fn()}
      onDismissBanner={vi.fn()}
      invocationsClient={null}
    />,
  );
}

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
  clearToasts();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  clearToasts();
});

describe('ALTS-07: palette models (column, drawer, floating)', () => {
  const agents = [
    makeAgent('agt_cli', 'Claude CLI', 'Cli'),
    makeAgent('agt_writer', 'Writer', 'Writer'),
  ];

  it('keeps column sidebar unchanged under defaults and toggles cleanly', () => {
    renderDedicatedView(agents);

    const palette = screen.getByTestId('flow-graph-palette-sidebar');
    expect(palette.getAttribute('data-part')).toBe('panel');
    expect(palette.getAttribute('data-side')).toBe('left');
    expect(palette.className).toContain('order-1');
    expect(palette.className).toContain('border-r');
    // Hints, counts and section labels are quiet text at the floor, never a faded muted ink.
    expect(palette.innerHTML).not.toMatch(/text-muted-foreground\/(?:[1-9]\d)\b/);

    expect(screen.queryByTestId('flow-palette-floating-nodes')).toBeNull();
    expect(screen.queryByTestId('flow-palette-floating-agents')).toBeNull();

    const toggle = screen.getByTestId('flow-toggle-palette-sidebar');
    expect(toggle.className).toContain('left-0');
    expect(toggle.className).toContain('rounded-r-md');

    fireEvent.click(toggle);
    expect(screen.queryByTestId('flow-graph-palette-sidebar')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.getByTestId('flow-graph-palette-sidebar')).toBeTruthy();
  });

  it('renders drawer strip below the canvas for faceplate, filters agents, closes and reopens', () => {
    setActiveThemePack(packWithSlots({ 'palette.model': 'drawer' }));
    renderDedicatedView(agents);

    const palette = screen.getByTestId('flow-graph-palette-sidebar');
    expect(palette.getAttribute('data-palette-model')).toBe('drawer');
    expect(palette.getAttribute('data-part')).toBe('drawer');
    expect(palette.getAttribute('data-variant')).toBe('inline');
    expect(palette.getAttribute('data-state')).toBe('open');

    // Drawer sits AFTER the canvas validation scope inside the flex column.
    const canvasScope = screen.getByTestId('flow-canvas-validation-scope');
    const relation = canvasScope.compareDocumentPosition(palette);
    expect(relation & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // Contains every node option and agent row.
    expect(within(palette).getByTestId('palette-add-input')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-harness')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-code')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-loop')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-router')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-flow')).toBeTruthy();
    expect(within(palette).getByTestId('palette-add-gate')).toBeTruthy();
    expect(within(palette).getByTestId('palette-drag-agent-agt_cli')).toBeTruthy();
    expect(within(palette).getByTestId('palette-drag-agent-agt_writer')).toBeTruthy();

    // Filter works inside drawer.
    fireEvent.change(within(palette).getByTestId('palette-agent-search'), {
      target: { value: 'Writer' },
    });
    expect(within(palette).queryByTestId('palette-drag-agent-agt_cli')).toBeNull();
    expect(within(palette).getByTestId('palette-drag-agent-agt_writer')).toBeTruthy();

    // Close and reopen via flow-toggle-palette-sidebar.
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.queryByTestId('flow-graph-palette-sidebar')).toBeNull();
    const reopen = screen.getByTestId('flow-toggle-palette-sidebar');
    expect(reopen.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(reopen);
    expect(screen.getByTestId('flow-graph-palette-sidebar')).toBeTruthy();
  });

  it('renders two floating panels for kiln below the Step timeline and mirrors with palette.side', () => {
    setActiveThemePack(packWithSlots({ 'palette.model': 'floating', 'palette.side': 'left' }));
    renderDedicatedView(agents);

    const host = screen.getByTestId('flow-graph-palette-sidebar');
    expect(host.getAttribute('data-palette-model')).toBe('floating');
    expect(host.className).toContain('pointer-events-none');
    expect(host.className).toContain('top-14');

    const timeline = screen.getByTestId('flow-upper-timeline');
    expect(timeline.contains(host)).toBe(false);
    expect(timeline.compareDocumentPosition(host) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    const nodesPanel = screen.getByTestId('flow-palette-floating-nodes');
    const agentsPanel = screen.getByTestId('flow-palette-floating-agents');
    expect(nodesPanel.getAttribute('data-part')).toBe('panel');
    expect(agentsPanel.getAttribute('data-part')).toBe('panel');
    expect(nodesPanel.className).toContain('pointer-events-auto');
    expect(agentsPanel.className).toContain('pointer-events-auto');
    expect(nodesPanel.className).toContain('order-1');
    expect(agentsPanel.className).toContain('order-2');

    // Mirror to right side.
    act(() => {
      setActiveThemePack(packWithSlots({ 'palette.model': 'floating', 'palette.side': 'right' }));
    });
    expect(nodesPanel.className).toContain('order-2');
    expect(agentsPanel.className).toContain('order-1');

    // Collapse & reopen both panels.
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.queryByTestId('flow-palette-floating-nodes')).toBeNull();
    expect(screen.queryByTestId('flow-palette-floating-agents')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.getByTestId('flow-palette-floating-nodes')).toBeTruthy();
    expect(screen.getByTestId('flow-palette-floating-agents')).toBeTruthy();
  });

  it('supports dragging nodes and agents onto FlowCanvas from both drawer and floating panels', () => {
    for (const model of ['drawer', 'floating'] as const) {
      cleanup();
      setActiveThemePack(packWithSlots({ 'palette.model': model }));
      useFlowGraphStore.setState({
        flowId: `flow_drag_${model}`,
        name: 'Drag Flow',
        description: '',
        nodes: [],
        edges: [],
      });
      const registry = createDefaultPluginRegistry();
      render(
        <div className="relative h-[600px] w-[1200px]">
          <FlowPaletteHost
            rosterAgents={agents}
            onAddNodeKind={vi.fn()}
            onAddAgent={vi.fn()}
            collapsed={false}
            onToggleCollapse={vi.fn()}
          />
          <FlowCanvas registry={registry} edgeMode="Forward" paletteAgents={agents} />
        </div>,
      );

      const canvas = screen.getByTestId('flow-canvas');

      // Drag a node kind from palette onto canvas.
      const nodeDt = makeDataTransfer();
      fireEvent.dragStart(screen.getByTestId('palette-add-input'), nodeDt);
      const rawNode = nodeDt.dataTransfer.getData(FLOW_PALETTE_MIME_TYPE);
      expect(parseFlowPaletteDropPayload(rawNode)).toEqual({ type: 'node', kind: 'Input' });
      fireEvent.drop(canvas, { clientX: 300, clientY: 240, dataTransfer: nodeDt.dataTransfer });
      expect(useFlowGraphStore.getState().nodes.some((n) => 'Input' in n.kind)).toBe(true);

      // Drag an agent from palette onto canvas.
      const agentDt = makeDataTransfer();
      fireEvent.dragStart(screen.getByTestId('palette-drag-agent-agt_writer'), agentDt);
      const rawAgent = agentDt.dataTransfer.getData(FLOW_PALETTE_MIME_TYPE);
      expect(parseFlowPaletteDropPayload(rawAgent)).toEqual({ type: 'agent', agentId: 'agt_writer' });
      fireEvent.drop(canvas, { clientX: 520, clientY: 240, dataTransfer: agentDt.dataTransfer });
      expect(useFlowGraphStore.getState().nodes.some((n) => 'Agent' in n.kind && n.kind.Agent.agent_id === 'agt_writer')).toBe(true);
    }
  });

  it('offers Code in the palette and adds it by click and by drop', () => {
    renderDedicatedView(agents);
    const palette = screen.getByTestId('flow-graph-palette-sidebar');
    const codeOption = within(palette).getByTestId('palette-add-code');
    expect(codeOption.textContent).toContain('Code');
    expect(codeOption.textContent).toContain('Runs a program and reads what it prints');
    fireEvent.click(codeOption);
    expect(useFlowGraphStore.getState().nodes.filter((n) => 'Code' in n.kind)).toHaveLength(1);

    const dt = makeDataTransfer();
    fireEvent.dragStart(codeOption, dt);
    expect(parseFlowPaletteDropPayload(dt.dataTransfer.getData(FLOW_PALETTE_MIME_TYPE))).toEqual({ type: 'node', kind: 'Code' });
    fireEvent.drop(screen.getByTestId('flow-canvas'), { clientX: 300, clientY: 240, dataTransfer: dt.dataTransfer });
    expect(useFlowGraphStore.getState().nodes.filter((n) => 'Code' in n.kind)).toHaveLength(2);
    // A dragged Router is kept too (the same check dropped it).
    expect(parseFlowPaletteDropPayload(JSON.stringify({ type: 'node', kind: 'Router' }))).toEqual({ type: 'node', kind: 'Router' });
  });

  it('computes floating fitView padding clearing both panels and mirrors on palette.side', () => {
    const leftPad = computeFloatingPaletteFitPadding('left', false);
    const expectedNodes = FLOATING_PANEL_INSET_PX + FLOATING_NODES_PANEL_WIDTH_PX + FLOATING_PANEL_FIT_GAP_PX;
    const expectedAgents = FLOATING_PANEL_INSET_PX + FLOATING_AGENTS_PANEL_WIDTH_PX + FLOATING_PANEL_FIT_GAP_PX;
    expect(leftPad).toEqual({
      top: `${String(FLOATING_PANEL_TOP_PX + FLOATING_PANEL_FIT_GAP_PX)}px`,
      bottom: '32px',
      left: `${String(expectedNodes)}px`,
      right: `${String(expectedAgents)}px`,
    });

    const rightPad = computeFloatingPaletteFitPadding('right', false);
    expect(rightPad?.left).toBe(`${String(expectedAgents)}px`);
    expect(rightPad?.right).toBe(`${String(expectedNodes)}px`);

    expect(computeFloatingPaletteFitPadding('left', true)).toBeUndefined();
    expect(computeFloatingPaletteFitPadding('right', true)).toBeUndefined();
  });
});

describe('ALTS-07: hud.position, hud.align and toast.corner bottom-center', () => {
  it('keeps flow-canvas-hud in its default top-right chrome for base and moves it for theme packs', () => {
    const registry = createDefaultPluginRegistry();
    const { container } = render(<FlowCanvas registry={registry} edgeMode="Forward" />);

    const defaultHud = screen.getByTestId('flow-canvas-hud');
    expect(defaultHud.parentElement?.className).toContain('top-3');
    expect(defaultHud.parentElement?.className).toContain('justify-between');

    act(() => {
      setActiveThemePack(packWithSlots({ 'hud.position': 'top', 'hud.align': 'center' }));
    });
    const kilnHud = screen.getByTestId('flow-canvas-hud');
    expect(kilnHud.getAttribute('data-hud-position')).toBe('top');
    expect(kilnHud.getAttribute('data-hud-align')).toBe('center');
    expect(kilnHud.parentElement?.className).toContain('top-3');
    expect(kilnHud.parentElement?.className).toContain('justify-center');
    // Controls stay in their dedicated non-overlapping bottom-left slot so flow-canvas-hud never covers them.
    const kilnControls = container.querySelector('.react-flow__controls');
    expect(kilnControls?.className).toContain('bottom');
    expect(kilnControls?.className).toContain('left');
    expect(kilnControls?.className).toContain('vertical');

    act(() => {
      setActiveThemePack(packWithSlots({ 'hud.position': 'bottom', 'hud.align': 'end' }));
    });
    const bottomHud = screen.getByTestId('flow-canvas-hud');
    expect(bottomHud.getAttribute('data-hud-position')).toBe('bottom');
    expect(bottomHud.getAttribute('data-hud-align')).toBe('end');
    expect(bottomHud.parentElement?.className).toContain('bottom-3');
    expect(bottomHud.parentElement?.className).toContain('justify-end');
    expect(bottomHud.parentElement?.className).toContain('pr-56');

    act(() => {
      setActiveThemePack(packWithSlots({ 'hud.position': 'bottom', 'hud.align': 'start' }));
    });
    const bottomStartHud = screen.getByTestId('flow-canvas-hud');
    expect(bottomStartHud.parentElement?.className).toContain('bottom-3');
    expect(bottomStartHud.parentElement?.className).toContain('justify-start');
    expect(bottomStartHud.parentElement?.className).toContain('pl-11');

    act(() => {
      setActiveThemePack(packWithSlots({ 'hud.position': 'top', 'hud.align': 'start' }));
    });
    const topStartHud = screen.getByTestId('flow-canvas-hud');
    expect(topStartHud.parentElement?.className).toContain('top-3');
    expect(topStartHud.parentElement?.className).toContain('justify-start');
    expect(topStartHud.parentElement?.contains(screen.getByTestId('flow-canvas-quick-add-trigger'))).toBe(true);
  });

  it('drops flow-ask-builder-btn below top-end flow-canvas-hud for non-builtin themes', () => {
    setActiveThemePack(packWithSlots({ 'hud.position': 'top', 'hud.align': 'end' }));
    renderDedicatedView([makeAgent('agt_writer', 'Writer', 'Writer')]);
    const askBuilderWrap = screen.getByTestId('flow-ask-builder-btn').parentElement;
    expect(askBuilderWrap?.className).toContain('top-14');
    expect(askBuilderWrap?.className).toContain('right-3');
  });

  it('positions BaseFlowCanvas Controls and orientation from hud.position and hud.align', () => {
    const { project, flowView } = makeProjectView();
    const { container, rerender } = render(
      <BaseFlowCanvas
        project={project}
        flowView={flowView}
        availableAgents={[]}
        harnesses={[]}
        onAssignSlot={vi.fn()}
      />,
    );

    const root = screen.getByTestId('base-flow-canvas');
    expect(root.getAttribute('data-hud-position')).toBe('bottom');
    expect(root.getAttribute('data-hud-align')).toBe('start');
    expect(container.querySelector('.react-flow__controls')?.className).toContain('vertical');

    act(() => {
      setActiveThemePack(packWithSlots({ 'hud.position': 'top', 'hud.align': 'center' }));
    });
    rerender(
      <BaseFlowCanvas
        project={project}
        flowView={flowView}
        availableAgents={[]}
        harnesses={[]}
        onAssignSlot={vi.fn()}
      />,
    );
    expect(root.getAttribute('data-hud-position')).toBe('top');
    expect(root.getAttribute('data-hud-align')).toBe('center');
    const controls = container.querySelector('.react-flow__controls');
    expect(controls?.className).toContain('top');
    expect(controls?.className).toContain('center');
    expect(controls?.className).toContain('horizontal');
  });

  it('centers bottom-center toasts and clears the dock when nav.model is dock', () => {
    setActiveThemePack(packWithSlots({ 'toast.corner': 'bottom-center', 'nav.model': 'dock' }));
    render(<Toaster />);
    act(() => {
      toast.info('Flow saved', { durationMs: 0 });
    });

    const toaster = screen.getByTestId('prometheon-toaster');
    expect(toaster.getAttribute('data-corner')).toBe('bottom-center');
    expect(toaster.className).toContain('left-1/2');
    expect(toaster.className).toContain('-translate-x-1/2');
    expect(toaster.style.bottom).toBe('calc(var(--dock-clearance) + 1rem)');
  });
});
