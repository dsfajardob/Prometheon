import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { ReactFlowProvider, useStoreApi } from '@xyflow/react';
import { useLayoutEffect } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, FlowNode, HarnessOverview, NodeRuntimeState } from '@prometheon/contracts';
import { NodeHarnessesProvider } from './MultiAgentControl';
import { agentNodePlugin } from './agentNodePlugin';

// A flow editor agent node turns over like a session step card (UIFIX-FLIPED, decision 8), 1440x900.

afterEach(cleanup);

const AGENT: AgentProfile = {
  id: 'agt_analyst', project_id: null, name: 'Market Analyst', role: 'Analyst', avatar_cas_hash: null,
  runtime: {
    runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'opus', effort: 'high',
    system_prompt: '', main_prompt: 'Read the market.\nWrite the idea.\nThird line is left out.',
    tools: { read: true, edit: false, shell: true, web: false, library_item_ids: ['lib_a', 'lib_b'] },
  },
  output_contract: { kind: 'text', expected_files: ['idea.md'] },
  budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
  created_at_utc_ms: 0, updated_at_utc_ms: 0,
};

const SERVED: readonly HarnessOverview[] = [{
  descriptor: {
    harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
    capabilities: {}, commands: [], models: [], multi_agent: { prompt_line: 'Split it.' },
  },
  detection: { harness_id: 'ClaudeCode', installed: true, login: 'unknown' },
}];

function makeNode(over: Partial<FlowNode> = {}): FlowNode {
  const base = agentNodePlugin.createDefaultNode('agent-analyse', { x: 0, y: 0 });
  return {
    ...base,
    label: '',
    kind: { Agent: { agent_id: AGENT.id, overrides: { multi_agent: true, sub_agents: null }, output_globs: [], required_output: null } },
    ...over,
  };
}

const RUN: NodeRuntimeState = {
  nodeId: 'agent-analyse', status: 'Failed', iteration: 2,
  tokenUsage: { input_tokens: 1200, output_tokens: 300 },
  quotaStatus: 'Healthy', breakReason: null, outputs: {}, logAsset: null, error: 'The CLI stopped: exit 1',
};

function ZoomAt(props: { readonly zoom: number }): null {
  const store = useStoreApi();
  useLayoutEffect(() => { store.setState({ transform: [0, 0, props.zoom] }); }, [store, props.zoom]);
  return null;
}

function renderNode(node: FlowNode, options: { readonly runtime?: NodeRuntimeState; readonly zoom?: number; readonly onNodeClick?: () => void } = {}): ReturnType<typeof render> {
  const Card = agentNodePlugin.CardComponent;
  const tree = (n: FlowNode): ReactElement => (
    <ReactFlowProvider>
      {options.zoom !== undefined ? <ZoomAt zoom={options.zoom} /> : null}
      <NodeHarnessesProvider harnesses={SERVED}>
        {/* Stands for React Flow's node wrapper: a click that reaches it selects the node. */}
        <div data-testid="rf-node" onClick={options.onNodeClick}>
          <Card node={n} selected={false} runtime={options.runtime} rosterAgents={[AGENT]} />
        </div>
      </NodeHarnessesProvider>
    </ReactFlowProvider>
  );
  return render(tree(node));
}

const turnButton = (): HTMLElement => screen.getByTestId('node-flip-agent-analyse-turn');
const handles = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>('.prometheon-port-handle')];

describe('agent node turns over (1440x900)', () => {
  it('keeps the handles outside both faces and the node box unchanged on a turn', () => {
    expect(window.innerWidth).toBe(1440);
    const onNodeClick = vi.fn();
    renderNode(makeNode(), { onNodeClick });
    const root = screen.getByTestId('node-turn-root-agent-analyse');
    const before = { className: root.className, style: root.getAttribute('style'), ports: handles().map((h) => [h.dataset['portId'], h.parentElement?.getAttribute('style')]) };
    expect(handles().length).toBeGreaterThan(0);
    // The front surface is today's node card: its test id, theme part and least height.
    const front = screen.getByTestId('node-card-agent-analyse');
    expect(front.getAttribute('data-part')).toBe('node-card');
    expect(front.style.minHeight).toBe('82px');
    expect(turnButton().getAttribute('aria-label')).toBe('Turn Market Analyst over');

    fireEvent.click(turnButton());
    // Turning does not select the node.
    expect(onNodeClick).not.toHaveBeenCalled();
    expect(screen.getByTestId('node-flip-agent-analyse').getAttribute('data-turned')).toBe('true');
    const back = screen.getByTestId('node-card-back-agent-analyse');
    expect(back.getAttribute('data-part')).toBe('node-card');
    // The back fills the front's box: the root keeps its classes, style and ports.
    expect(screen.getByTestId('node-flip-agent-analyse-back').className).toContain('absolute inset-0');
    expect(root.className).toBe(before.className);
    expect(root.getAttribute('style')).toBe(before.style);
    expect(handles().map((h) => [h.dataset['portId'], h.parentElement?.getAttribute('style')])).toEqual(before.ports);
    for (const handle of handles()) {
      expect(screen.getByTestId('node-flip-agent-analyse-front').contains(handle)).toBe(false);
      expect(screen.getByTestId('node-flip-agent-analyse-back').contains(handle)).toBe(false);
      expect(handle.closest('[inert]')).toBeNull();
    }
    // The faces sit right under the flip card's root, where the reduced-motion rule stills them.
    expect(screen.getByTestId('node-flip-agent-analyse').classList.contains('prometheon-flip-card')).toBe(true);
    expect(screen.getByTestId('node-flip-agent-analyse-back').parentElement).toBe(screen.getByTestId('node-flip-agent-analyse'));
  });

  it('shows what matters about the node on its back, read-only', () => {
    renderNode(makeNode(), { runtime: RUN });
    fireEvent.click(turnButton());
    const text = (id: string): string => screen.getByTestId(`agent-node-back-${id}-agent-analyse`).textContent ?? '';
    expect(screen.getByTestId('agent-node-back-agent-analyse').getAttribute('aria-label')).toBe('About Market Analyst');
    expect(text('cli')).toBe('Claude Code · opus · high');
    expect(text('task')).toBe('Read the market. Write the idea.');
    expect(text('out')).toBe('Text · idea.md');
    expect(text('tools')).toBe('read, shell · 2 library items');
    expect(text('multi')).toBe('On');
    expect(text('sub')).toBe('As the CLI does');
    expect(text('run')).toBe('Failed · Round 2 · 1,500 tok');
    expect(text('error')).toBe('The CLI stopped: exit 1');
    expect(screen.getByTestId('agent-node-back-agent-analyse').querySelector('input, select, textarea')).toBeNull();
  });

  it('says sub-agents off, and Multi-agent off with them', () => {
    renderNode(makeNode({ kind: { Agent: { agent_id: AGENT.id, overrides: { multi_agent: true, sub_agents: false }, output_globs: [], required_output: null } } }));
    fireEvent.click(turnButton());
    expect(screen.getByTestId('agent-node-back-multi-agent-analyse').textContent).toBe('Off');
    expect(screen.getByTestId('agent-node-back-sub-agent-analyse').textContent).toBe('Off');
    expect(screen.queryByTestId('agent-node-back-run-agent-analyse')).toBeNull();
  });

  it('Edit turns back and lets the click reach the node, which opens its panel; a click elsewhere on the back does not', () => {
    const onNodeClick = vi.fn();
    renderNode(makeNode(), { onNodeClick });
    fireEvent.click(turnButton());
    fireEvent.click(screen.getByTestId('agent-node-back-task-agent-analyse'));
    expect(onNodeClick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('agent-node-back-edit-agent-analyse'));
    expect(onNodeClick).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('node-flip-agent-analyse').getAttribute('data-turned')).toBe('false');
  });

  it('Escape turns it back and hands focus to the turn button', () => {
    renderNode(makeNode());
    fireEvent.click(turnButton());
    const edit = screen.getByTestId('agent-node-back-edit-agent-analyse');
    edit.focus();
    fireEvent.keyDown(edit, { key: 'Escape' });
    expect(screen.getByTestId('node-flip-agent-analyse').getAttribute('data-turned')).toBe('false');
    expect(document.activeElement).toBe(turnButton());
  });

  it('does not turn at far zoom, where a back cannot be read', () => {
    renderNode(makeNode(), { zoom: 0.4 });
    expect(screen.queryByTestId('node-flip-agent-analyse-turn')).toBeNull();
    expect(screen.getByTestId('node-card-agent-analyse')).toBeTruthy();
  });
});
