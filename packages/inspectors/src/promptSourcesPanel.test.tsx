import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  ComposedPromptBundle,
  ComposedPromptPart,
  FlowNode,
  NodeKind,
  PromptPartOrigin,
} from '@prometheon/contracts';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';
import { PromptSourcesPanel, isComposedPromptPart } from './PromptSourcesPanel';

afterEach(() => {
  cleanup();
});

const ORIGIN_CASES: readonly { readonly origin: PromptPartOrigin; readonly label: string }[] = [
  { origin: 'AgentSystem', label: 'Agent system' },
  { origin: 'ProjectInstruction', label: 'Project instruction' },
  { origin: 'ProjectFolders', label: 'Project folders' },
  { origin: 'SkillsAndRules', label: 'Skills & rules' },
  { origin: 'LibrarySkills', label: 'Library skills' },
  { origin: 'PinnedContext', label: 'Pinned context' },
  { origin: 'PluginContext', label: 'Plugin context' },
  { origin: 'PluginSkill', label: 'Plugin skill' },
  { origin: 'MainTemplate', label: 'Main template' },
  { origin: 'HandoffBrief', label: 'Handoff brief' },
  { origin: 'CardContext', label: 'Card context' },
  { origin: 'PeerQuestion', label: 'Peer question' },
  { origin: 'RuntimeFooter', label: 'Runtime footer' },
  { origin: 'ArtDirection', label: 'Art direction' },
];

function makeAgentNode(): FlowNode {
  const kind: NodeKind = { Agent: { agent_id: 'agt_writer', output_globs: [] } };
  const ports = createDefaultPortsForKind(kind);
  return { id: 'node_writer', label: 'Writer', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

describe('PromptSourcesPanel', () => {
  it('renders every PromptPartOrigin with its source badge and content', () => {
    const parts: ComposedPromptPart[] = ORIGIN_CASES.map((c) => ({
      origin: c.origin,
      source: `src-${c.origin}`,
      content: `body of ${c.origin}`,
    }));
    render(<PromptSourcesPanel bundle={{ system_parts: parts, main_parts: [] }} />);
    ORIGIN_CASES.forEach((c, index) => {
      const group = screen.getByTestId(`prompt-sources-system-${String(index)}`);
      expect(screen.getByTestId(`prompt-sources-system-${String(index)}-origin`).textContent).toBe(c.label);
      expect(screen.getByTestId(`prompt-sources-system-${String(index)}-source`).textContent).toBe(`src-${c.origin}`);
      expect(group.textContent).toContain(`body of ${c.origin}`);
      expect(isComposedPromptPart(parts[index])).toBe(true);
    });
    const html = screen.getByTestId('inspector-prompt-sources-panel').innerHTML;
    expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(html).not.toMatch(/\b(?:bg|text|border)-(?:zinc|slate|gray|neutral|black|white)-|\bdark:|transition-all/);
  });

  it('groups system and main segments by source label inside NodeInspectorDrawer', () => {
    const bundle: ComposedPromptBundle = {
      system_parts: [
        { origin: 'AgentSystem', source: 'Writer', content: 'Write clearly.' },
        { origin: 'SkillsAndRules', source: 'style', content: 'Short sentences.' },
        { origin: 'SkillsAndRules', source: 'style', content: 'No jargon.' },
      ],
      main_parts: [
        { origin: 'MainTemplate', source: null, content: 'Draft the release notes.' },
        { origin: 'HandoffBrief', source: 'Planner', content: 'Scope: three fixes.' },
      ],
    };
    render(
      <NodeInspectorDrawer
        node={makeAgentNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
        promptBundle={bundle}
      />,
    );
    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    const system = screen.getByTestId('prompt-sources-system');
    expect(system.querySelectorAll('[data-testid$="-origin"]')).toHaveLength(2);
    const styleGroup = screen.getByTestId('prompt-sources-system-1');
    expect(styleGroup.textContent).toContain('Short sentences.');
    expect(styleGroup.textContent).toContain('No jargon.');
    expect(screen.getByTestId('prompt-sources-main-0-origin').textContent).toBe('Main template');
    expect(screen.queryByTestId('prompt-sources-main-0-source')).toBeNull();
    expect(screen.getByTestId('prompt-sources-main-1-source').textContent).toBe('Planner');
  });
});
