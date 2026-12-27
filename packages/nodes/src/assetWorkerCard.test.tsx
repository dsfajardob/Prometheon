import type { AgentProfile, AssetWay, FlowNode } from '@prometheon/contracts';
import { cleanup, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { setLocale } from '@prometheon/ui';
import { afterEach, describe, expect, it } from 'vitest';
import { AgentCard, agentNodePlugin } from './index';

afterEach(() => {
  cleanup();
});

const PLAIN_CARD_CLASS =
  'flex text-card-foreground flex-col gap-3.5 rounded-lg border border-border bg-card p-4 shadow-card transition-[border-color,box-shadow] hover:border-border-strong hover:shadow-raised';

function makeAgent(id: string, ways: readonly AssetWay[] | null): AgentProfile {
  return {
    id,
    project_id: null,
    name: 'Icon Maker',
    role: 'Draws icons',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: null,
      system_prompt: 'Draw.',
      main_prompt: '{{prompt}}',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
      ...(ways !== null ? { asset_worker: { ways: [...ways], output_path: 'assets' } } : {}),
    },
    output_contract: ways !== null ? { kind: 'asset', accepted_mimes: [] } : { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
    created_at_utc_ms: 0,
    updated_at_utc_ms: 0,
  };
}

function badgeTexts(testId: string): string[] {
  return Array.from(screen.getByTestId(testId).children, (child) => child.textContent ?? '');
}

describe('an asset worker looks like one (1440x900 desktop baseline)', () => {
  it('gives the card of an asset worker its own frame and one badge per way; a plain CLI agent card is unchanged', () => {
    const cases: readonly { name: string; ways: readonly AssetWay[] | null; badges: readonly string[] | null }[] = [
      { name: 'plain CLI agent', ways: null, badges: null },
      { name: 'two ways, given out of order', ways: ['by_hand', 'template'], badges: ['Template', 'By hand'] },
      { name: 'every way', ways: ['template', 'code', 'picture', 'tool', 'by_hand'], badges: ['Template', 'Code', 'Picture', 'Library tool', 'By hand'] },
    ];
    for (const c of cases) {
      const agent = makeAgent('agt_card', c.ways);
      const { unmount } = render(<AgentCard agent={agent} />);
      const article = screen.getByTestId('agent-card-agt_card');
      if (c.badges === null) {
        expect(article.className, c.name).toBe(PLAIN_CARD_CLASS);
        expect(article.hasAttribute('data-agent-kind'), c.name).toBe(false);
        expect(screen.queryByTestId('agent-asset-ways-agt_card'), c.name).toBeNull();
      } else {
        expect(article.getAttribute('data-agent-kind'), c.name).toBe('asset_worker');
        expect(article.className, c.name).toContain('border-status-warning/40');
        expect(article.className, c.name).not.toContain('border-border');
        expect(badgeTexts('agent-asset-ways-agt_card'), c.name).toEqual(c.badges);
        if (c.badges.includes('Picture')) {
          expect(screen.getByTestId('agent-asset-ways-agt_card-picture').getAttribute('title'), c.name).toBe("Its CLI's picture maker");
        }
        expect(screen.getByTestId('agent-output-badge-agt_card').textContent, c.name).toBe('Asset');
      }
      unmount();
    }
  });

  it('reads in Spanish', () => {
    setLocale('es');
    try {
      render(<AgentCard agent={makeAgent('agt_card', ['template', 'picture'])} onEdit={(): void => undefined} />);
      const cases: readonly (readonly [string, string])[] = [
        [badgeTexts('agent-asset-ways-agt_card').join(' | '), 'Plantilla | Imagen'],
        [screen.getByTestId('agent-asset-ways-agt_card-picture').getAttribute('title') ?? '', 'El generador de imágenes de su CLI'],
        [screen.getByTestId('agent-edit-agt_card').textContent ?? '', 'Editar'],
      ];
      for (const [said, expected] of cases) expect(said).toBe(expected);
    } finally {
      setLocale(null);
    }
  });

  it('shows the same badges on the flow node, with its step and the output type Asset', () => {
    const CardComponent = agentNodePlugin.CardComponent;
    const base = agentNodePlugin.createDefaultNode('agent_art', { x: 0, y: 0 });
    const node: FlowNode = {
      ...base,
      label: 'Icons',
      kind: { Agent: { agent_id: 'agt_art', overrides: null, output_globs: [] } },
      ui_meta: { ...base.ui_meta, turn_id: 'art' },
    };
    const cases: readonly { name: string; agent: AgentProfile; badges: readonly string[] | null }[] = [
      { name: 'asset worker', agent: makeAgent('agt_art', ['template', 'picture']), badges: ['Template', 'Picture'] },
      { name: 'plain CLI agent', agent: makeAgent('agt_art', null), badges: null },
    ];
    for (const c of cases) {
      const { unmount } = render(
        <ReactFlowProvider>
          <CardComponent node={node} selected={false} runtime={undefined} rosterAgents={[c.agent]} />
        </ReactFlowProvider>,
      );
      const outputKind = screen.getAllByTestId('agent-node-output-kind').map((el) => el.textContent);
      expect(screen.getByTestId('agent-node-turn-badge').textContent, c.name).toBe('Step: art');
      expect(screen.getByTestId('node-status-dot-agent_art'), c.name).toBeTruthy();
      if (c.badges === null) {
        expect(screen.queryByTestId('agent-node-asset-frame-agent_art'), c.name).toBeNull();
        expect(screen.queryByTestId('agent-node-asset-ways-agent_art'), c.name).toBeNull();
        expect(outputKind, c.name).toEqual(['Output: Text']);
      } else {
        const frame = screen.getByTestId('agent-node-asset-frame-agent_art');
        expect(frame.getAttribute('data-agent-kind'), c.name).toBe('asset_worker');
        expect(frame.contains(screen.getByTestId('node-card-agent_art')), c.name).toBe(true);
        expect(badgeTexts('agent-node-asset-ways-agent_art'), c.name).toEqual(c.badges);
        expect(outputKind, c.name).toEqual(['Output: Asset']);
        expect(screen.getByTestId('node-card-agent_art').textContent, c.name).toContain('→ Asset');
      }
      unmount();
    }
  });
});
