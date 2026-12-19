import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AgentProfile, AgentUiMetadata, FlowGraph, PluginListEntry, PluginState, SessionTemplateDocument } from '@prometheon/contracts';
import { createHarnessConfigApiClient, createSpec003ApiClient, useFlowGraphStore, usePluginsStore } from '@prometheon/domain';
import { FlowGraphPaletteSidebar } from '../flows/FlowGraphPaletteSidebar';
import { FlowTemplateGallery } from '../flows/FlowTemplateGallery';
import { parseFlowPaletteDropPayload } from '../flows/paletteHelpers';
import { getOfflineBundledAgents, getOfflineBundledFlowTemplates, getOfflineBundledSessionTemplates } from '../offlineDefinitions';
import { NewSessionModal } from '../session/NewSessionModal';

const REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
function plugin(id: string, name: string, state: PluginState, flows: string[] = []): PluginListEntry {
  return {
    manifest: { schema_version: 2, plugin_id: id, name, version: '1.0.0', description: '', capabilities: [], env_names: [], settings_schema: [], contributes: { flows } },
    state, compatibility: { status: 'compatible' }, trust_review: REVIEW, review_hash: 'h', env: [],
  };
}

function bundled<T>(items: readonly T[]): T {
  const first = items[0];
  if (first === undefined) throw new Error('the definitions bundle is empty');
  return first;
}
const baseAgent = bundled(getOfflineBundledAgents(undefined));
const baseUi: AgentUiMetadata = baseAgent.ui_meta ?? { category: 'None', archived: false, brain_write: false, stop_on_repeat: false, fallback_models: [], fallback_when_judging: false, quota_windows: [] };
const fromPlugin = (id: string, pluginId: string): AgentProfile => ({ ...baseAgent, id, name: `Agent ${id}`, ui_meta: { ...baseUi, category: 'None', source_plugin_id: pluginId } });

describe('plugin-contributed agents and templates (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [plugin('plg_kit', 'Kit Plugin', 'on', ['flows/flw_kit.json'])] });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

  it('groups contributed agents under their plugin, and a dragged entry becomes an ordinary Agent node', () => {
    const own: AgentProfile = { ...baseAgent, ui_meta: { ...baseUi, source_plugin_id: null } };
    const { rerender } = render(<FlowGraphPaletteSidebar rosterAgents={[own]} onAddNodeKind={vi.fn()} onAddAgent={vi.fn()} />);
    expect(screen.queryByTestId(/^palette-plugin-group-/u)).toBeNull();

    const kitAgent = fromPlugin('agt_kit', 'plg_kit');
    rerender(<FlowGraphPaletteSidebar rosterAgents={[own, kitAgent, fromPlugin('agt_gone', 'plg_unlisted')]} onAddNodeKind={vi.fn()} onAddAgent={vi.fn()} />);
    const group = screen.getByTestId('palette-plugin-group-plg_kit');
    expect(group.textContent).toContain('Kit Plugin');
    expect(screen.getByTestId('palette-plugin-group-plg_unlisted').textContent).toContain('plg_unlisted');

    let dragged = '';
    fireEvent.dragStart(within(group).getByTestId('palette-drag-agent-agt_kit'), { dataTransfer: { setData: (_t: string, v: string): void => { dragged = v; }, effectAllowed: '' } });
    const payload = parseFlowPaletteDropPayload(dragged);
    expect(payload).toEqual({ type: 'agent', agentId: 'agt_kit' });
    useFlowGraphStore.getState().addAgentProfileNode(kitAgent, { x: 0, y: 0 }, null);
    const node = useFlowGraphStore.getState().nodes.at(-1);
    expect(node !== undefined && 'Agent' in node.kind ? node.kind.Agent.agent_id : null).toBe('agt_kit');
  });

  it('marks a template the client reads with source_plugin_id "From <plugin>", offering Duplicate but not Delete', async () => {
    const base: FlowGraph = bundled(getOfflineBundledFlowTemplates(undefined));
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response(JSON.stringify([{ ...base, id: 'flw_kit', source_plugin_id: 'plg_kit' }]))));
    const templates = await createHarnessConfigApiClient('http://127.0.0.1:4999').listFlowGraphTemplates();
    expect(templates[0]?.source_plugin_id).toBe('plg_kit');
    render(<FlowTemplateGallery templates={templates} onUseTemplate={vi.fn()} onDuplicateTemplate={vi.fn()} onDeleteTemplate={vi.fn()} />);
    expect(screen.getByTestId('flow-template-source-flw_kit').textContent).toBe(' · From Kit Plugin');
    fireEvent.click(screen.getByTestId('flow-template-menu-flw_kit'));
    expect(screen.getByTestId('duplicate-flow-template-flw_kit')).toBeTruthy();
    expect(screen.queryByTestId('delete-flow-template-flw_kit')).toBeNull();
  });

  it('a user file with the id a plugin contributes shows no mark and keeps Delete', () => {
    const base: FlowGraph = bundled(getOfflineBundledFlowTemplates(undefined));
    render(<FlowTemplateGallery templates={[{ ...base, id: 'flw_kit' }]} onUseTemplate={vi.fn()} onDuplicateTemplate={vi.fn()} onDeleteTemplate={vi.fn()} />);
    expect(screen.queryByTestId('flow-template-source-flw_kit')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-template-menu-flw_kit'));
    expect(screen.getByTestId('delete-flow-template-flw_kit')).toBeTruthy();
  });

  it('marks a contributed session template in New session by source_plugin_id, the name falling back to the plugin id; a turned-off plugin\'s is hidden', async () => {
    usePluginsStore.setState({ installed: [plugin('plg_kit', 'Kit Plugin', 'on'), plugin('plg_off', 'Off Plugin', 'off')] });
    const base: SessionTemplateDocument = bundled(getOfflineBundledSessionTemplates(undefined));
    const doc = (id: string, pluginId: string): SessionTemplateDocument =>
      ({ ...base, template_id: id, file_path: `x/${id}.json`, source_plugin_id: pluginId, config: { ...base.config, template_id: id, name: id, sort_index: 0 } });
    const docs = [doc('tpl_kit', 'plg_kit'), doc('tpl_other', 'plg_unlisted'), doc('tpl_off', 'plg_off')];
    vi.stubGlobal('fetch', (url: string): Promise<Response> => Promise.resolve(new Response(url.endsWith('/api/session-templates') ? JSON.stringify(docs) : '[]')));
    render(<NewSessionModal isOpen projects={[]} agents={[]} flows={[]} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />);
    await waitFor(() => { expect(screen.getByTestId('new-session-template-source').textContent).toBe('From Kit Plugin'); });
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'tpl_other' } });
    expect(screen.getByTestId('new-session-template-source').textContent).toBe('From plg_unlisted');
    const offered = [...screen.getByTestId<HTMLSelectElement>('new-session-template-select').options].map((o) => o.value);
    expect(offered).toEqual(['tpl_kit', 'tpl_other', 'custom']);
  });

  it('marks a contributed flow template picked in New session, and a user flow shows no mark', () => {
    const base: FlowGraph = bundled(getOfflineBundledFlowTemplates(undefined));
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response('[]')));
    const flows = [{ ...base, id: 'flw_kit', name: 'Kit flow', source_plugin_id: 'plg_kit' }, { ...base, id: 'flw_mine', name: 'My flow' }];
    render(<NewSessionModal isOpen projects={[]} agents={[]} flows={flows} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_kit' } });
    expect(screen.getByTestId('new-session-flow-source').textContent).toBe('From Kit Plugin');
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_mine' } });
    expect(screen.queryByTestId('new-session-flow-source')).toBeNull();
  });

  it('hides the agents and templates of a plugin the list shows as turned off', () => {
    usePluginsStore.setState({ installed: [plugin('plg_kit', 'Kit Plugin', 'off', ['flows/flw_kit.json'])] });
    render(<FlowGraphPaletteSidebar rosterAgents={[fromPlugin('agt_kit', 'plg_kit')]} onAddNodeKind={vi.fn()} onAddAgent={vi.fn()} />);
    expect(screen.queryByTestId('palette-plugin-group-plg_kit')).toBeNull();
    cleanup();
    const base: FlowGraph = bundled(getOfflineBundledFlowTemplates(undefined));
    render(<FlowTemplateGallery templates={[{ ...base, id: 'flw_kit', source_plugin_id: 'plg_kit' }]} onUseTemplate={vi.fn()} />);
    expect(screen.queryByTestId('flow-template-source-flw_kit')).toBeNull();
    expect(screen.queryByTestId(/flw_kit$/u)).toBeNull();
  });
});
