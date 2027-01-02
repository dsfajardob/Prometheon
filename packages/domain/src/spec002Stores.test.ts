import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AgentProfile,
  ApiErrorEnvelope,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  FlowTemplateId,
  HarnessCapabilities,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectSettings,
  ProjectSpecDetail,
  ProjectSpecSummary,
  RagStrategyInfo,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';

const TEST_SINGLE_FLOW_ID: FlowTemplateId = 'flw_single_agent';
const TEST_TEAM_FLOW_ID: FlowTemplateId = 'tpl_software_factory';
import {
  selectAgentsForScope,
  selectHarnessById,
  selectInstalledHarnesses,
  selectIsHarnessInstalled,
  useAgentRosterStore,
} from './agentRosterStore';
import { createHarnessConfigApiClient } from './harnessApiClient';
import type { HarnessConfigApiClient } from './harnessApiClient';
import { selectActiveProjectRecord, useProjectStore } from './projectStore';
import {
  createSpec002ApiClient,
  DEFAULT_RAG_STRATEGIES,
  Spec002ApiError,
} from './spec002ApiClient';
import type { Spec002ApiClient } from './spec002ApiClient';

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: 'prj_01JALPHA000000000000000001',
    name: 'Alpha Repo',
    description: 'Primary app workspace',
    root_path: '/tmp/alpha',
    asset_output_subdir: 'outputs',
    linked_folders: [
      {
        id: 'fld_01J001',
        path: '/tmp/alpha',
        label: 'Root',
        is_primary_output: true,
        access: 'ReadWrite',
        is_writable_on_disk: true,
        git_branch: 'main',
        description: 'Primary repository root',
      },
    ],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
    ...overrides,
  };
}

function makeSpecDetail(
  overrides: Partial<ProjectSpecSummary> = {},
  versionNumber: number = 1,
): ProjectSpecDetail {
  const spec: ProjectSpecSummary = {
    id: 'spc_01JSPEC0000000000000000001',
    project_id: 'prj_01JALPHA000000000000000001',
    title: 'Initial Product Spec',
    status: 'Draft',
    current_version: versionNumber,
    updated_at_utc_ms: 1_700_000_100_000,
    ...overrides,
  };
  return {
    spec,
    versions: [
      {
        id: `spv_01JVER000000000000000000${String(versionNumber)}`,
        spec_id: spec.id,
        version: versionNumber,
        markdown_body: `# ${spec.title}\n\nVersion ${String(versionNumber)}`,
        author_label: 'user',
        created_at_utc_ms: 1_700_000_100_000,
      },
    ],
  };
}

function makeSingleAgentFlowView(
  projectId: string,
  assignedAgentId: string | null = null,
): ProjectFlowView {
  return {
    template: {
      id: TEST_SINGLE_FLOW_ID,
      name: 'Single Agent Flow',
      summary: 'Single worker flow',
      role_slots: [
        {
          slot_key: 'worker',
          label: 'Worker Agent',
          description: 'Runs tasks',
          required_output: null,
          required: true,
        },
      ],
    },
    binding: {
      project_id: projectId,
      flow_template_id: TEST_SINGLE_FLOW_ID,
      slot_assignments:
        assignedAgentId !== null ? { worker: assignedAgentId } : {},
      updated_at_utc_ms: 1_700_000_000_000,
    },
    ready_to_run: assignedAgentId !== null,
    slot_readiness: [
      {
        slot_key: 'worker',
        agent_id: assignedAgentId,
        valid: assignedAgentId !== null,
        issues: [],
      },
    ],
  };
}

const EMPTY_CAPS: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

function makeHarnesses(): HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: EMPTY_CAPS,
        commands: [],
        models: [
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['Low', 'Medium', 'High'],
          },
        ],
      },
      detection: {
        harness_id: 'ClaudeCode',
        installed: true,
        version: '1.5.0',
        resolved_path: '/usr/local/bin/claude',
        login: 'unknown',
      },
    },
    {
      descriptor: {
        harness_id: 'Codex',
        harness_class: 'CodexHarness',
        display_name: 'Codex',
        binary_name: 'codex',
        capabilities: EMPTY_CAPS,
        commands: [],
        models: [
          {
            id: 'gpt-5.4',
            label: 'GPT-5.4',
            efforts: ['Low', 'Medium', 'High', 'Max'],
          },
        ],
      },
      detection: {
        harness_id: 'Codex',
        installed: false,
        version: null,
        resolved_path: null,
        login: 'unknown',
      },
    },
  ];
}

function makeAgent(overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id: 'agt_01JAGENT000000000000000001',
    project_id: null,
    name: 'Architect',
    role: 'System Architect',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Design crisp APIs.',
      main_prompt: 'Implement {{brief}}',
      tools: {
        read: true,
        edit: true,
        shell: false,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'code',
      check_command: 'cargo test',
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 8,
      max_consults: 1,
    },
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
    ...overrides,
  };
}

function createMockClient(
  overrides: Partial<Spec002ApiClient> = {},
): Spec002ApiClient {
  const unimplemented = (name: string): never => {
    throw new Error(`Unexpected call to unmocked method: ${name}`);
  };
  return {
    listProjects: () => Promise.resolve(unimplemented('listProjects')),
    createProject: () => Promise.resolve(unimplemented('createProject')),
    getProject: () => Promise.resolve(unimplemented('getProject')),
    updateProject: () => Promise.resolve(unimplemented('updateProject')),
    deleteProject: () => Promise.resolve(unimplemented('deleteProject')),
    listProjectRagStrategies: () =>
      Promise.resolve(DEFAULT_RAG_STRATEGIES.map((item) => ({ ...item }))),
    listProjectSpecs: () => Promise.resolve(unimplemented('listProjectSpecs')),
    createProjectSpec: () =>
      Promise.resolve(unimplemented('createProjectSpec')),
    getSpec: () => Promise.resolve(unimplemented('getSpec')),
    updateSpec: () => Promise.resolve(unimplemented('updateSpec')),
    copySpecToProject: () =>
      Promise.resolve(unimplemented('copySpecToProject')),
    listFlowTemplates: () =>
      Promise.resolve(unimplemented('listFlowTemplates')),
    listProjectFlows: () => Promise.resolve(unimplemented('listProjectFlows')),
    updateProjectFlowBinding: () =>
      Promise.resolve(unimplemented('updateProjectFlowBinding')),
    runSingleAgentFlow: () =>
      Promise.resolve(unimplemented('runSingleAgentFlow')),
    listAgents: () => Promise.resolve(unimplemented('listAgents')),
    createAgent: () => Promise.resolve(unimplemented('createAgent')),
    getAgent: () => Promise.resolve(unimplemented('getAgent')),
    updateAgent: () => Promise.resolve(unimplemented('updateAgent')),
    deleteAgent: () => Promise.resolve(unimplemented('deleteAgent')),
    ...overrides,
  };
}

describe('Spec002ApiClient', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('calls SPEC-002 endpoints with expected query strings and parses ApiErrorEnvelope', async () => {
    const seenRequests: Array<{ url: string; method: string }> = [];
    const conflictEnvelope: ApiErrorEnvelope = {
      status: 409,
      detail: 'Agent name already exists',
      fields: [
        {
          field: 'name',
          code: 'duplicate_name',
          message: 'An agent named "Architect" already exists.',
        },
      ],
    };

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        seenRequests.push({ url, method });

        if (url.endsWith('/api/harnesses') && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(makeHarnesses()), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith('/api/harnesses/refresh') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(makeHarnesses()), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith('/api/agents') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(conflictEnvelope), {
              status: 409,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith('/api/agents/agt_1') && method === 'DELETE') {
          return Promise.resolve(new Response(null, { status: 204 }));
        }
        return Promise.resolve(new Response('not found', { status: 404 }));
      },
    );

    const client = createSpec002ApiClient('http://127.0.0.1:4321/');
    const harnessClient = createHarnessConfigApiClient('http://127.0.0.1:4321/');
    const cachedHarnesses = await harnessClient.listHarnesses();
    expect(cachedHarnesses).toHaveLength(2);
    const harnesses = await harnessClient.refreshHarnesses();
    expect(harnesses).toHaveLength(2);
    expect(harnesses[0]?.descriptor.harness_id).toBe('ClaudeCode');

    let caught: unknown = null;
    try {
      const sample = makeAgent();
      await client.createAgent({
        project_id: null,
        name: sample.name,
        role: sample.role,
        avatar_cas_hash: null,
        runtime: sample.runtime,
        output_contract: sample.output_contract,
        budgets: sample.budgets,
      });
    } catch (err: unknown) {
      caught = err;
    }

    expect(caught).toBeInstanceOf(Spec002ApiError);
    if (caught instanceof Spec002ApiError) {
      expect(caught.status).toBe(409);
      expect(caught.detail).toBe('Agent name already exists');
      expect(caught.fields).toEqual(conflictEnvelope.fields);
    }

    await client.deleteAgent('agt_1');
    expect(seenRequests).toEqual([
      { url: 'http://127.0.0.1:4321/api/harnesses', method: 'GET' },
      { url: 'http://127.0.0.1:4321/api/harnesses/refresh', method: 'POST' },
      { url: 'http://127.0.0.1:4321/api/agents', method: 'POST' },
      { url: 'http://127.0.0.1:4321/api/agents/agt_1', method: 'DELETE' },
    ]);
  });

  it('parses daemon {code, message, validation_errors} error bodies without falling back to raw JSON', async () => {
    const responses: readonly { readonly status: number; readonly body: string }[] = [
      {
        status: 403,
        body: JSON.stringify({
          code: 'ORIGIN_FORBIDDEN',
          message: 'Origin is not allowed for this local daemon',
          validation_errors: [],
        }),
      },
      {
        status: 422,
        body: JSON.stringify({
          code: 'VALIDATION_FAILED',
          message: 'Flow validation failed with 1 error(s)',
          validation_errors: [
            { UnknownAgent: { node_id: 'agent-1', agent_id: 'agt_missing' } },
          ],
        }),
      },
    ];
    let callIndex = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn<typeof fetch>(async () => {
        const next = responses[callIndex];
        callIndex += 1;
        return new Response(next?.body ?? '{}', {
          status: next?.status ?? 500,
          headers: { 'content-type': 'application/json' },
        });
      }),
    );

    const client = createSpec002ApiClient('http://127.0.0.1:4321');
    let firstErr: unknown = null;
    try {
      await client.listProjects();
    } catch (err: unknown) {
      firstErr = err;
    }
    expect(firstErr).toBeInstanceOf(Spec002ApiError);
    if (firstErr instanceof Spec002ApiError) {
      expect(firstErr.status).toBe(403);
      expect(firstErr.detail).toBe('Origin is not allowed for this local daemon');
      expect(firstErr.detail).not.toContain('ORIGIN_FORBIDDEN');
      expect(firstErr.fields).toEqual([]);
    }

    let secondErr: unknown = null;
    try {
      await client.listProjects();
    } catch (err: unknown) {
      secondErr = err;
    }
    expect(secondErr).toBeInstanceOf(Spec002ApiError);
    if (secondErr instanceof Spec002ApiError) {
      expect(secondErr.status).toBe(422);
      expect(secondErr.detail).toBe('Flow validation failed with 1 error(s)');
      expect(secondErr.fields).toHaveLength(1);
      expect(secondErr.fields[0]?.field).toBe('UnknownAgent');
      expect(secondErr.fields[0]?.code).toBe('VALIDATION_FAILED');
    }
  });

  it('exercises project, spec, base-flow, run, and agent REST routes with runtime validation', async () => {
    const project = makeProject();
    const specDetail = makeSpecDetail({}, 1);
    const flowView = makeSingleAgentFlowView(project.id, 'agt_1');
    const copyResp: CopySpecToProjectResponse = {
      written_path: '/tmp/alpha/docs/product-spec.md',
      version: 1,
      bytes_written: 64,
    };
    const dataAgent = makeAgent({
      id: 'agt_data',
      project_id: project.id,
      output_contract: { kind: 'data', json_schema: { type: 'object' } },
    });
    const verdictAgent = makeAgent({
      id: 'agt_verdict',
      output_contract: { kind: 'verdict' },
    });
    const assetAgent = makeAgent({
      id: 'agt_asset',
      output_contract: { kind: 'asset', accepted_mimes: ['image/png'] },
    });
    const customProgramAgent = makeAgent({
      id: 'agt_custom',
      runtime: {
        runtime_kind: 'custom_program',
        source_path: 'agents/custom.py',
        approved_hash: 'blake3-hash',
        recognized_framework: 'pydantic-ai',
        enabled: true,
      },
      output_contract: { kind: 'text', expected_files: ['docs/out.md'] },
    });

    const jsonResponse = (body: unknown): Promise<Response> =>
      Promise.resolve(
        new Response(JSON.stringify(body), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';

        if (url.endsWith('/api/projects') && method === 'POST') {
          return jsonResponse(project);
        }
        if (url.endsWith(`/api/projects/${project.id}`) && method === 'PATCH') {
          return jsonResponse(project);
        }
        if (url.endsWith(`/api/projects/${project.id}`) && method === 'DELETE') {
          return Promise.resolve(new Response(null, { status: 204 }));
        }
        if (
          url.endsWith(`/api/projects/${project.id}/specs?include_archived=true`) &&
          method === 'GET'
        ) {
          return jsonResponse([specDetail.spec]);
        }
        if (
          url.endsWith(`/api/projects/${project.id}/specs`) &&
          method === 'POST'
        ) {
          return jsonResponse(specDetail);
        }
        if (
          url.endsWith(`/api/specs/${specDetail.spec.id}/copy-to-project`) &&
          method === 'POST'
        ) {
          return jsonResponse(copyResp);
        }
        if (url.endsWith('/api/flow-templates') && method === 'GET') {
          return jsonResponse([flowView.template]);
        }
        if (
          url.endsWith(
            `/api/projects/${project.id}/flows/${TEST_SINGLE_FLOW_ID}`,
          ) &&
          method === 'PUT'
        ) {
          return jsonResponse(flowView);
        }
        if (
          url.endsWith(
            `/api/projects/${project.id}/flows/${TEST_SINGLE_FLOW_ID}/runs`,
          ) &&
          method === 'POST'
        ) {
          return jsonResponse({
            run_id: 'run_01J1',
            flow_id: TEST_SINGLE_FLOW_ID,
            status: 'Queued',
          });
        }
        if (
          url.endsWith(`/api/agents?project_id=${project.id}`) &&
          method === 'GET'
        ) {
          return jsonResponse([
            dataAgent,
            verdictAgent,
            assetAgent,
            customProgramAgent,
          ]);
        }
        if (url.endsWith('/api/agents/agt_data') && method === 'GET') {
          return jsonResponse(dataAgent);
        }
        if (url.endsWith('/api/agents/agt_data') && method === 'PUT') {
          return jsonResponse(dataAgent);
        }
        return Promise.resolve(
          new Response(`Unexpected request: ${method} ${url}`, { status: 404 }),
        );
      },
    );

    const client = createSpec002ApiClient('http://127.0.0.1:4321');
    expect(
      (
        await client.createProject({
          name: project.name,
          description: project.description,
          root_path: project.root_path,
        })
      ).id,
    ).toBe(project.id);
    expect(
      (await client.updateProject(project.id, { name: 'Alpha v2' })).id,
    ).toBe(project.id);
    expect(await client.listProjectSpecs(project.id, true)).toHaveLength(1);
    expect(
      (
        await client.createProjectSpec(project.id, {
          title: 'Initial Product Spec',
          markdown_body: '# Spec',
        })
      ).spec.id,
    ).toBe(specDetail.spec.id);
    expect(await client.copySpecToProject(specDetail.spec.id)).toEqual(copyResp);
    expect(await client.listFlowTemplates()).toHaveLength(1);
    expect(
      (
        await client.updateProjectFlowBinding(
          project.id,
          TEST_SINGLE_FLOW_ID,
          { slot_assignments: { worker: 'agt_1' } },
        )
      ).ready_to_run,
    ).toBe(true);
    expect(
      await client.runSingleAgentFlow(
        project.id,
        {
          brief: 'Build feature',
          spec_id: specDetail.spec.id,
        },
        TEST_SINGLE_FLOW_ID,
      ),
    ).toEqual({
      run_id: 'run_01J1',
      flow_id: TEST_SINGLE_FLOW_ID,
      status: 'Queued',
    });
    expect(await client.listAgents(project.id)).toHaveLength(4);
    expect((await client.getAgent('agt_data')).output_contract.kind).toBe(
      'data',
    );
    expect(
      (
        await client.updateAgent('agt_data', {
          name: dataAgent.name,
          role: dataAgent.role,
          avatar_cas_hash: null,
          runtime: dataAgent.runtime,
          output_contract: dataAgent.output_contract,
          budgets: dataAgent.budgets,
        })
      ).id,
    ).toBe('agt_data');
    await client.deleteProject(project.id);
  });

  it('parses and serializes ProjectSettings on Project and UpdateProjectRequest and handles listProjectRagStrategies with 404/offline fallback', async () => {
    const fullSettings: ProjectSettings = {
      rag_strategy: 'bm25',
      git_name: 'Prometheon Bot',
      git_email: 'bot@example.com',
      yolo_defaults: false,
      delivery_policy: 'AfterFinalTurn',
      commit_author_mode: 'UseGitConfig',
      card_commits: true,
      tidy_up: true,
      clean_code_patterns: ['*.tmp', 'dist/'],
      note_limit: 50,
      documents_folder: 'docs',
      env_names: ['CARGO_HOME'],
      disabled_node_ids: ['node_1'],
    };
    const projectWithSettings = makeProject({ settings: fullSettings });
    let capturedPatchBody: unknown = null;
    const customStrategies: RagStrategyInfo[] = [
      {
        id: 'bm25',
        label: 'BM25',
        description: 'Custom BM25 index',
        available: true,
        unavailable_reason: null,
      },
    ];

    let ragMode: 'ok' | '404' | 'offline' | '500' = 'ok';

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';

        if (url.endsWith(`/api/projects/${projectWithSettings.id}`) && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(projectWithSettings), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith(`/api/projects/${projectWithSettings.id}`) && method === 'PATCH') {
          capturedPatchBody = JSON.parse(
            typeof init?.body === 'string' ? init.body : '{}',
          );
          return Promise.resolve(
            new Response(JSON.stringify(projectWithSettings), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        if (url.endsWith(`/api/projects/${projectWithSettings.id}/rag-strategies`) && method === 'GET') {
          if (ragMode === 'offline') {
            return Promise.reject(new TypeError('Failed to fetch'));
          }
          if (ragMode === '404') {
            return Promise.resolve(new Response('Not Found', { status: 404 }));
          }
          if (ragMode === '500') {
            return Promise.resolve(new Response('Server Error', { status: 500 }));
          }
          return Promise.resolve(
            new Response(JSON.stringify(customStrategies), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        return Promise.resolve(new Response('Unexpected', { status: 404 }));
      },
    );

    const client = createSpec002ApiClient('http://127.0.0.1:4321');
    const fetched = await client.getProject(projectWithSettings.id);
    expect(fetched.settings).toEqual(fullSettings);

    const updated = await client.updateProject(projectWithSettings.id, {
      settings: fullSettings,
    });
    expect(updated.settings).toEqual(fullSettings);
    expect(capturedPatchBody).toEqual({ settings: fullSettings });

    expect(await client.listProjectRagStrategies(projectWithSettings.id)).toEqual(
      customStrategies,
    );

    ragMode = '404';
    expect(await client.listProjectRagStrategies(projectWithSettings.id)).toEqual(
      DEFAULT_RAG_STRATEGIES,
    );

    ragMode = 'offline';
    expect(await client.listProjectRagStrategies(projectWithSettings.id)).toEqual(
      DEFAULT_RAG_STRATEGIES,
    );

    ragMode = '500';
    await expect(
      client.listProjectRagStrategies(projectWithSettings.id),
    ).rejects.toBeInstanceOf(Spec002ApiError);
  });
});

describe('useProjectStore', () => {
  beforeEach(() => {
    useProjectStore.getState().reset();
  });

  it('loads projects, selects a workspace, manages specs and flow bindings, and deletes cleanly', async () => {
    const project = makeProject();
    const specV1 = makeSpecDetail({}, 1);
    const specV2 = makeSpecDetail({ current_version: 2, status: 'InProgress' }, 2);
    const archivedSpec = makeSpecDetail(
      { id: 'spc_01JARCHIVED', title: 'Old Spec', status: 'Archived' },
      1,
    );
    const flowBefore = makeSingleAgentFlowView(project.id, null);
    const flowAfter = makeSingleAgentFlowView(project.id, 'agt_worker_1');
    const copyResult: CopySpecToProjectResponse = {
      written_path: '/tmp/alpha/docs/product-spec.md',
      version: 2,
      bytes_written: 128,
    };

    const client = createMockClient({
      listProjects: vi.fn(() => Promise.resolve([project])),
      getProject: vi.fn(() => Promise.resolve(project)),
      listProjectSpecs: vi.fn((_projectId, includeArchived) =>
        Promise.resolve(
          includeArchived === true
            ? [specV1.spec, archivedSpec.spec]
            : [specV1.spec],
        ),
      ),
      listProjectFlows: vi.fn(() => Promise.resolve([flowBefore])),
      createProjectSpec: vi.fn(() => Promise.resolve(specV1)),
      getSpec: vi.fn(() => Promise.resolve(specV1)),
      updateSpec: vi.fn(() => Promise.resolve(specV2)),
      copySpecToProject: vi.fn(() => Promise.resolve(copyResult)),
      updateProjectFlowBinding: vi.fn(() => Promise.resolve(flowAfter)),
      updateProject: vi.fn((_id, req) =>
        Promise.resolve({
          ...project,
          core_instruction: req.core_instruction ?? project.core_instruction,
        }),
      ),
      deleteProject: vi.fn(() => Promise.resolve()),
    });

    await useProjectStore.getState().loadProjects(client);
    expect(useProjectStore.getState().projects).toHaveLength(1);
    expect(selectActiveProjectRecord(useProjectStore.getState())).toBeNull();

    await useProjectStore.getState().selectProject(client, project.id);
    expect(selectActiveProjectRecord(useProjectStore.getState())?.id).toBe(
      project.id,
    );
    expect(useProjectStore.getState().specs).toHaveLength(1);
    expect(useProjectStore.getState().projectFlows).toEqual([flowBefore]);

    useProjectStore.getState().setActiveTab('specs');
    expect(useProjectStore.getState().activeTab).toBe('specs');

    await useProjectStore.getState().setIncludeArchivedSpecs(client, true);
    expect(useProjectStore.getState().includeArchivedSpecs).toBe(true);
    expect(useProjectStore.getState().specs).toHaveLength(2);

    const selectedSpec = await useProjectStore
      .getState()
      .selectSpec(client, specV1.spec.id);
    expect(selectedSpec?.spec.current_version).toBe(1);

    const updatedSpec = await useProjectStore
      .getState()
      .updateSpec(client, specV1.spec.id, {
        status: 'InProgress',
        markdown_body: '# Updated',
      });
    expect(updatedSpec?.spec.current_version).toBe(2);
    expect(useProjectStore.getState().activeSpecDetail?.spec.current_version).toBe(
      2,
    );

    const copied = await useProjectStore
      .getState()
      .copySpecToProject(client, specV1.spec.id, 2);
    expect(copied).toEqual(copyResult);

    const updatedFlow = await useProjectStore
      .getState()
      .updateFlowBinding(client, project.id, TEST_SINGLE_FLOW_ID, {
        worker: 'agt_worker_1',
      });
    expect(updatedFlow?.ready_to_run).toBe(true);
    expect(useProjectStore.getState().projectFlows[0]?.ready_to_run).toBe(true);

    const updatedProject = await useProjectStore
      .getState()
      .updateProject(client, project.id, {
        core_instruction: 'Always run tests.',
      });
    expect(updatedProject?.core_instruction).toBe('Always run tests.');

    const deleted = await useProjectStore
      .getState()
      .deleteProject(client, project.id);
    expect(deleted).toBe(true);
    expect(useProjectStore.getState().projects).toEqual([]);
    expect(useProjectStore.getState().activeProjectId).toBeNull();
  });

  it('maps 422 validation errors into fieldErrors on project creation and flow binding failure', async () => {
    const client = createMockClient({
      createProject: vi.fn(() =>
        Promise.reject(
          new Spec002ApiError(422, 'Project root folder is read-only', [
            {
              field: 'root_path',
              code: 'folder_not_writable',
              message: 'Directory /readonly is not writable.',
            },
          ]),
        ),
      ),
      updateProjectFlowBinding: vi.fn(() =>
        Promise.reject(
          new Spec002ApiError(422, 'Output contract mismatch', [
            {
              field: 'slot_assignments.developer',
              code: 'output_kind_mismatch',
              message: 'Developer slot requires Code output, got Text.',
            },
          ]),
        ),
      ),
    });

    const req: CreateProjectRequest = {
      name: 'Locked Repo',
      description: '',
      root_path: '/readonly',
    };
    const created = await useProjectStore.getState().createProject(client, req);
    expect(created).toBeNull();
    expect(useProjectStore.getState().errorMessage).toBe(
      'Project root folder is read-only',
    );
    expect(useProjectStore.getState().fieldErrors).toEqual({
      root_path: 'Directory /readonly is not writable.',
    });

    const flowRes = await useProjectStore
      .getState()
      .updateFlowBinding(
        client,
        'prj_1',
        TEST_TEAM_FLOW_ID,
        { developer: 'agt_text_writer' },
      );
    expect(flowRes).toBeNull();
    expect(useProjectStore.getState().fieldErrors).toEqual({
      'slot_assignments.developer':
        'Developer slot requires Code output, got Text.',
    });

    useProjectStore.getState().clearErrors();
    expect(useProjectStore.getState().errorMessage).toBeNull();
    expect(useProjectStore.getState().fieldErrors).toEqual({});
  });

  it('loads project RAG strategies with 404/offline fallback and updates ProjectSettings cleanly', async () => {
    const project = makeProject({
      settings: { rag_strategy: 'none', tidy_up: false },
    });
    const serverStrategies: RagStrategyInfo[] = [
      {
        id: 'bm25',
        label: 'BM25 Keyword',
        description: 'Local lexical index',
        available: true,
        unavailable_reason: null,
      },
    ];

    const listProjectRagStrategiesMock = vi
      .fn<(projectId: string) => Promise<RagStrategyInfo[]>>()
      .mockResolvedValueOnce(serverStrategies)
      .mockRejectedValueOnce(new Spec002ApiError(404, 'Not Found'))
      .mockRejectedValueOnce(new TypeError('Failed to fetch'));

    const client = createMockClient({
      listProjects: vi.fn(() => Promise.resolve([project])),
      getProject: vi.fn(() => Promise.resolve(project)),
      listProjectSpecs: vi.fn(() => Promise.resolve([])),
      listProjectFlows: vi.fn(() => Promise.resolve([])),
      listProjectRagStrategies: listProjectRagStrategiesMock,
      updateProject: vi.fn((_id, req) =>
        Promise.resolve({
          ...project,
          settings: req.settings ?? project.settings ?? null,
        }),
      ),
    });

    await useProjectStore.getState().selectProject(client, project.id);

    const loaded = await useProjectStore
      .getState()
      .listProjectRagStrategies(client, project.id);
    expect(loaded).toEqual(serverStrategies);
    expect(useProjectStore.getState().ragStrategies).toEqual(serverStrategies);

    const fallbackOn404 = await useProjectStore
      .getState()
      .listProjectRagStrategies(client, project.id);
    expect(fallbackOn404).toEqual(DEFAULT_RAG_STRATEGIES);
    expect(useProjectStore.getState().ragStrategies).toEqual(
      DEFAULT_RAG_STRATEGIES,
    );

    const fallbackOnOffline = await useProjectStore
      .getState()
      .listProjectRagStrategies(client, project.id);
    expect(fallbackOnOffline).toEqual(DEFAULT_RAG_STRATEGIES);

    const updated = await useProjectStore
      .getState()
      .updateProject(client, project.id, {
        settings: { rag_strategy: 'bm25', tidy_up: true },
      });
    expect(updated?.settings).toEqual({ rag_strategy: 'bm25', tidy_up: true });

    await useProjectStore.getState().selectProject(client, null);
    expect(useProjectStore.getState().ragStrategies).toEqual([]);
  });
});

describe('useAgentRosterStore', () => {
  beforeEach(() => {
    useAgentRosterStore.getState().reset();
  });

  it('loads harnesses and agents and provides referentially stable scope selectors', async () => {
    const harnesses = makeHarnesses();
    const globalAgent = makeAgent({
      id: 'agt_global',
      project_id: null,
      name: 'Global Architect',
    });
    const projAAgent = makeAgent({
      id: 'agt_proj_a',
      project_id: 'prj_a',
      name: 'Alpha Dev',
    });
    const projBAgent = makeAgent({
      id: 'agt_proj_b',
      project_id: 'prj_b',
      name: 'Beta Dev',
    });

    const refreshHarnesses = vi.fn(() => Promise.resolve(harnesses));
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: vi.fn(() => Promise.resolve(harnesses)),
      refreshHarnesses,
      seedDefaultAgents: vi.fn(() => Promise.resolve([])),
      getAgentConfigFile: vi.fn(() => Promise.reject(new Error('unused'))),
      runHarnessCommand: vi.fn(() => Promise.reject(new Error('unused'))),
      listFlowGraphTemplates: vi.fn(() => Promise.resolve([])),
    };
    const client = createMockClient({
      listAgents: vi.fn(() =>
        Promise.resolve([globalAgent, projAAgent, projBAgent]),
      ),
    });

    await useAgentRosterStore.getState().loadHarnesses(harnessClient, true);
    await useAgentRosterStore.getState().loadAgents(client);

    expect(refreshHarnesses).toHaveBeenCalledTimes(1);
    const state = useAgentRosterStore.getState();
    expect(selectHarnessById('ClaudeCode')(state)?.detection.installed).toBe(
      true,
    );
    expect(selectIsHarnessInstalled('ClaudeCode')(state)).toBe(true);
    expect(selectIsHarnessInstalled('Codex')(state)).toBe(false);

    const installedFirst = selectInstalledHarnesses(state);
    const installedSecond = selectInstalledHarnesses(state);
    expect(installedFirst).toHaveLength(1);
    expect(installedFirst[0]?.descriptor.harness_id).toBe('ClaudeCode');
    expect(installedFirst).toBe(installedSecond);

    const globalScope = selectAgentsForScope(null)(state);
    expect(globalScope.map((a) => a.id)).toEqual(['agt_global']);

    const projAScope = selectAgentsForScope('prj_a')(state);
    expect(projAScope.map((a) => a.id)).toEqual(['agt_global', 'agt_proj_a']);
    expect(selectAgentsForScope('prj_a')(state)).toBe(projAScope);

    const projAOnly = selectAgentsForScope('prj_a', false)(state);
    expect(projAOnly.map((a) => a.id)).toEqual(['agt_proj_a']);
  });

  it('duplicates agents with unique case-insensitive Copy handles and updates agents cleanly', async () => {
    const original = makeAgent({
      id: 'agt_orig',
      project_id: null,
      name: 'Architect',
    });
    const existingCopy = makeAgent({
      id: 'agt_copy_1',
      project_id: null,
      name: 'architect copy',
    });

    const createdPayloads: CreateAgentProfileRequest[] = [];
    const client = createMockClient({
      listAgents: vi.fn(() => Promise.resolve([original, existingCopy])),
      createAgent: vi.fn((req: CreateAgentProfileRequest) => {
        createdPayloads.push(req);
        return Promise.resolve(
          makeAgent({
            id: `agt_new_${String(createdPayloads.length)}`,
            project_id: req.project_id ?? null,
            name: req.name,
            role: req.role,
          }),
        );
      }),
      updateAgent: vi.fn((id: string, req: UpdateAgentProfileRequest) =>
        Promise.resolve(
          makeAgent({
            id,
            name: req.name,
            role: req.role,
          }),
        ),
      ),
    });

    await useAgentRosterStore.getState().loadAgents(client);

    // Since "architect copy" already exists case-insensitively, next handle is "Architect Copy 2".
    const duplicated = await useAgentRosterStore
      .getState()
      .duplicateAgent(client, original);
    expect(duplicated?.name).toBe('Architect Copy 2');
    expect(createdPayloads[0]?.name).toBe('Architect Copy 2');

    // Duplicating into a different project scope gets clean "Architect Copy".
    const projDuplicate = await useAgentRosterStore
      .getState()
      .duplicateAgent(client, original, 'prj_alpha');
    expect(projDuplicate?.name).toBe('Architect Copy');
    expect(projDuplicate?.project_id).toBe('prj_alpha');

    const updated = await useAgentRosterStore
      .getState()
      .updateAgent(client, original.id, {
        name: 'Principal Architect',
        role: 'Principal',
        avatar_cas_hash: null,
        runtime: original.runtime,
        output_contract: original.output_contract,
        budgets: original.budgets,
      });
    expect(updated?.name).toBe('Principal Architect');
    expect(
      useAgentRosterStore
        .getState()
        .agents.find((a) => a.id === original.id)?.name,
    ).toBe('Principal Architect');
  });

  it('handles 409 duplicate_name, 422 unsupported_effort, and 409 agent_in_use deletion errors', async () => {
    const existing = makeAgent({ id: 'agt_bound_1', name: 'Developer' });
    const client = createMockClient({
      listAgents: vi.fn(() => Promise.resolve([existing])),
      createAgent: vi
        .fn()
        .mockRejectedValueOnce(
          new Spec002ApiError(409, 'Duplicate agent name', [
            {
              field: 'name',
              code: 'duplicate_name',
              message: 'Agent name "developer" already exists.',
            },
          ]),
        )
        .mockRejectedValueOnce(
          new Spec002ApiError(422, 'Unsupported effort level', [
            {
              field: 'runtime.effort',
              code: 'unsupported_effort',
              message: 'claude-sonnet-4-6 does not support Max effort.',
            },
          ]),
        ),
      deleteAgent: vi.fn(() =>
        Promise.reject(
          new Spec002ApiError(
            409,
            'Agent is assigned to Alpha Repo (flw_team / developer)',
            [
              {
                field: 'agent_id',
                code: 'agent_in_use',
                message:
                  'Unassign from Alpha Repo (flw_team / developer) before deleting.',
              },
            ],
          ),
        ),
      ),
    });

    await useAgentRosterStore.getState().loadAgents(client);

    const createReq: CreateAgentProfileRequest = {
      project_id: null,
      name: 'developer',
      role: 'Engineer',
      avatar_cas_hash: null,
      runtime: existing.runtime,
      output_contract: existing.output_contract,
      budgets: existing.budgets,
    };

    // 409 duplicate_name
    const dupRes = await useAgentRosterStore
      .getState()
      .createAgent(client, createReq);
    expect(dupRes).toBeNull();
    expect(useAgentRosterStore.getState().errorMessage).toBe(
      'Duplicate agent name',
    );
    expect(useAgentRosterStore.getState().fieldErrors).toEqual({
      name: 'Agent name "developer" already exists.',
    });

    // 422 unsupported_effort
    const effortRes = await useAgentRosterStore
      .getState()
      .createAgent(client, createReq);
    expect(effortRes).toBeNull();
    expect(useAgentRosterStore.getState().fieldErrors).toEqual({
      'runtime.effort': 'claude-sonnet-4-6 does not support Max effort.',
    });

    // 409 agent_in_use on delete preserves the agent in store
    const deleted = await useAgentRosterStore
      .getState()
      .deleteAgent(client, existing.id);
    expect(deleted).toBe(false);
    expect(useAgentRosterStore.getState().agents).toHaveLength(1);
    expect(useAgentRosterStore.getState().errorMessage).toContain(
      'flw_team / developer',
    );
    expect(useAgentRosterStore.getState().fieldErrors['agent_id']).toContain(
      'Unassign from Alpha Repo',
    );
  });
});

describe('project settings wire (SCOPES-01)', () => {
  it('reads and writes preferences and YOLO switches, and refuses a wrong type', async () => {
    const { parseProjectSettings, serializeProjectSettings } = await import('./spec002ApiClient');
    const wire = { preferences: { default_cli: { harness_id: 'Codex', model: null, effort: 'High' }, default_max_parallel_cards: 3 }, yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: true } };
    const parsed = parseProjectSettings(wire, 'settings');
    expect(parsed).toEqual({ ...wire, preferences: { ...wire.preferences, default_cli: { harness_id: 'Codex', model: null, effort: 'high' } } });
    expect(serializeProjectSettings(parsed)).toEqual(parsed);
    expect(() => parseProjectSettings({ preferences: { default_max_parallel_cards: 'three' } }, 'settings')).toThrow();
  });

  it('keeps every field the daemon sends through a read and a write (EPC009-FIX)', async () => {
    const { parseProjectSettings, serializeProjectSettings } = await import('./spec002ApiClient');
    // `Required<ProjectSettings>`: a field added to the wire type fails to compile here until it
    // is listed, and then fails this test until it is read and written.
    const every = {
      rag_strategy: 'none',
      git_name: 'Ignored',
      git_email: 'ignored@example.invalid',
      yolo_defaults: true,
      yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: false },
      delivery_policy: 'AfterEachCard',
      commit_author_mode: 'UseGitConfig',
      card_commits: true,
      tidy_up: true,
      clean_code_patterns: ['*.notes.md'],
      note_limit: 7,
      documents_folder: 'docs/record',
      documents_of_record: true,
      documents_folder_id: 'fld_docs',
      env_names: ['PATH'],
      disabled_node_ids: ['node_a'],
      include_specs_as_context: false,
      preferences: { default_cli: { harness_id: 'Codex', model: null, effort: 'high' }, default_max_parallel_cards: 2 },
    } satisfies Required<ProjectSettings>;
    const parsed = parseProjectSettings(every, 'settings');
    expect(parsed).toEqual(every);
    expect(serializeProjectSettings(parsed)).toEqual(every);
  });
});
