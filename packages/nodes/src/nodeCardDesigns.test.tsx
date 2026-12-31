import type { ReactElement } from 'react';
import type {
  CompiledThemePack,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
  ThemePartVariant,
  ThemeStatusName,
} from '@prometheon/contracts';
import {
  I18nProvider,
  ThemeProvider,
  clearActiveThemePack,
  setActiveThemePack,
} from '@prometheon/ui';
import type { UiQuotaKind } from '@prometheon/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, describe, expect, it } from 'vitest';
import { NodeCardShell } from './NodeCardShell';
import type { ZoomDetailTier } from './NodeCardShell';
import {
  agentNodePlugin,
  inputNodePlugin,
  routerNodePlugin,
} from './index';
import {
  getBannerOuterBorderClass,
  getBannerStatusRuleClass,
} from './nodeCard/nodeCardParts';

afterEach(() => {
  cleanup();
  clearActiveThemePack();
});

const SAMPLE_INPUTS: readonly PortSpec[] = [
  { id: 'prompt', label: 'Prompt', data_type: 'Text', required: true, is_loop_feedback: false },
  { id: 'context', label: 'Context', data_type: 'Text', required: false, is_loop_feedback: false },
];

const SAMPLE_OUTPUTS: readonly PortSpec[] = [
  { id: 'out', label: 'Output', data_type: 'Text', required: false, is_loop_feedback: false },
  { id: 'notes', label: 'Notes', data_type: 'Text', required: false, is_loop_feedback: false },
];

function makeRuntime(
  nodeId: string,
  status: NodeRunStatus,
  quotaStatus: NodeRuntimeState['quotaStatus'] = 'Healthy',
  error: string | null = null,
): NodeRuntimeState {
  return {
    nodeId,
    status,
    iteration: 2,
    tokenUsage: { input_tokens: 900, output_tokens: 600 },
    quotaStatus,
    breakReason: null,
    outputs: {},
    logAsset: null,
    error,
  };
}

function makePackWithNodeCard(card: ThemePartVariant<'node-card'>): CompiledThemePack {
  return {
    id: `test-${card}`,
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'hash-test',
    stylesheet: '',
    runtime: { slots: { 'node.card': card } },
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

describe('NodeCardShell slot-driven designs (GRAPH-04 / ALTS-03)', () => {
  it('picks standard by default and switches to banner when theme slot node.card is banner', () => {
    const node = agentNodePlugin.createDefaultNode('slot-agent', { x: 0, y: 0 });
    const AgentCard = agentNodePlugin.CardComponent;

    renderInFlow(<AgentCard node={node} selected={false} runtime={makeRuntime(node.id, 'Running')} />);
    const standardCard = screen.getByTestId('node-card-slot-agent');
    expect(standardCard.getAttribute('data-part')).toBe('node-card');
    expect(standardCard.getAttribute('data-variant')).toBe('standard');
    expect(standardCard.querySelector('[data-part="node-header"]')?.getAttribute('data-variant')).toBe('standard');

    cleanup();
    setActiveThemePack(makePackWithNodeCard('banner'));
    renderInFlow(<AgentCard node={node} selected={false} runtime={makeRuntime(node.id, 'Running')} />);
    const bannerCard = screen.getByTestId('node-card-slot-agent');
    expect(bannerCard.getAttribute('data-part')).toBe('node-card');
    expect(bannerCard.getAttribute('data-variant')).toBe('banner');

    const header = bannerCard.querySelector('[data-part="node-header"]');
    expect(header?.getAttribute('data-variant')).toBe('banner');
    expect(header?.getAttribute('data-kind')).toBe('agent');
    expect(header?.getAttribute('data-status')).toBe('running');
    expect(header?.className).toContain('bg-muted');
    expect(header?.className).toContain('border-b-2');
    expect(header?.className).toContain('border-b-status-running');
    expect(header?.className).toContain('rounded-t-xl');
    expect(header?.className).toContain('min-h-[24px]');
    // The band owns the title's ink, so a theme's `color` on `node-header` reaches the title.
    expect(header?.className.split(' ')).toContain('text-foreground');
    expect(header?.querySelector('span[title]')?.className).not.toMatch(/(^|\s)text-[a-z-]*foreground(\s|$)/);
  });

  it('lets an explicit cardVariant prop override the theme slot', () => {
    setActiveThemePack(makePackWithNodeCard('banner'));
    const node = agentNodePlugin.createDefaultNode('override-agent', { x: 0, y: 0 });

    renderInFlow(
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title="Explicit Standard"
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass="border-border"
        icon={<span />}
        selected={false}
        cardVariant="standard"
        runtime={undefined}
        inputs={SAMPLE_INPUTS}
        outputs={SAMPLE_OUTPUTS}
      >
        <p>Body</p>
      </NodeCardShell>,
    );

    const card = screen.getByTestId('node-card-override-agent');
    expect(card.getAttribute('data-variant')).toBe('standard');
    expect(card.querySelector('[data-part="node-header"]')?.getAttribute('data-variant')).toBe('standard');
  });

  it('keeps the exact same box width, min-height, and port positions across all 3 zoom tiers', () => {
    const tiers: readonly ZoomDetailTier[] = ['far', 'middle', 'near'];

    for (const tier of tiers) {
      const { unmount: unmountStd } = renderInFlow(
        <NodeCardShell
          nodeId="geom-node"
          title="Geometry Check"
          kindLabel="Router"
          kindBadgeTone="accent"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          cardVariant="standard"
          widthClass="w-[216px]"
          minHeightClass="min-h-[78px]"
          zoomTier={tier}
          runtime={makeRuntime('geom-node', 'Succeeded')}
          inputs={SAMPLE_INPUTS}
          outputs={SAMPLE_OUTPUTS}
          headerRight={<span data-testid="hdr-right">2 out</span>}
          middleSlot={<span data-testid="mid-slot">field: verdict</span>}
          footerSlot={<span data-testid="ftr-slot">In / Feeds / Can talk</span>}
        >
          <p data-testid="body-slot">Body content</p>
        </NodeCardShell>,
      );

      const stdCard = screen.getByTestId('node-card-geom-node');
      const stdExpectedMinH = tier === 'far' ? 'min-h-[42px]' : 'min-h-[78px]';
      expect(stdCard.className).toContain('w-[216px]');
      expect(stdCard.className).toContain(stdExpectedMinH);
      const stdPortTops = [...stdCard.querySelectorAll('[data-testid^="port-row-"]')].map(
        (el) => [el.getAttribute('data-testid'), el instanceof HTMLElement ? el.style.top : ''],
      );
      unmountStd();

      const { unmount: unmountBan } = renderInFlow(
        <NodeCardShell
          nodeId="geom-node"
          title="Geometry Check"
          kindLabel="Router"
          kindBadgeTone="accent"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          cardVariant="banner"
          widthClass="w-[216px]"
          minHeightClass="min-h-[78px]"
          zoomTier={tier}
          runtime={makeRuntime('geom-node', 'Succeeded')}
          inputs={SAMPLE_INPUTS}
          outputs={SAMPLE_OUTPUTS}
          headerRight={<span data-testid="hdr-right">2 out</span>}
          middleSlot={<span data-testid="mid-slot">field: verdict</span>}
          footerSlot={<span data-testid="ftr-slot">In / Feeds / Can talk</span>}
        >
          <p data-testid="body-slot">Body content</p>
        </NodeCardShell>,
      );

      const banCard = screen.getByTestId('node-card-geom-node');
      expect(banCard.className).toContain('w-[216px]');
      expect(banCard.className).toContain(stdExpectedMinH);
      expect(banCard.className).not.toContain('overflow-hidden');
      const banPortTops = [...banCard.querySelectorAll('[data-testid^="port-row-"]')].map(
        (el) => [el.getAttribute('data-testid'), el instanceof HTMLElement ? el.style.top : ''],
      );
      expect(banPortTops).toEqual(stdPortTops);

      // Header band always shows title and status dot across all 3 tiers.
      expect(banCard.querySelector('[data-part="node-header"]')?.textContent).toContain('Geometry Check');
      expect(screen.getByTestId('node-status-dot-geom-node')).toBeTruthy();

      if (tier === 'far') {
        expect(screen.queryByTestId('hdr-right')).toBeNull();
        expect(screen.queryByTestId('mid-slot')).toBeNull();
        expect(screen.queryByTestId('body-slot')).toBeNull();
        expect(screen.queryByTestId('ftr-slot')).toBeNull();
      } else if (tier === 'middle') {
        expect(screen.getByTestId('hdr-right')).toBeTruthy();
        expect(screen.getByTestId('mid-slot')).toBeTruthy();
        expect(screen.queryByTestId('body-slot')).toBeNull();
        expect(screen.queryByTestId('ftr-slot')).toBeNull();
      } else {
        expect(screen.getByTestId('hdr-right')).toBeTruthy();
        expect(screen.getByTestId('body-slot')).toBeTruthy();
        expect(screen.getByTestId('ftr-slot')).toBeTruthy();
        expect(screen.getByTestId('node-telemetry-geom-node')).toBeTruthy();
        expect(banCard.querySelector('[data-part="node-footer"]')).toBeTruthy();
      }

      unmountBan();
    }
  });

  it('draws the 2px status rule and pulsing dot semantics on banner cards for every run status', () => {
    const quotaWarning: NodeRuntimeState['quotaStatus'] = { Warning: { message: 'Low quota' } };
    const quotaExhausted: NodeRuntimeState['quotaStatus'] = { Exhausted: { provider: 'claude' } };
    const cases: readonly (readonly [NodeRunStatus | undefined, NodeRuntimeState['quotaStatus'], UiQuotaKind | undefined, string, ThemeStatusName, boolean])[] = [
      [undefined, 'Healthy', undefined, 'border-b-border', 'idle', false],
      ['Pending', 'Healthy', undefined, 'border-b-border', 'idle', false],
      ['Running', 'Healthy', undefined, 'border-b-status-running', 'running', true],
      ['Running', quotaWarning, 'Warning', 'border-b-status-warning', 'running', false],
      ['Running', quotaExhausted, 'Exhausted', 'border-b-status-error', 'running', false],
      ['Succeeded', 'Healthy', undefined, 'border-b-status-success', 'done', false],
      ['RolledBack', 'Healthy', undefined, 'border-b-status-warning', 'blocked', false],
      ['Failed', 'Healthy', undefined, 'border-b-status-error', 'failed', false],
    ];

    for (const [runStatus, quota, quotaKind, expectedRule, expectedStatus, expectPulse] of cases) {
      expect(getBannerStatusRuleClass(runStatus, quotaKind)).toBe(expectedRule);

      cleanup();
      renderInFlow(
        <NodeCardShell
          nodeId="status-node"
          title="Status Test"
          kindLabel="Agent"
          kindBadgeTone="info"
          accentClass="border-border"
          icon={<span />}
          selected={false}
          cardVariant="banner"
          runtime={runStatus !== undefined ? makeRuntime('status-node', runStatus, quota, runStatus === 'Failed' ? 'boom' : null) : undefined}
          inputs={SAMPLE_INPUTS}
          outputs={SAMPLE_OUTPUTS}
        >
          <p>Body</p>
        </NodeCardShell>,
      );

      const card = screen.getByTestId('node-card-status-node');
      expect(card.className).not.toContain('border-l-[3px]');
      const header = card.querySelector('[data-part="node-header"]');
      expect(header?.className).toContain('border-b-2');
      expect(header?.className).toContain(expectedRule);
      expect(header?.getAttribute('data-status')).toBe(expectedStatus);

      const dot = screen.getByTestId('node-status-dot-status-node');
      if (expectPulse) {
        expect(dot.className).toContain('animate-pulse');
      } else {
        expect(dot.className).not.toContain('animate-pulse');
      }

      if (runStatus === 'Failed') {
        expect(screen.getByTestId('node-error-status-node').textContent).toBe('boom');
      }
    }

    expect(getBannerOuterBorderClass('Running', 'Healthy')).toBe('border-status-running/55');
    expect(getBannerOuterBorderClass('Failed', 'Exhausted')).toBe('border-status-error/65');
    expect(getBannerOuterBorderClass(undefined, undefined)).toBe('border-border hover:border-border-strong');
  });

  it('preserves AGENTS.md §6.3 content and test ids across Agent, Input, and Router plugins under banner', () => {
    setActiveThemePack(makePackWithNodeCard('banner'));

    const agentNode = agentNodePlugin.createDefaultNode('ag-ban', { x: 0, y: 0 });
    const AgentCard = agentNodePlugin.CardComponent;
    renderInFlow(
      <AgentCard
        node={agentNode}
        selected
        runtime={makeRuntime(agentNode.id, 'Running')}
        footerSlot={<span data-testid="can-talk-chip">Can talk</span>}
      />,
    );
    const agCard = screen.getByTestId('node-card-ag-ban');
    expect(agCard.getAttribute('data-variant')).toBe('banner');
    expect(agCard.className).toContain('border-primary');
    expect(agCard.textContent).toContain('1,500 tok');
    expect(screen.getByTestId('agent-node-output-kind')).toBeTruthy();
    expect(screen.getByTestId('can-talk-chip')).toBeTruthy();
    expect(screen.getByTestId('node-status-dot-ag-ban')).toBeTruthy();
    expect(screen.getByTestId('node-telemetry-ag-ban')).toBeTruthy();

    cleanup();
    const inputNode = inputNodePlugin.createDefaultNode('in-ban', { x: 0, y: 0 });
    const InputCard = inputNodePlugin.CardComponent;
    renderInFlow(<InputCard node={inputNode} selected={false} runtime={undefined} />);
    const inCard = screen.getByTestId('node-card-in-ban');
    expect(inCard.getAttribute('data-variant')).toBe('banner');
    expect(inCard.className).toContain('w-[204px]');
    expect(inCard.className).toContain('min-h-[76px]');
    expect(screen.getByTestId('input-node-media-badge')).toBeTruthy();
    expect(screen.getByTestId('input-preview-in-ban')).toBeTruthy();

    cleanup();
    const routerNode = routerNodePlugin.createDefaultNode('rt-ban', { x: 0, y: 0 });
    const RouterCard = routerNodePlugin.CardComponent;
    renderInFlow(<RouterCard node={routerNode} selected={false} runtime={undefined} />);
    const rtCard = screen.getByTestId('node-card-rt-ban');
    expect(rtCard.getAttribute('data-variant')).toBe('banner');
    expect(rtCard.className).toContain('w-[216px]');
    expect(rtCard.className).toContain('min-h-[78px]');
    expect(screen.getByTestId('router-branch-count-rt-ban')).toBeTruthy();
  });
});
