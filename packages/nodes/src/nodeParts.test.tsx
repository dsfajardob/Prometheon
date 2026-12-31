/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { ReactElement } from 'react';
import {
  THEME_PART_VARIANTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  CompiledThemePack,
  FlowNode,
  FlowTurnDef,
  NodeKind,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
  ThemePartKind,
  ThemePartStatus,
  ThemePartVariant,
  ThemeStatusName,
} from '@prometheon/contracts';
import {
  I18nProvider,
  ThemeProvider,
  clearActiveThemePack,
  setActiveThemePack,
  setLocale,
} from '@prometheon/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { LoopPackageContainer } from './LoopPackageContainer';
import {
  DEFAULT_PORT_SHAPE,
  NodeCardShell,
  resolveNodePartKind,
  resolveNodePartStatus,
  resolvePortShape,
} from './NodeCardShell';
import { TurnGroupContainer, stepFrameRise } from './TurnGroupContainer';
import {
  BaseFlowSlotNode,
  BaseFlowTerminalNode,
  agentNodePlugin,
  codeNodePlugin,
  endNodePlugin,
  inputNodePlugin,
  loopControllerNodePlugin,
  routerNodePlugin,
  startNodePlugin,
  subflowNodePlugin,
} from './index';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const STYLES_CSS = readFileSync(join(ROOT, 'packages', 'canvas', 'src', 'styles.css'), 'utf8');
const THEME_CSS = readFileSync(join(ROOT, 'packages', 'canvas', 'src', 'theme.generated.css'), 'utf8');
const EXTREME_CSS = readFileSync(join(ROOT, 'tests', 'fixtures', 'compiled-themes', 'extreme.css'), 'utf8');
const EXTREME_RUNTIME: unknown = JSON.parse(
  readFileSync(join(ROOT, 'tests', 'fixtures', 'compiled-themes', 'extreme.runtime.json'), 'utf8'),
);

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setLocale('en');
});

function makeRuntime(nodeId: string, status: NodeRunStatus): NodeRuntimeState {
  return {
    nodeId,
    status,
    iteration: 1,
    tokenUsage: { input_tokens: 120, output_tokens: 80 },
    quotaStatus: 'Healthy',
    breakReason: null,
    outputs: {},
    logAsset: null,
    error: null,
  };
}

function makeFlowNode(id: string, kind: NodeKind, gateRole?: 'AutoDecision' | 'LoopRouter' | 'HumanReview'): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: `Node ${id}`,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ...(gateRole !== undefined ? { ui_meta: { gate_role: gateRole } } : {}),
  };
}

const SAMPLE_INPUTS: readonly PortSpec[] = [
  { id: 'prompt', label: 'Prompt', data_type: 'Text', required: true, is_loop_feedback: false },
];
const SAMPLE_OUTPUTS: readonly PortSpec[] = [
  { id: 'out', label: 'Output', data_type: 'Text', required: false, is_loop_feedback: false },
];

function renderWithFlow(ui: ReactElement): ReturnType<typeof render> {
  return render(
    <I18nProvider>
      <ReactFlowProvider>{ui}</ReactFlowProvider>
    </I18nProvider>,
  );
}

function blockOf(source: string, header: string): string {
  const start = source.indexOf(`${header} {`);
  if (start < 0) return '';
  let depth = 0;
  for (let i = source.indexOf('{', start); i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    else if (source[i] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  return '';
}

function declarationsOf(source: string, header: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const m of blockOf(source, header).matchAll(/^\s*(--[\w-]+):\s*([^;]+);/gm)) {
    found.set(m[1] ?? '', (m[2] ?? '').trim());
  }
  return found;
}

describe('NodeCardShell theme contract parts (GRAPH-03)', () => {
  it.each([
    [undefined, 'idle'],
    ['Pending', 'idle'],
    ['Skipped', 'idle'],
    ['Cancelled', 'idle'],
    ['Running', 'running'],
    ['RolledBack', 'blocked'],
    ['Succeeded', 'done'],
    ['Failed', 'failed'],
  ] as const satisfies readonly (readonly [NodeRunStatus | undefined, ThemeStatusName])[])(
    'maps NodeRunStatus %s to contract status %s on card, header and status dot',
    (runStatus, expected) => {
      expect(resolveNodePartStatus(runStatus)).toBe(expected);
      const node = agentNodePlugin.createDefaultNode('agent-status', { x: 0, y: 0 });
      renderWithFlow(
        <NodeCardShell
          node={node}
          nodeId={node.id}
          title="Writer"
          kindLabel="Agent"
          kindBadgeTone="info"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          runtime={runStatus !== undefined ? makeRuntime(node.id, runStatus) : undefined}
          inputs={SAMPLE_INPUTS}
          outputs={SAMPLE_OUTPUTS}
        >
          <p>Body</p>
        </NodeCardShell>,
      );

      const card = screen.getByTestId('node-card-agent-status');
      expect(card.getAttribute('data-part')).toBe('node-card');
      expect(card.getAttribute('data-variant')).toBe('standard');
      expect(card.getAttribute('data-kind')).toBe('agent');
      expect(card.getAttribute('data-status')).toBe(expected);

      const header = card.querySelector('[data-part="node-header"]');
      expect(header?.getAttribute('data-variant')).toBe('standard');
      expect(header?.getAttribute('data-kind')).toBe('agent');
      expect(header?.getAttribute('data-status')).toBe(expected);

      const dot = screen.getByTestId('node-status-dot-agent-status');
      expect(dot.getAttribute('data-part')).toBe('status-glyph');
      expect(dot.getAttribute('data-variant')).toBe('dot');
      expect(dot.getAttribute('data-status')).toBe(expected);
    },
  );

  it('resolves every FlowNode kind and label fallback (including Spanish InputNodeCard) to contract kinds', () => {
    const cases: readonly (readonly [FlowNode, ThemePartKind<'node-card'>])[] = [
      [makeFlowNode('s', { Start: {} }), 'start'],
      [makeFlowNode('e', { End: {} }), 'end'],
      [makeFlowNode('i', { Input: { value: { Text: 'hi' } } }), 'input'],
      [makeFlowNode('a', { Agent: { output_globs: [] } }), 'agent'],
      [makeFlowNode('g', { Agent: { output_globs: [] } }, 'HumanReview'), 'gate'],
      [makeFlowNode('c', { Code: { language: 'Python', script: '', output_kind: 'Text' } }), 'agent'],
      [makeFlowNode('h', { Harness: { cli_bin: 'claude', args_template: [], prompt_template: '', output_globs: [] } }), 'agent'],
      [loopControllerNodePlugin.createDefaultNode('l', { x: 0, y: 0 }), 'loop'],
      [routerNodePlugin.createDefaultNode('r', { x: 0, y: 0 }), 'gate'],
      [subflowNodePlugin.createDefaultNode('sf', { x: 0, y: 0 }), 'subflow'],
    ];

    for (const [node, expected] of cases) {
      expect(resolveNodePartKind(node, 'Fallback'), node.id).toBe(expected);
    }

    // InputNodeCard passes `node` on NodeCardShell; verify both English and Spanish resolve to `input`.
    const inputNode = inputNodePlugin.createDefaultNode('in-en', { x: 0, y: 0 });
    const InputCard = inputNodePlugin.CardComponent;
    renderWithFlow(<InputCard node={inputNode} selected={false} runtime={undefined} />);
    expect(screen.getByTestId('node-card-in-en').getAttribute('data-kind')).toBe('input');

    cleanup();
    setLocale('es');
    const inputNodeEs = inputNodePlugin.createDefaultNode('in-es', { x: 0, y: 0 });
    renderWithFlow(<InputCard node={inputNodeEs} selected={false} runtime={undefined} />);
    expect(screen.getByTestId('node-card-in-es').getAttribute('data-kind')).toBe('input');
  });

  it('writes selected, disabled and dragging states, footer part, and port parts on handles', () => {
    const codeNode = codeNodePlugin.createDefaultNode('code-1', { x: 0, y: 0 });
    renderWithFlow(
      <NodeCardShell
        node={codeNode}
        nodeId={codeNode.id}
        title="Transform"
        kindLabel="Code"
        kindBadgeTone="accent"
        accentClass="border-border"
        icon={<span />}
        selected
        disabled
        dragging
        cardVariant="banner"
        portShape="socket"
        runtime={makeRuntime(codeNode.id, 'Running')}
        inputs={SAMPLE_INPUTS}
        outputs={SAMPLE_OUTPUTS}
        footerSlot={<span>Footer actions</span>}
      >
        <p>Body</p>
      </NodeCardShell>,
    );

    const card = screen.getByTestId('node-card-code-1');
    expect(card.getAttribute('data-part')).toBe('node-card');
    expect(card.getAttribute('data-variant')).toBe('banner');
    expect(card.getAttribute('data-kind')).toBe('agent');
    expect(card.getAttribute('data-state')).toBe('selected disabled dragging');
    expect(card.getAttribute('data-status')).toBe('running');
    expect(card.getAttribute('data-selected')).toBe('true');
    expect(card.getAttribute('data-disabled')).toBe('true');

    const footer = card.querySelector('[data-part="node-footer"]');
    expect(footer?.textContent).toBe('Footer actions');

    const inHandle = screen.getByTestId('port-row-in-prompt').querySelector('.prometheon-port-handle');
    expect(inHandle?.getAttribute('data-part')).toBe('port');
    expect(inHandle?.getAttribute('data-kind')).toBe('input');
    expect(inHandle?.getAttribute('data-variant')).toBe('socket');
    expect(inHandle?.getAttribute('data-state')).toBe('disabled');
    expect(inHandle?.getAttribute('data-port-id')).toBe('prompt');

    const outHandle = screen.getByTestId('port-row-out-out').querySelector('.prometheon-port-handle');
    expect(outHandle?.getAttribute('data-part')).toBe('port');
    expect(outHandle?.getAttribute('data-kind')).toBe('output');
    expect(outHandle?.getAttribute('data-variant')).toBe('socket');
    expect(outHandle?.getAttribute('data-state')).toBe('disabled');
    expect(outHandle?.getAttribute('data-port-id')).toBe('out');
  });

  it('omits data-state when unselected, enabled and not dragging, and omits node-footer without footerSlot', () => {
    const node = agentNodePlugin.createDefaultNode('agent-plain', { x: 0, y: 0 });
    renderWithFlow(
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title="Plain"
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass="border-border"
        icon={<span />}
        selected={false}
        runtime={undefined}
        inputs={SAMPLE_INPUTS}
        outputs={SAMPLE_OUTPUTS}
      >
        <p>Body</p>
      </NodeCardShell>,
    );

    const card = screen.getByTestId('node-card-agent-plain');
    expect(card.hasAttribute('data-state')).toBe(false);
    expect(card.querySelector('[data-part="node-footer"]')).toBeNull();
    expect(DEFAULT_PORT_SHAPE).toBe('dot');
    const handle = screen.getByTestId('port-row-in-prompt').querySelector('.prometheon-port-handle');
    expect(handle?.getAttribute('data-variant')).toBe('dot');
    expect(handle?.hasAttribute('data-state')).toBe(false);
  });
});

describe('LoopPackageContainer theme contract parts (GRAPH-03)', () => {
  it('tags loop-frame, loop node-header, status-glyph and all three handle rails as port parts', () => {
    const node = loopControllerNodePlugin.createDefaultNode('loop-parts', { x: 0, y: 0 });
    renderWithFlow(
      <LoopPackageContainer
        node={node}
        selected
        runtime={makeRuntime(node.id, 'Running')}
        portShape="ring"
      />,
    );

    const frame = screen.getByTestId('node-card-loop-parts');
    expect(frame.getAttribute('data-part')).toBe('loop-frame');
    expect(frame.getAttribute('data-state')).toBe('selected');
    expect(frame.getAttribute('data-selected')).toBe('true');

    const header = frame.querySelector('[data-part="node-header"]');
    expect(header?.getAttribute('data-variant')).toBe('standard');
    expect(header?.getAttribute('data-kind')).toBe('loop');
    expect(header?.getAttribute('data-status')).toBe('running');

    const dot = screen.getByTestId('node-status-dot-loop-parts');
    expect(dot.getAttribute('data-part')).toBe('status-glyph');
    expect(dot.getAttribute('data-variant')).toBe('dot');
    expect(dot.getAttribute('data-status')).toBe('running');

    const ports = [...frame.querySelectorAll('[data-part="port"]')];
    expect(ports.length).toBe(node.inputs.length + node.outputs.length);
    for (const portEl of ports) {
      expect(portEl.getAttribute('data-variant')).toBe('ring');
      const dir = portEl.getAttribute('data-port-direction');
      expect(portEl.getAttribute('data-kind')).toBe(dir === 'Input' ? 'input' : 'output');
    }
  });
});

describe('TurnGroupContainer theme contract parts (GRAPH-03)', () => {
  const turn: FlowTurnDef = {
    id: 'step-1',
    title: '1 Plan',
    description: '',
    order_index: 1,
    output_name: 'plan',
    output_kind: 'Text',
  };

  it.each([
    ['slate', 'plain'],
    ['violet', 'tinted'],
  ] as const)('tags step-frame variant %s -> %s, states and step-title status', (tone, expectedVariant) => {
    renderWithFlow(
      <TurnGroupContainer
        turn={turn}
        tone={tone}
        width={420}
        height={240}
        memberCount={2}
        completedCount={2}
        active
        isDropTarget
      />,
    );

    const frame = screen.getByTestId('turn-group-container-step-1');
    expect(frame.getAttribute('data-part')).toBe('step-frame');
    expect(frame.getAttribute('data-variant')).toBe(expectedVariant);
    expect(frame.getAttribute('data-state')).toBe('selected drop-target');
    expect(frame.getAttribute('data-status')).toBe('done');
    expect(frame.style.width).toBe('420px');
    expect(frame.style.height).toBe('240px');

    const title = frame.querySelector('[data-part="step-title"]');
    expect(title?.textContent).toBe('Plan');
    expect(title?.getAttribute('data-status')).toBe('done');
  });

  it('honours an explicit run status on step-frame and step-title', () => {
    const statuses: readonly ThemePartStatus<'step-frame'>[] = ['idle', 'running', 'blocked', 'done', 'failed'];
    for (const status of statuses) {
      cleanup();
      renderWithFlow(
        <TurnGroupContainer
          turn={turn}
          tone="slate"
          width={380}
          height={200}
          memberCount={1}
          status={status}
        />,
      );
      const frame = screen.getByTestId('turn-group-container-step-1');
      expect(frame.getAttribute('data-status')).toBe(status);
      expect(frame.querySelector('[data-part="step-title"]')?.getAttribute('data-status')).toBe(status);
      expect(frame.hasAttribute('data-state')).toBe(false);
    }
  });

  it('grows upward when a theme sets the step title taller than the room above the first card (N4)', () => {
    // Room enough: nothing moves. A 48 px display title in a 58 px header row, 10 px down: 22 px.
    expect(stepFrameRise(30, 54)).toBe(0);
    expect(stepFrameRise(68, 54)).toBe(22);
    expect(stepFrameRise(Number.NaN, 54)).toBe(0);
    // The header measures 58 px high, 10 px below the frame's top: the frame rises 22 px and
    // grows by as much, so the cards (54 px down from where it was) stay clear of the title.
    const height = vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockImplementation(function (this: HTMLElement) {
      return this.classList.contains('turn-group-drag-handle') ? 58 : 0;
    });
    const top = vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockImplementation(function (this: HTMLElement) {
      return this.classList.contains('turn-group-drag-handle') ? 10 : 0;
    });
    try {
      renderWithFlow(<TurnGroupContainer turn={turn} tone="slate" width={380} height={200} bodyTop={54} memberCount={1} />);
      const frame = screen.getByTestId('turn-group-container-step-1');
      expect(frame.getAttribute('data-title-rise')).toBe('22');
      expect([frame.style.height, frame.style.marginTop]).toEqual(['222px', '-22px']);
      cleanup();
      // Without a body offset (no cards to keep clear of) the frame keeps its box.
      renderWithFlow(<TurnGroupContainer turn={turn} tone="slate" width={380} height={200} memberCount={1} />);
      expect(screen.getByTestId('turn-group-container-step-1').style.height).toBe('200px');
    } finally {
      height.mockRestore();
      top.mockRestore();
    }
  });
});

describe('Port stylesheet contract and extreme fixture canvas reset (GRAPH-03)', () => {
  it('keeps the 14px port hit target in @layer host without !important and styles all four port shapes', () => {
    const hostLayer = blockOf(STYLES_CSS, '@layer host');
    const portRule = blockOf(hostLayer, '.prometheon-port-handle.react-flow__handle');
    expect(portRule).toContain('width: 14px;');
    expect(portRule).toContain('height: 14px;');
    expect(portRule).toContain('min-width: 14px;');
    expect(portRule).toContain('min-height: 14px;');
    expect(portRule).not.toContain('!important');

    for (const shape of ['square', 'ring', 'socket'] as const satisfies readonly ThemePartVariant<'port'>[]) {
      expect(hostLayer).toContain(`[data-variant='${shape}']`);
      expect(hostLayer).toContain(`[data-port-shape='${shape}']`);
    }

    for (const shape of THEME_PART_VARIANTS.port) {
      expect(resolvePortShape(shape)).toBe(shape);
    }
    expect(resolvePortShape('unknown')).toBe('dot');
  });

  it('resets spacing, control heights and type sizes inside graph-canvas under the extreme fixture', () => {
    const baseCanvas = declarationsOf(THEME_CSS, ':root [data-part="graph-canvas"]');
    const extremeLightCanvas = declarationsOf(EXTREME_CSS, ':root[data-theme-pack="extreme"] [data-part="graph-canvas"]');
    const extremeDarkCanvas = declarationsOf(EXTREME_CSS, ':root[data-theme-pack="extreme"].dark [data-part="graph-canvas"]');

    expect(baseCanvas.size).toBeGreaterThan(0);
    expect(extremeLightCanvas).toEqual(baseCanvas);
    expect(extremeDarkCanvas).toEqual(baseCanvas);
    expect(extremeLightCanvas.get('--spacing')).toBe('0.25rem');
    expect(extremeLightCanvas.get('--control-scale')).toBe('1');
    expect(extremeLightCanvas.get('--control-height-md')).toBe('32px');
    expect(extremeLightCanvas.get('--text-xs')).toBe('12px');

    const asRecord = (value: unknown): Readonly<Record<string, unknown>> | undefined =>
      typeof value === 'object' && value !== null && !Array.isArray(value)
        ? Object.fromEntries(Object.entries(value))
        : undefined;
    const extremePorts = asRecord(asRecord(EXTREME_RUNTIME)?.['graph'])?.['ports'];
    const extremePortShape = resolvePortShape(asRecord(extremePorts)?.['shape']);
    expect(extremePortShape).toBe('socket');

    // Rendering a standard agent card with extreme's port shape keeps host dimensions and 14px port wrappers intact.
    const node = agentNodePlugin.createDefaultNode('agent-extreme', { x: 0, y: 0 });
    renderWithFlow(
      <div data-part="graph-canvas">
        <NodeCardShell
          node={node}
          nodeId={node.id}
          title="Extreme check"
          kindLabel="Agent"
          kindBadgeTone="info"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          portShape={extremePortShape}
          runtime={undefined}
          inputs={SAMPLE_INPUTS}
          outputs={SAMPLE_OUTPUTS}
        >
          <p>Body</p>
        </NodeCardShell>
      </div>,
    );

    const card = screen.getByTestId('node-card-agent-extreme');
    expect(card.className).toContain('w-[212px]');
    expect(card.className).toContain('min-h-[82px]');
    const wrapper = screen.getByTestId('port-row-in-prompt');
    expect(wrapper.className).toContain('h-3.5');
    expect(wrapper.className).toContain('w-3.5');
    expect(wrapper.querySelector('[data-part="port"]')?.getAttribute('data-variant')).toBe('socket');
  });
});

describe('SWEEP-01 standalone cards and StatusIndicator glyphs', () => {
  it('tags StartNodeCard, EndNodeCard, GateVariantCard, BaseFlowSlotNode, and BaseFlowTerminalNode', () => {
    const startNode = startNodePlugin.createDefaultNode('s-part', { x: 0, y: 0 });
    const StartCard = startNodePlugin.CardComponent;
    renderWithFlow(<StartCard node={startNode} selected runtime={makeRuntime(startNode.id, 'Succeeded')} />);
    const startEl = screen.getByTestId('node-card-s-part');
    expect(startEl.getAttribute('data-part')).toBe('node-card');
    expect(startEl.getAttribute('data-kind')).toBe('start');
    expect(startEl.getAttribute('data-state')).toBe('selected');
    expect(startEl.getAttribute('data-status')).toBe('done');
    expect(startEl.querySelector('[data-part="port"]')?.getAttribute('data-kind')).toBe('output');

    cleanup();
    const endNode = endNodePlugin.createDefaultNode('e-part', { x: 0, y: 0 });
    const EndCard = endNodePlugin.CardComponent;
    renderWithFlow(<EndCard node={endNode} selected={false} runtime={undefined} />);
    const endEl = screen.getByTestId('node-card-e-part');
    expect(endEl.getAttribute('data-part')).toBe('node-card');
    expect(endEl.getAttribute('data-kind')).toBe('end');
    expect(endEl.getAttribute('data-status')).toBe('idle');
    expect(endEl.querySelector('[data-part="port"]')?.getAttribute('data-state')).toBe('disabled');

    for (const gateRole of ['AutoDecision', 'LoopRouter', 'HumanReview'] as const) {
      cleanup();
      const gateNode = makeFlowNode(`g-${gateRole}`, { Agent: { output_globs: [] } }, gateRole);
      const AgentCard = agentNodePlugin.CardComponent;
      renderWithFlow(<AgentCard node={gateNode} selected runtime={makeRuntime(gateNode.id, 'Running')} />);
      const gateEl = screen.getByTestId(`node-card-g-${gateRole}`);
      expect(gateEl.getAttribute('data-part')).toBe('node-card');
      expect(gateEl.getAttribute('data-kind')).toBe('gate');
      expect(gateEl.getAttribute('data-status')).toBe('running');
      expect(gateEl.querySelectorAll('[data-part="port"]').length).toBeGreaterThan(0);
    }

    cleanup();
    renderWithFlow(
      <BaseFlowSlotNode
        id="slot-1"
        type="base-flow-slot"
        selected
        dragging={false}
        zIndex={1}
        selectable
        deletable
        draggable
        isConnectable
        positionAbsoluteX={0}
        positionAbsoluteY={0}
        data={{
          stepBadge: '1',
          slot: { slot_key: 'writer', label: 'Writer', description: 'Writes', required: true },
          availableAgents: [],
          harnesses: [],
          onAssignAgent: () => {},
        }}
      />,
    );
    const slotEl = screen.getByTestId('base-flow-slot-writer');
    expect(slotEl.getAttribute('data-part')).toBe('node-card');
    expect(slotEl.getAttribute('data-kind')).toBe('agent');
    expect(slotEl.getAttribute('data-state')).toBe('selected');

    cleanup();
    renderWithFlow(
      <BaseFlowTerminalNode
        id="term-in"
        type="base-flow-terminal"
        selected={false}
        dragging={false}
        zIndex={1}
        selectable
        deletable
        draggable
        isConnectable
        positionAbsoluteX={0}
        positionAbsoluteY={0}
        data={{ terminalKind: 'input', title: 'Input' }}
      />,
    );
    const termEl = screen.getByTestId('base-flow-terminal-input');
    expect(termEl.getAttribute('data-part')).toBe('node-card');
    expect(termEl.getAttribute('data-kind')).toBe('input');
  });

  it('switches node-status-dot-* glyph family via StatusIndicator on NodeCardShell and LoopPackageContainer', () => {
    const families: readonly ThemePartVariant<'status-glyph'>[] = ['dot', 'mark', 'lamp', 'block'];
    for (const family of families) {
      cleanup();
      const pack: CompiledThemePack = {
        id: `glyph-${family}`,
        version: '1.0.0',
        modes: ['light', 'dark'],
        compiled_hash: `hash-${family}`,
        stylesheet: '',
        runtime: { slots: { 'status.glyph': family } },
        assets: [],
      };
      setActiveThemePack(pack);

      const agentNode = agentNodePlugin.createDefaultNode('glyph-agent', { x: 0, y: 0 });
      const loopNode = loopControllerNodePlugin.createDefaultNode('glyph-loop', { x: 0, y: 0 });
      render(
        <ThemeProvider>
          <I18nProvider>
            <ReactFlowProvider>
              <NodeCardShell
                node={agentNode}
                nodeId={agentNode.id}
                title="Writer"
                kindLabel="Agent"
                kindBadgeTone="info"
                accentClass="border-border"
                icon={<span />}
                selected={false}
                runtime={makeRuntime(agentNode.id, 'Running')}
                inputs={SAMPLE_INPUTS}
                outputs={SAMPLE_OUTPUTS}
              >
                <p>Body</p>
              </NodeCardShell>
              <LoopPackageContainer
                node={loopNode}
                selected={false}
                runtime={makeRuntime(loopNode.id, 'Succeeded')}
              />
            </ReactFlowProvider>
          </I18nProvider>
        </ThemeProvider>,
      );

      const agentDot = screen.getByTestId('node-status-dot-glyph-agent');
      expect(agentDot.tagName.toLowerCase()).toBe('svg');
      expect(agentDot.getAttribute('data-part')).toBe('status-glyph');
      expect(agentDot.getAttribute('data-variant')).toBe(family);
      expect(agentDot.getAttribute('data-status')).toBe('running');

      const loopDot = screen.getByTestId('node-status-dot-glyph-loop');
      expect(loopDot.tagName.toLowerCase()).toBe('svg');
      expect(loopDot.getAttribute('data-part')).toBe('status-glyph');
      expect(loopDot.getAttribute('data-variant')).toBe(family);
      expect(loopDot.getAttribute('data-status')).toBe('done');
    }
  });
});
