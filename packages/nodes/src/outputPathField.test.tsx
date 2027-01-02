import { useState } from 'react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import type { AgentProfile, BrowseDirectoryResponse, CreateAgentProfileRequest, FlowNode, HarnessOverview, UpdateAgentProfileRequest } from '@prometheon/contracts';
import { AgentProfileForm } from './AgentProfileForm';
import { OutputPathField, agentNodePlugin } from './index';

type Payload = CreateAgentProfileRequest | UpdateAgentProfileRequest;

const HARNESSES: readonly HarnessOverview[] = [{
  descriptor: {
    harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
    capabilities: { asset_generation: false }, commands: [], models: [{ id: 'model-a', label: 'Model A', efforts: [] }],
  },
  detection: { harness_id: 'ClaudeCode', installed: true, version: '1.0.0', resolved_path: '/usr/local/bin/claude', login: 'unknown' },
}];

function browse(path?: string): Promise<BrowseDirectoryResponse> {
  return Promise.resolve({ current_path: path ?? '/work/proj', parent_path: '/work', is_writable_on_disk: true, git_branch: null, shortcuts: [], entries: [] });
}

function Controlled(props: { readonly initial: string; readonly assetPaths?: readonly string[] }): ReactElement {
  const [value, setValue] = useState<string>(props.initial);
  return <OutputPathField id="path" label="Save files in" value={value} assetPaths={props.assetPaths} onAddAssetPath={vi.fn()} onChange={setValue} />;
}

function pathValue(testId: string): string {
  const input = screen.getByTestId(testId);
  return input instanceof HTMLInputElement ? input.value : '';
}

afterEach(() => { cleanup(); });

describe('the output path field (1440x900 desktop baseline)', () => {
  it('inserts the four names from their chips and shows an example of the path', () => {
    render(<Controlled initial="assets" />);
    expect(screen.queryByTestId('path-preview')).toBeNull();
    for (const name of ['way', 'card', 'round', 'agent']) fireEvent.click(screen.getByTestId(`path-name-${name}`));
    expect(pathValue('path')).toBe('assets/{way}/{card}/{round}/{agent}');
    expect(screen.getByTestId('path-preview').textContent).toBe('For example assets/template/title-screen/2/asset-worker');
    expect(screen.queryByTestId('path-error')).toBeNull();
  });

  it.each([
    { path: '{way}/art', sentence: 'The output path must start with a folder name, not with a name in braces.' },
    { path: 'assets/{size}', sentence: 'The output path uses a name this app does not know: {size}. Use {way}, {card}, {round} or {agent}.' },
    { path: 'assets/{way', sentence: "The output path has a '{' or '}' that does not close." },
    { path: '../art', sentence: 'Choose a folder inside the project.' },
    { path: 'art/ui-{card}', sentence: null },
  ])('says what the path check says under the field: $path', ({ path, sentence }) => {
    render(<Controlled initial={path} assetPaths={['art/**']} />);
    expect(screen.queryByTestId('path-error')?.textContent ?? null).toBe(sentence);
    expect(screen.getByTestId('path').getAttribute('aria-invalid')).toBe(String(sentence !== null));
    expect(screen.queryByTestId('path-preview') !== null).toBe(sentence === null);
  });

  it('uses only the design tokens: no raw colour, no gray utility, no transition-all', () => {
    render(<Controlled initial="media/{card}" assetPaths={['art/**']} />);
    const classes = [...screen.getByTestId('output-path-field').querySelectorAll('*')].map((el) => el.getAttribute('class') ?? '').join(' ');
    expect(screen.getByTestId('path-outside')).toBeDefined();
    expect(classes).not.toMatch(/#[0-9a-f]{3,8}\b|transition-all|\b(?:bg|text|border)-(?:zinc|slate|gray|neutral|black|white)\b|dark:/i);
  });
});

describe('the asset worker form uses the field', () => {
  it.each([
    { rules: undefined, outside: false },
    { rules: { asset_paths: ['art/**'] }, outside: true },
  ])('a new worker starts with assets; outside the asset paths it warns, offers to add them and still saves ($outside)', ({ rules, outside }) => {
    const onSubmit = vi.fn<(p: Payload) => void>();
    const onAddAssetPath = vi.fn<(pattern: string) => void>();
    render(
      <AgentProfileForm
        harnesses={HARNESSES} existingAgents={[]} onSubmit={onSubmit} onCancel={vi.fn<() => void>()}
        assetFolderHost={{ projectRoot: '/work/proj', onBrowse: browse, assetRules: rules, onAddAssetPath }}
      />,
    );
    fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: 'Banner maker' } });
    fireEvent.change(screen.getByLabelText(/^Role description/), { target: { value: 'Makes banners' } });
    fireEvent.click(screen.getByTestId('agent-kind-asset-worker'));
    fireEvent.click(screen.getByTestId('asset-way-template'));
    expect(pathValue('asset-output-path')).toBe('assets');
    expect(screen.queryByTestId('asset-output-path-outside')?.textContent ?? null).toBe(outside ? "This path is outside the folder's asset paths.Add to asset paths" : null);
    if (outside) {
      fireEvent.click(screen.getByTestId('asset-output-path-add-asset-path'));
      expect(onAddAssetPath).toHaveBeenCalledWith('assets/**');
    }
    const submit = screen.getByTestId('agent-form-submit');
    expect(submit instanceof HTMLButtonElement && submit.disabled).toBe(false);
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({ runtime: { asset_worker: { output_path: 'assets' } } });
  });
});

describe('the node of an asset worker', () => {
  function makeAgent(worker: boolean): AgentProfile {
    return {
      id: 'agt_art', project_id: null, name: 'Icons', role: 'Draws icons', avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'model-a', effort: null, system_prompt: '', main_prompt: '{{brief}}',
        tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
        ...(worker ? { asset_worker: { ways: ['template' as const], output_path: 'assets/{way}' } } : {}),
      },
      output_contract: worker ? { kind: 'asset', accepted_mimes: [] } : { kind: 'text', expected_files: [] },
      budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
      created_at_utc_ms: 0, updated_at_utc_ms: 0,
    };
  }

  it.each([
    { name: 'its own path', worker: true, override: null, line: 'assets/{way}' },
    { name: 'the node replaces it', worker: true, override: 'art/{card}', line: 'art/{card}' },
    { name: 'a plain CLI agent', worker: false, override: 'art/{card}', line: null },
  ])('shows the output path in one quiet line: $name', ({ worker, override, line }) => {
    const base = agentNodePlugin.createDefaultNode('agent_art', { x: 0, y: 0 });
    const node: FlowNode = { ...base, kind: { Agent: { agent_id: 'agt_art', overrides: override !== null ? { asset_output_path: override } : null, output_globs: [] } } };
    const CardComponent = agentNodePlugin.CardComponent;
    render(<ReactFlowProvider><CardComponent node={node} selected={false} runtime={undefined} rosterAgents={[makeAgent(worker)]} /></ReactFlowProvider>);
    const shown = screen.queryByTestId('agent-node-output-path-agent_art');
    expect(shown?.textContent ?? null).toBe(line);
    if (shown !== null) expect(shown.className).toContain('text-muted-foreground');
  });
});
