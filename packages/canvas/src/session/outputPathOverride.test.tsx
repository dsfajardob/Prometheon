import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  AssetWorkerConfig,
  FlowGraph,
  FlowTurnDef,
  LinkedFolder,
  Project,
  ProjectAgentOverridesResponse,
  SessionPreflightResponse,
  UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import { createSpec002ApiClient, createSpec003ApiClient, useFlowGraphStore, useOverridesStore, useProjectStore } from '@prometheon/domain';
import type { OverridesApiClient } from '@prometheon/domain';
import { StepInspectorDrawer } from '../flows/StepInspectorDrawer';
import { ProjectAgentsOverridesView } from '../workspace/ProjectAgentsOverridesView';
import { NewSessionModal } from './NewSessionModal';

const WORKER: AssetWorkerConfig = { ways: ['code'], output_path: 'assets/{way}' };
const STEP: FlowTurnDef = { id: 's0', order_index: 1, title: 'Art', description: '' };
const FLOW: FlowGraph = {
  id: 'flw_art', name: 'Art flow', description: '', edges: [],
  nodes: [{ id: 'n_art', label: 'Painter', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_art', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
  ui_meta: { is_template: false, turns: [STEP] },
};
const FOLDER: LinkedFolder = {
  id: 'fld_a', path: '/a', label: 'A', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '',
  is_git_repo: false, asset_rules: { asset_paths: ['art/**'] },
};
const PREFLIGHT: SessionPreflightResponse = {
  report: { can_launch: true, skipped_step_ids: [], checks: [] },
  defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
  inputs: [{ node_id: 'in_goal', label: 'Goal', media_kind: 'Text', value: { Text: 'goal' }, position: { x: 0, y: 0 } }],
};

function agentOf(worker: AssetWorkerConfig | null): AgentProfile {
  return {
    id: 'agt_art', project_id: 'prj_a', name: 'Painter', role: 'Art', avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'm', system_prompt: '', main_prompt: '',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
      ...(worker !== null ? { asset_worker: worker } : {}),
    },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function projectOf(folders: LinkedFolder[]): Project {
  return { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: folders, core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
}

/** A fake daemon: the bodies posted to create a session and to save a folder. */
function stubDaemon(): { readonly created: unknown[]; readonly folderPuts: unknown[] } {
  const created: unknown[] = [];
  const folderPuts: unknown[] = [];
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    const body: unknown = typeof init?.body === 'string' ? JSON.parse(init.body) : null;
    if (url.endsWith('/api/sessions/preflight')) return Promise.resolve(new Response(JSON.stringify(PREFLIGHT)));
    if (url.endsWith('/api/sessions') && init?.method === 'POST') {
      created.push(body);
      return Promise.resolve(new Response('{"detail":"stop"}', { status: 422 }));
    }
    if (url.endsWith('/api/folders/fld_a') && init?.method === 'PUT') {
      folderPuts.push(body);
      return Promise.resolve(new Response(JSON.stringify({ ...FOLDER, asset_rules: { asset_paths: ['art/**', 'assets/**'] } })));
    }
    return Promise.resolve(new Response('[]'));
  });
  return { created, folderPuts };
}

function overridesClient(sent: UpsertProjectAgentOverridesRequest[] = []): OverridesApiClient {
  let state: ProjectAgentOverridesResponse = { all_agents: null, agent_overrides: [], resolved_agents: [] };
  return {
    getProjectAgentOverrides: vi.fn(async () => state),
    upsertProjectAgentOverrides: vi.fn<OverridesApiClient['upsertProjectAgentOverrides']>(async (_pid, req) => {
      sent.push(req);
      for (const u of req.updates) {
        const before = state.agent_overrides.find((r) => r.agent_id === u.agent_id)?.override_patch ?? {};
        const patch = u.replace === true ? u.override_patch : { ...before, ...u.override_patch };
        state = { ...state, agent_overrides: [{ scope_key: 'agt_art', agent_id: 'agt_art', override_patch: patch, revision: 1, updated_at_utc_ms: 1 }] };
      }
      return state;
    }),
    getResolvedAgentSettings: vi.fn(),
    predictDisabledEffects: vi.fn(async () => []),
  };
}

function ConnectedDrawer(props: { readonly agent: AgentProfile }): ReactElement {
  const nodes = useFlowGraphStore((s) => s.nodes);
  return (
    <StepInspectorDrawer step={STEP} orderedSteps={[STEP]} nodes={nodes} edges={[]} rosterAgents={[props.agent]} overridesClient={overridesClient()}
      onClose={vi.fn()} onSelectStep={vi.fn()} onSelectNode={vi.fn()} onAddAgentToStep={vi.fn()} onDeleteStep={vi.fn()} />
  );
}

interface Place {
  readonly name: string;
  readonly id: string;
  readonly bound: string;
  /** Renders the place; the function it gives back reads what the place last sent. */
  readonly mount: (agent: AgentProfile, project: Project) => Promise<() => Promise<unknown>>;
  /** Where the layer's override sits in what was sent. */
  readonly within: (override: object) => object;
}

const PLACES: readonly Place[] = [
  {
    name: 'the flow node panel', id: 'step-inspector-output-path-n_art', bound: 'Flow node',
    mount: async (agent) => {
      useFlowGraphStore.getState().loadFlow(FLOW);
      render(<ConnectedDrawer agent={agent} />);
      return async () => {
        const node = useFlowGraphStore.getState().nodes.find((n) => n.id === 'n_art');
        return node !== undefined && 'Agent' in node.kind ? node.kind.Agent : undefined;
      };
    },
    within: (override) => ({ overrides: override }),
  },
  {
    name: "the project's agent settings", id: 'override-output-path-agt_art', bound: 'Project',
    mount: async (agent, project) => {
      useProjectStore.setState({ projects: [project] });
      const requests: UpsertProjectAgentOverridesRequest[] = [];
      render(<ProjectAgentsOverridesView projectId="prj_a" agents={[agent]} harnesses={[]} overridesClient={overridesClient(requests)} showLibraryPanel={false} />);
      await waitFor(() => { expect(useOverridesStore.getState().byProjectId['prj_a']).toBeDefined(); });
      return async () => {
        await waitFor(() => { expect(useOverridesStore.getState().loading).toBe(false); });
        return requests.at(-1);
      };
    },
    within: (override) => ({ updates: [{ agent_id: 'agt_art', override_patch: override }] }),
  },
  {
    name: 'the start dialog', id: 'new-session-node-output-path-n_art', bound: 'Session',
    mount: async (agent, project) => {
      render(
        <NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[agent]} flows={[FLOW]}
          spec002Client={createSpec002ApiClient('http://127.0.0.1:4999')} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')}
          onClose={vi.fn()} onCreated={vi.fn()} />,
      );
      fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Art' } });
      fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_art' } });
      await screen.findByTestId('new-session-input-in_goal');
      fireEvent.click(screen.getByTestId('new-session-change-toggle'));
      return async () => {
        const before = daemon.created.length;
        fireEvent.click(screen.getByTestId('new-session-submit'));
        await waitFor(() => { expect(daemon.created).toHaveLength(before + 1); });
        return daemon.created.at(-1);
      };
    },
    within: (override) => ({ node_overrides: [{ node_id: 'n_art', changes: override }] }),
  },
];

function field(id: string): HTMLInputElement {
  const el = screen.getByTestId(id);
  if (!(el instanceof HTMLInputElement)) throw new Error(`${id} is not an input`);
  return el;
}

let daemon: ReturnType<typeof stubDaemon> = { created: [], folderPuts: [] };

beforeEach(() => {
  daemon = stubDaemon();
  useOverridesStore.setState({ byProjectId: {}, loading: false, error: null, conflictMessage: null });
  useProjectStore.setState({ projects: [] });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('an asset worker output path replaced in three places (1440x900)', () => {
  it.each(PLACES)('$name shows the path and its layer, sends a new one as asset_output_path and goes back to the inherited one', async (place) => {
    const sent = await place.mount(agentOf(WORKER), projectOf([]));
    expect(field(place.id).value).toBe('assets/{way}');
    expect(screen.getByTestId(`${place.id}-layer`).textContent).toBe('Agent');
    expect(screen.queryByTestId(`${place.id}-reset`)).toBeNull();

    act(() => { field(place.id).focus(); });
    fireEvent.change(field(place.id), { target: { value: 'art/{card}' } });
    fireEvent.focusOut(field(place.id));
    await waitFor(() => { expect(screen.getByTestId(`${place.id}-layer`).textContent).toBe(place.bound); });
    expect(await sent()).toMatchObject(place.within({ asset_output_path: 'art/{card}' }));

    fireEvent.click(screen.getByTestId(`${place.id}-reset`));
    await waitFor(() => { expect(screen.getByTestId(`${place.id}-layer`).textContent).toBe('Agent'); });
    expect(field(place.id).value).toBe('assets/{way}');
    expect(JSON.stringify(await sent())).not.toContain('asset_output_path');
  });

  it.each(PLACES)('$name shows nothing new for an agent that is not an asset worker', async (place) => {
    await place.mount(agentOf(null), projectOf([FOLDER]));
    expect(screen.queryByTestId(`${place.id}-block`)).toBeNull();
    expect(screen.queryByText('Save files in')).toBeNull();
  });

  it.each(PLACES.slice(1))('$name warns when the path lies outside the folder asset paths and adds it there', async (place) => {
    await place.mount(agentOf(WORKER), projectOf([FOLDER]));
    fireEvent.click(screen.getByTestId(`${place.id}-add-asset-path`));
    await waitFor(() => { expect(daemon.folderPuts).toHaveLength(1); });
    expect(daemon.folderPuts[0]).toMatchObject({ id: 'fld_a', asset_rules: { asset_paths: ['art/**', 'assets/**'] } });
  });
});
