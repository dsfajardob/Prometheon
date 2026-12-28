import type { ReactElement } from 'react';
import { THEME_PART_VARIANTS } from '@prometheon/contracts';
import type {
  CompiledThemePack,
  PortSpec,
  ThemePartVariant,
  ThemeSlotValues,
} from '@prometheon/contracts';
import {
  I18nProvider,
  ThemeProvider,
  clearActiveThemePack,
  setActiveThemePack,
} from '@prometheon/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { Position, ReactFlowProvider } from '@xyflow/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

const updateNodeInternalsSpy = vi.fn<(nodeId: string) => void>();

vi.mock('@xyflow/react', async () => {
  const actual = await vi.importActual<typeof import('@xyflow/react')>('@xyflow/react');
  return {
    ...actual,
    useUpdateNodeInternals: () => updateNodeInternalsSpy,
  };
});
import { NodeCardShell, resolveRuntimePortShape } from '../NodeCardShell';
import { agentNodePlugin } from '../index';
import {
  PORT_HIT_BOX_STYLE,
  computeFootInputLeftPercent,
  computeFootOutputRightPercent,
  computeFootPortOffsetPercent,
  computePortTopPercent,
  resolvePortPlacement,
} from './ports';

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  updateNodeInternalsSpy.mockClear();
});

function makePorts(prefix: string, count: number): readonly PortSpec[] {
  return Array.from({ length: count }, (_, idx) => ({
    id: `${prefix}_${String(idx)}`,
    label: `${prefix} ${String(idx)}`,
    data_type: 'Text',
    required: idx === 0,
    is_loop_feedback: false,
  }));
}

function makePack(options: {
  readonly card?: ThemeSlotValues['node.card'];
  readonly ports?: ThemeSlotValues['node.ports'];
  readonly shape?: ThemePartVariant<'port'>;
}): CompiledThemePack {
  return {
    id: 'test-ports-pack',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'ports-hash',
    stylesheet: '',
    runtime: {
      slots: {
        ...(options.card !== undefined ? { 'node.card': options.card } : {}),
        ...(options.ports !== undefined ? { 'node.ports': options.ports } : {}),
      },
      ...(options.shape !== undefined ? { graph: { ports: { shape: options.shape } } } : {}),
    },
    assets: [],
  };
}

function renderInFlow(ui: ReactElement): ReturnType<typeof render> {
  return render(
    <ThemeProvider>
      <I18nProvider>
        <ReactFlowProvider>{ui}</ReactFlowProvider>
      </I18nProvider>
    </ThemeProvider>,
  );
}

describe('foot port math helpers (GRAPH-05)', () => {
  it('keeps side top percentages unchanged', () => {
    expect(computePortTopPercent(0, 1)).toBe(50);
    expect(computePortTopPercent(0, 2)).toBe(22);
    expect(computePortTopPercent(1, 2)).toBe(78);
    expect(computePortTopPercent(1, 3)).toBe(50);
  });

  it('places 1–6 inputs strictly on the bottom left and outputs strictly on the bottom right without overlap', () => {
    const minCardWidth = 204;
    const hitTargetPx = 14;

    for (let count = 1; count <= 6; count += 1) {
      const inputs = Array.from({ length: count }, (_, i) => computeFootInputLeftPercent(i, count));
      const outputsFromRight = Array.from({ length: count }, (_, i) =>
        computeFootOutputRightPercent(i, count),
      );
      const outputsFromLeft = outputsFromRight.map((r) => 100 - r);

      // Strictly increasing left-to-right on each half.
      for (let i = 1; i < count; i += 1) {
        const prevIn = inputs[i - 1] ?? 0;
        const currIn = inputs[i] ?? 0;
        const prevOut = outputsFromLeft[i - 1] ?? 0;
        const currOut = outputsFromLeft[i] ?? 0;
        expect(currIn).toBeGreaterThan(prevIn);
        expect(currOut).toBeGreaterThan(prevOut);
        // Adjacent handle centers must be at least 14px apart on the narrowest standard card (204px).
        expect(((currIn - prevIn) / 100) * minCardWidth).toBeGreaterThanOrEqual(hitTargetPx - 0.5);
        expect(((currOut - prevOut) / 100) * minCardWidth).toBeGreaterThanOrEqual(hitTargetPx - 0.5);
      }

      // Inputs stay on bottom-left (<= 44%), outputs stay on bottom-right (>= 56%), clear gap between groups.
      const lastIn = inputs[count - 1] ?? 0;
      const firstOut = outputsFromLeft[0] ?? 100;
      expect(inputs[0]).toBeGreaterThanOrEqual(10);
      expect(lastIn).toBeLessThanOrEqual(44);
      expect(firstOut).toBeGreaterThanOrEqual(56);
      expect(outputsFromLeft[count - 1]).toBeLessThanOrEqual(90);
      expect(((firstOut - lastIn) / 100) * minCardWidth).toBeGreaterThan(hitTargetPx);
      expect(computeFootPortOffsetPercent(0, 1)).toBe(12);
    }
  });

  it('resolves xyflow Position.Bottom for foot ports and Left/Right for side ports', () => {
    const sideIn = resolvePortPlacement('sides', 'input', 0, 1);
    expect(sideIn.position).toBe(Position.Left);
    expect(sideIn.style.top).toBe('50%');
    expect(sideIn.wrapperClassName).toContain('h-3.5 w-3.5');

    const sideOut = resolvePortPlacement('sides', 'output', 0, 1);
    expect(sideOut.position).toBe(Position.Right);
    expect(sideOut.style.top).toBe('50%');

    const footIn = resolvePortPlacement('foot', 'input', 0, 2);
    expect(footIn.position).toBe(Position.Bottom);
    expect(footIn.style.left).toBe('12%');
    expect(footIn.wrapperClassName).toContain('bottom-0');
    expect(footIn.wrapperClassName).toContain('h-3.5 w-3.5');

    const footOut = resolvePortPlacement('foot', 'output', 0, 2);
    expect(footOut.position).toBe(Position.Bottom);
    expect(footOut.style.right).toBe('22%');
    expect(footOut.wrapperClassName).toContain('bottom-0');
    expect(footOut.wrapperClassName).toContain('h-3.5 w-3.5');
  });
});

describe('NodeCardShell foot ports and port shapes (GRAPH-05)', () => {
  it.each(['standard', 'banner'] as const)(
    'places inputs bottom-left and outputs bottom-right in %s card design without changing node size',
    (cardVariant) => {
      setActiveThemePack(makePack({ card: cardVariant, ports: 'foot', shape: 'socket' }));
      const node = agentNodePlugin.createDefaultNode(`foot-${cardVariant}`, { x: 100, y: 200 });
      const inputs = makePorts('in', 2);
      const outputs = makePorts('out', 2);

      renderInFlow(
        <NodeCardShell
          node={node}
          nodeId={node.id}
          title="Desk Module"
          kindLabel="Agent"
          kindBadgeTone="info"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          runtime={undefined}
          inputs={inputs}
          outputs={outputs}
        >
          <p>Body</p>
        </NodeCardShell>,
      );

      const card = screen.getByTestId(`node-card-foot-${cardVariant}`);
      expect(card.getAttribute('data-variant')).toBe(cardVariant);
      expect(card.className).toContain('w-[212px]');
      expect(card.className).toContain('min-h-[82px]');

      const in0 = screen.getByTestId('port-row-in-in_0');
      const in1 = screen.getByTestId('port-row-in-in_1');
      const out0 = screen.getByTestId('port-row-out-out_0');
      const out1 = screen.getByTestId('port-row-out-out_1');

      expect(in0.getAttribute('data-port-place')).toBe('foot');
      expect(in0.style.left).toBe('12%');
      expect(in1.style.left).toBe('22%');
      expect(out0.getAttribute('data-port-place')).toBe('foot');
      expect(out0.style.right).toBe('22%');
      expect(out1.style.right).toBe('12%');

      for (const wrapper of [in0, in1, out0, out1]) {
        expect(wrapper.className).toContain('h-3.5');
        expect(wrapper.className).toContain('w-3.5');
        expect(wrapper.className).toContain('bottom-0');
        const handle = wrapper.querySelector('.prometheon-port-handle');
        expect(handle?.classList.contains('react-flow__handle-bottom')).toBe(true);
        expect(handle?.getAttribute('data-part')).toBe('port');
        expect(handle?.getAttribute('data-variant')).toBe('socket');
        expect(handle?.getAttribute('data-port-id')).toBeTruthy();
        expect(handle?.getAttribute('data-port-type')).toBe('Text');
        expect(handle?.getAttribute('data-port-node-id')).toBe(node.id);
        expect(handle instanceof HTMLElement ? handle.style.backgroundColor : '').toBe('transparent');
        expect(handle instanceof HTMLElement ? handle.style.borderWidth : '').toBe('0px');
      }
    },
  );

  it('wires all four port shapes (dot, square, ring, socket) from theme runtime and respects explicit override', () => {
    expect(resolveRuntimePortShape(undefined)).toBe('dot');
    expect(resolveRuntimePortShape({ shape: 'bad' })).toBe('dot');
    expect(PORT_HIT_BOX_STYLE).toEqual({ backgroundColor: 'transparent', borderWidth: 0 });

    const node = agentNodePlugin.createDefaultNode('shape-node', { x: 0, y: 0 });
    for (const shape of THEME_PART_VARIANTS.port) {
      cleanup();
      setActiveThemePack(makePack({ ports: 'foot', shape }));
      renderInFlow(
        <NodeCardShell
          node={node}
          nodeId={node.id}
          title="Shape check"
          kindLabel="Agent"
          kindBadgeTone="info"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          runtime={undefined}
          inputs={makePorts('in', 1)}
          outputs={makePorts('out', 1)}
        >
          <p>Body</p>
        </NodeCardShell>,
      );
      const handle = screen.getByTestId('port-row-in-in_0').querySelector('.prometheon-port-handle');
      expect(handle?.getAttribute('data-variant')).toBe(shape);
    }

    // Explicit prop overrides runtime shape & slot placement.
    cleanup();
    setActiveThemePack(makePack({ ports: 'foot', shape: 'socket' }));
    renderInFlow(
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title="Override check"
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass="border-border"
        icon={<span />}
        selected={false}
        portShape="ring"
        portsPlace="sides"
        runtime={undefined}
        inputs={makePorts('in', 1)}
        outputs={makePorts('out', 1)}
      >
        <p>Body</p>
      </NodeCardShell>,
    );
    const wrapper = screen.getByTestId('port-row-in-in_0');
    expect(wrapper.getAttribute('data-port-place')).toBe('sides');
    expect(wrapper.style.top).toBe('50%');
    const handle = wrapper.querySelector('.prometheon-port-handle');
    expect(handle?.classList.contains('react-flow__handle-left')).toBe(true);
    expect(handle?.getAttribute('data-variant')).toBe('ring');
  });

  it('switches cleanly between sides and foot live while keeping data-port-compatible feedback intact', () => {
    const node = agentNodePlugin.createDefaultNode('flip-node', { x: 0, y: 0 });
    const renderAt = (place: ThemeSlotValues['node.ports']): ReactElement => (
      <ThemeProvider>
        <I18nProvider>
          <ReactFlowProvider>
            <NodeCardShell
              node={node}
              nodeId={node.id}
              title="Flip check"
              kindLabel="Agent"
              kindBadgeTone="info"
              accentClass="border-border"
              icon={<span />}
              selected={false}
              portsPlace={place}
              runtime={undefined}
              inputs={makePorts('in', 1)}
              outputs={makePorts('out', 1)}
            >
              <p>Body</p>
            </NodeCardShell>
          </ReactFlowProvider>
        </I18nProvider>
      </ThemeProvider>
    );

    const { rerender } = render(renderAt('sides'));
    const inWrapper = screen.getByTestId('port-row-in-in_0');
    expect(inWrapper.getAttribute('data-port-place')).toBe('sides');
    const handleBefore = inWrapper.querySelector('.prometheon-port-handle');
    expect(handleBefore?.classList.contains('react-flow__handle-left')).toBe(true);

    // Simulate drag compatibility flag set by FlowCanvas.
    handleBefore?.setAttribute('data-port-compatible', 'valid');
    expect(updateNodeInternalsSpy).not.toHaveBeenCalled();
    rerender(renderAt('foot'));

    const handleAfter = screen.getByTestId('port-row-in-in_0').querySelector('.prometheon-port-handle');
    expect(screen.getByTestId('port-row-in-in_0').getAttribute('data-port-place')).toBe('foot');
    expect(handleAfter?.classList.contains('react-flow__handle-bottom')).toBe(true);
    expect(handleAfter?.getAttribute('data-port-compatible')).toBe('valid');
    expect(updateNodeInternalsSpy).toHaveBeenCalledWith(node.id);
    expect(updateNodeInternalsSpy).toHaveBeenCalledTimes(1);
  });
});
