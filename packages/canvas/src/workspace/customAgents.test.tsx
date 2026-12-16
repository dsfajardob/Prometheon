import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  CustomAgentCodeResponse,
  HarnessOverview,
  PrepareCustomAgentResponse,
} from '@prometheon/contracts';
import { createCustomAgentsApiClient, useAgentRosterStore } from '@prometheon/domain';
import type { AgentCardsApiClient, HarnessConfigApiClient, LibraryApiClient } from '@prometheon/domain';
import { AgentCard, AgentProfileForm, CustomAgentPanel } from '@prometheon/nodes';
import { AgentsTab } from './AgentsTab';

function makeCustomAgent(overrides?: Partial<AgentProfile>): AgentProfile {
  return {
    id: 'agt_custom_py_1',
    project_id: null,
    name: 'Research Crew Worker',
    role: 'Runs CrewAI research pipeline',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'custom_program',
      source_path: '/tmp/crew_worker.py',
      approved_hash: null,
      recognized_framework: 'CrewAI',
      enabled: false,
      declared_env_names: ['OPENAI_API_KEY', 'SERPER_API_KEY'],
      declared_timeout_secs: 180,
      model_hint: 'gpt-4o',
      declared_inputs: [{ name: 'topic', field_type: 'text', required: true }],
      declared_outputs: [{ name: 'report', field_type: 'text' }],
    },
    output_contract: { kind: 'any' },
    budgets: { timeout_secs: 180, max_turns: null, max_consults: null },
    ui_meta: {
      category: 'Dev',
      archived: false,
      brain_write: false,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: true,
      quota_windows: [],
    },
    created_at_utc_ms: 1_765_000_000_000,
    updated_at_utc_ms: 1_765_000_000_000,
    ...overrides,
  };
}

const MIN_HARNESSES: readonly HarnessOverview[] = [];

const requestUrl = (input: RequestInfo | URL): string =>
  typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;

describe('PROGRAM-05 Custom Python Agents UI & Client', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    useAgentRosterStore.setState({ agents: [], errorMessage: null, fieldErrors: {} });
  });

  it('imports a .py custom agent from AgentsTab via POST /api/agents/custom and shows framework + Review required / File missing badges on AgentCard', async () => {
    const importedUnapproved = makeCustomAgent();
    const fetchMock = vi.fn<typeof fetch>().mockImplementation(async (input) => {
      const url = requestUrl(input);
      if (url.endsWith('/api/agents/custom')) {
        return new Response(JSON.stringify(importedUnapproved), { status: 201, headers: { 'Content-Type': 'application/json' } });
      }
      return new Response(JSON.stringify({}), { status: 200, headers: { 'Content-Type': 'application/json' } });
    });
    const client = createCustomAgentsApiClient({ baseUrl: 'http://127.0.0.1:4321', fetchImpl: fetchMock });
    const agentCardsClient: AgentCardsApiClient = {
      listAgentCards: async () => [],
      getAgentCard: async () => {
        throw new Error('unused');
      },
    };
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: async () => [],
      refreshHarnesses: async () => [],
      seedDefaultAgents: async () => [],
      getAgentConfigFile: async () => {
        throw new Error('unused');
      },
      runHarnessCommand: async () => {
        throw new Error('unused');
      },
      listFlowGraphTemplates: async () => [],
    };
    const libraryClient: LibraryApiClient = {
      listSources: async () => [],
      listLocalMcpServers: async () => [],
      saveLocalMcpServers: async () => [],
      previewSource: async () => {
        throw new Error('unused');
      },
      installSource: async () => {
        throw new Error('unused');
      },
      updateSource: async () => {
        throw new Error('unused');
      },
      deleteSource: async () => undefined,
      listItems: async () => [],
      getItem: async () => {
        throw new Error('unused');
      },
      updatePluginSettings: async () => undefined,
    };

    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        harnesses={MIN_HARNESSES}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        customAgentsClient={client}
        agentCardsClient={agentCardsClient}
        harnessClient={harnessClient}
        libraryClient={libraryClient}
      />,
    );

    fireEvent.click(screen.getByTestId('agents-import-custom-py-btn'));
    expect(screen.getByTestId('agent-import-custom-py-modal')).toBeTruthy();

    fireEvent.change(screen.getByTestId('agents-import-custom-py-input'), {
      target: { value: '/tmp/crew_worker.py' },
    });
    fireEvent.click(screen.getByTestId('agents-import-custom-py-submit'));

    await waitFor(() => {
      expect(screen.getByTestId(`agent-card-${importedUnapproved.id}`)).toBeTruthy();
    });

    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:4321/api/agents/custom',
      expect.objectContaining({ method: 'POST' }),
    );
    expect(screen.getByTestId(`agent-custom-framework-badge-${importedUnapproved.id}`).textContent).toBe('CrewAI');
    expect(screen.getByTestId(`agent-custom-review-badge-${importedUnapproved.id}`).textContent).toBe('Review required');

    render(<AgentCard agent={importedUnapproved} customCodeStatus="missing" testId="missing-card" />);
    expect(screen.getByTestId(`agent-custom-file-missing-badge-${importedUnapproved.id}`).textContent).toBe('File missing');
  });

  it('renders CustomAgentPanel with source, BLAKE3 hash, boolean env presence (zero password inputs), hash-mismatch banner, hash-bound enable POST, prepare stderr, and helper download link', async () => {
    const agent = makeCustomAgent();
    const mismatchCode: CustomAgentCodeResponse = {
      agent_id: agent.id,
      source_path: '/tmp/crew_worker.py',
      source_code: 'AGENT = {"name": "Research Crew Worker"}\nprint("hello")',
      current_hash: 'blake3_deadbeef_1234',
      approved_hash: 'blake3_old_0000',
      hash_matches: false,
      env_present: { OPENAI_API_KEY: true, SERPER_API_KEY: false },
      recognized_framework: 'CrewAI',
    };
    const approvedAgent = makeCustomAgent({
      runtime: {
        ...agent.runtime,
        runtime_kind: 'custom_program',
        source_path: '/tmp/crew_worker.py',
        recognized_framework: 'CrewAI',
        approved_hash: 'blake3_deadbeef_1234',
        enabled: true,
      },
    });
    const prepareErr: PrepareCustomAgentResponse = {
      agent_id: agent.id,
      uv_version: 'uv 0.5.1',
      exit_code: 2,
      stdout: '',
      stderr: 'ModuleNotFoundError: No module named crewai',
      duration_ms: 42,
    };

    const fetchMock = vi.fn<typeof fetch>().mockImplementation(async (input) => {
      const url = requestUrl(input);
      if (url.endsWith(`/api/agents/${agent.id}/code`)) {
        return new Response(JSON.stringify(mismatchCode), { status: 200 });
      }
      if (url.endsWith(`/api/agents/${agent.id}/enable`)) {
        return new Response(JSON.stringify(approvedAgent), { status: 200 });
      }
      if (url.endsWith(`/api/agents/${agent.id}/prepare`)) {
        return new Response(JSON.stringify(prepareErr), { status: 200 });
      }
      return new Response('{}', { status: 404 });
    });

    const client = createCustomAgentsApiClient({ baseUrl: 'http://127.0.0.1:4321', fetchImpl: fetchMock });

    const { container } = render(
      <CustomAgentPanel
        agent={agent}
        framework="CrewAI"
        helperDownloadUrl={client.getFactoryAgentHelperUrl()}
        onLoadCode={(id) => client.getCustomAgentCode(id)}
        onEnable={(id, req) => client.enableCustomAgent(id, req)}
        onPrepare={(id) => client.prepareCustomAgent(id)}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('custom-agent-source-code').textContent).toContain('AGENT =');
    });

    // HC2: zero password/secret inputs anywhere
    expect(container.querySelectorAll('input[type="password"]')).toHaveLength(0);

    expect(screen.getByTestId('custom-agent-current-hash').textContent).toBe('blake3_deadbeef_1234');
    expect(screen.getByTestId('custom-agent-hash-mismatch-banner')).toBeTruthy();
    expect(screen.getByTestId('custom-agent-env-OPENAI_API_KEY').textContent).toContain('Present in host env');
    expect(screen.getByTestId('custom-agent-env-SERPER_API_KEY').textContent).toContain('Not set in host env');

    const helperLink = screen.getByTestId('custom-agent-download-helper-link');
    expect(helperLink.getAttribute('href')).toBe('http://127.0.0.1:4321/api/agents/custom/helper/factory_agent.py');
    expect(helperLink.getAttribute('download')).toBe('factory_agent.py');

    // Hash-bound enable flow
    const enableBtn = screen.getByTestId('custom-agent-enable-btn');
    expect(enableBtn instanceof HTMLButtonElement && enableBtn.disabled).toBe(true);
    fireEvent.click(screen.getByTestId('custom-agent-enable-checkbox'));
    expect(enableBtn instanceof HTMLButtonElement && enableBtn.disabled).toBe(false);
    fireEvent.click(enableBtn);

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        `http://127.0.0.1:4321/api/agents/${agent.id}/enable`,
        expect.objectContaining({
          method: 'POST',
          body: JSON.stringify({ approved_hash: 'blake3_deadbeef_1234', enabled: true }),
        }),
      );
    });

    // Prepare error stderr rendering
    fireEvent.click(screen.getByTestId('custom-agent-prepare-btn'));
    await waitFor(() => {
      expect(screen.getByTestId('custom-agent-prepare-output').textContent).toContain(
        'ModuleNotFoundError: No module named crewai',
      );
    });
  });

  it('renders CustomAgentPanel and disabled CLI hint inside AgentProfileForm for custom_program agents', async () => {
    const agent = makeCustomAgent();
    render(
      <AgentProfileForm
        initialAgent={agent}
        harnesses={MIN_HARNESSES}
        existingAgents={[agent]}
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
        onLoadCustomCode={async () => ({
          agent_id: agent.id,
          source_path: '/tmp/crew_worker.py',
          source_code: 'AGENT = {}',
          current_hash: 'abc123',
          approved_hash: null,
          hash_matches: false,
        })}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('custom-agent-panel')).toBeTruthy();
    });
    expect(screen.getByTestId('custom-agent-cli-managed-hint').textContent).toContain(
      'Managed by Python AGENT declaration',
    );
    const sysPrompt = document.getElementById('agent-system-prompt');
    expect(sysPrompt instanceof HTMLTextAreaElement && sysPrompt.disabled).toBe(true);
  });
});
