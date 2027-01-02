import { describe, expect, it } from 'vitest';
import {
  DEFAULT_CORE_INSTRUCTION,
  isSafeRelativePath,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  ApiErrorEnvelope,
  FieldValidationError,
  HarnessCapabilities,
  HarnessOverview,
} from '@prometheon/contracts';
import {
  agentProfileToDraft,
  CORE_INSTRUCTION_WARN_CHARS,
  createEmptyAgentDraft,
  DEFAULT_AGENT_TIMEOUT_SECS,
  draftToCreateRequest,
  draftToUpdateRequest,
  estimateTokenCount,
  getModelsForProvider,
  getSupportedEfforts,
  isEffectivelyEmptyInstruction,
  mapApiErrorsToFields,
  PROMPT_TEMPLATE_VARIABLES,
  validateAgentDraft,
} from './agentFormRules';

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

const SAMPLE_PROVIDERS: readonly HarnessOverview[] = [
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
        {
          id: 'gpt-5.3-codex-mini',
          label: 'GPT-5.3 Codex Mini',
          efforts: [],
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
        {
          id: 'claude-opus-4-6',
          label: 'Claude Opus 4.6',
          efforts: ['Low', 'Medium', 'High', 'Max'],
        },
        {
          id: 'claude-haiku-4-5',
          label: 'Claude Haiku 4.5',
          efforts: [],
        },
      ],
    },
    detection: {
      harness_id: 'ClaudeCode',
      installed: true,
      version: '1.2.3',
      resolved_path: '/usr/local/bin/claude',
      login: 'unknown',
    },
  },
];

function makeExistingAgent(
  overrides: Partial<AgentProfile> = {},
): AgentProfile {
  return {
    id: 'agt_01JEXISTING0000000000000001',
    project_id: null,
    name: 'Architect',
    role: 'System Architect',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Design clean boundaries.',
      main_prompt: 'Analyze {{brief}}',
      tools: {
        read: true,
        edit: false,
        shell: false,
        web: true,
        library_item_ids: ['skill-arch'],
      },
    },
    output_contract: {
      kind: 'text',
      expected_files: ['docs/architecture.md'],
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 10,
      max_consults: 2,
    },
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
    ...overrides,
  };
}

describe('agentFormRules constants and text helpers', () => {
  it('exposes expected template variables and limits', () => {
    expect(PROMPT_TEMPLATE_VARIABLES).toEqual([
      '{{brief}}',
      '{{requirement}}',
      '{{project.name}}',
      '{{project.root_path}}',
      '{{iteration}}',
      '{{max_iterations}}',
    ]);
    expect(CORE_INSTRUCTION_WARN_CHARS).toBe(8000);
    expect(DEFAULT_AGENT_TIMEOUT_SECS).toBe(300);
  });

  it('detects effectively empty core instructions including default headings', () => {
    expect(isEffectivelyEmptyInstruction('')).toBe(true);
    expect(isEffectivelyEmptyInstruction('   \n\t\r\n  ')).toBe(true);
    expect(isEffectivelyEmptyInstruction(DEFAULT_CORE_INSTRUCTION)).toBe(true);
    expect(
      isEffectivelyEmptyInstruction(
        '  ## Global rules  \r\n\r\n## Architecture guidelines\n\n## Working with the folders\n',
      ),
    ).toBe(true);

    expect(
      isEffectivelyEmptyInstruction(
        `${DEFAULT_CORE_INSTRUCTION}\nAlways run cargo clippy before finishing.`,
      ),
    ).toBe(false);
    expect(isEffectivelyEmptyInstruction('## Custom Section\n')).toBe(false);
  });

  it('estimates token counts using floor(length / 4)', () => {
    expect(estimateTokenCount('')).toBe(0);
    expect(estimateTokenCount('abc')).toBe(0);
    expect(estimateTokenCount('abcd')).toBe(1);
    expect(estimateTokenCount('a'.repeat(8000))).toBe(2000);
    expect(estimateTokenCount('a'.repeat(11))).toBe(2);
  });

  it('validates safe relative paths and rejects traversal, absolute, NUL, and drive paths', () => {
    expect(isSafeRelativePath('docs/product-spec.md')).toBe(true);
    expect(isSafeRelativePath('README.md')).toBe(true);
    expect(isSafeRelativePath('./outputs/report.md')).toBe(true);
    expect(isSafeRelativePath('notes/v1..v2.md')).toBe(true);

    expect(isSafeRelativePath('')).toBe(false);
    expect(isSafeRelativePath('   ')).toBe(false);
    expect(isSafeRelativePath('docs/bad\0name.md')).toBe(false);
    expect(isSafeRelativePath('/etc/passwd')).toBe(false);
    expect(isSafeRelativePath('\\server\\share\\file.md')).toBe(false);
    expect(isSafeRelativePath('C:\\Users\\secret.txt')).toBe(false);
    expect(isSafeRelativePath('d:relative-drive.txt')).toBe(false);
    expect(isSafeRelativePath('..')).toBe(false);
    expect(isSafeRelativePath('../escape.md')).toBe(false);
    expect(isSafeRelativePath('docs/../../escape.md')).toBe(false);
    expect(isSafeRelativePath('docs\\..\\escape.md')).toBe(false);
    expect(isSafeRelativePath('.')).toBe(false);
    expect(isSafeRelativePath('./')).toBe(false);
  });
});

describe('catalog lookups and draft conversions', () => {
  it('returns models and supported efforts for catalog vs custom models', () => {
    expect(getModelsForProvider(SAMPLE_PROVIDERS, 'ClaudeCode')).toHaveLength(
      3,
    );
    expect(getModelsForProvider(SAMPLE_PROVIDERS, 'Pi')).toEqual([]);

    expect(
      getSupportedEfforts(SAMPLE_PROVIDERS, 'ClaudeCode', 'claude-sonnet-4-6'),
    ).toEqual(['Low', 'Medium', 'High']);
    expect(
      getSupportedEfforts(SAMPLE_PROVIDERS, 'ClaudeCode', 'claude-sonnet-4-6  '),
    ).toEqual(['Low', 'Medium', 'High']);
    expect(
      getSupportedEfforts(SAMPLE_PROVIDERS, 'ClaudeCode', 'claude-haiku-4-5'),
    ).toEqual([]);
    expect(
      getSupportedEfforts(
        SAMPLE_PROVIDERS,
        'ClaudeCode',
        'custom-enterprise-model-v2',
      ),
    ).toBeNull();
  });

  it('creates an empty draft defaulting to the first installed provider and first model', () => {
    const draft = createEmptyAgentDraft(SAMPLE_PROVIDERS, 'prj_01J1');
    expect(draft.projectId).toBe('prj_01J1');
    expect(draft.provider).toBe('ClaudeCode');
    expect(draft.model).toBe('claude-sonnet-4-6');
    expect(draft.effort).toBe('Low');
    expect(draft.timeoutSecs).toBe(300);
    expect(draft.tools).toEqual({
      read: true,
      edit: true,
      shell: false,
      web: false,
      library_item_ids: [],
    });

    const noneInstalledDraft = createEmptyAgentDraft(
      SAMPLE_PROVIDERS.map((h) => ({
        ...h,
        detection: { ...h.detection, installed: false },
      })),
    );
    expect(noneInstalledDraft.provider).toBe('');
    expect(noneInstalledDraft.model).toBe('');
    expect(noneInstalledDraft.effort).toBeNull();
  });

  it('round-trips AgentProfile through draft conversion and request builders', () => {
    const existing = makeExistingAgent({
      avatar_cas_hash: 'blake3-avatar-1',
    });
    const draft = agentProfileToDraft(existing);
    expect(draft.name).toBe('Architect');
    expect(draft.expectedFilesText).toBe('docs/architecture.md');

    const createReq = draftToCreateRequest({
      ...draft,
      name: '  Architect V2  ',
      role: '  Lead Architect  ',
    });
    expect(createReq.project_id).toBeNull();
    expect(createReq.name).toBe('Architect V2');
    expect(createReq.role).toBe('Lead Architect');
    expect(createReq.avatar_cas_hash).toBe('blake3-avatar-1');
    expect(createReq.output_contract).toEqual({
      kind: 'text',
      expected_files: ['docs/architecture.md'],
    });

    const codeProfile = makeExistingAgent({
      output_contract: { kind: 'code', check_command: 'cargo test' },
    });
    const updateReq = draftToUpdateRequest(agentProfileToDraft(codeProfile));
    expect(updateReq.output_contract).toEqual({
      kind: 'code',
      check_command: 'cargo test',
    });
  });
});

describe('validateAgentDraft and mapApiErrorsToFields', () => {
  it('accepts a valid draft', () => {
    const draft = {
      ...createEmptyAgentDraft(SAMPLE_PROVIDERS),
      name: 'Backend Engineer',
      role: 'Rust Developer',
      effort: 'High' as const,
      expectedFilesText: 'docs/design.md\nREADME.md',
    };
    const errors = validateAgentDraft(draft, SAMPLE_PROVIDERS, [
      makeExistingAgent(),
    ]);
    expect(errors).toEqual({});
  });

  it('rejects empty required fields and uninstalled providers', () => {
    const draft = {
      ...createEmptyAgentDraft([]),
      provider: 'Codex' as const,
      timeoutSecs: 0,
      maxTurns: 0,
      maxConsults: -1,
    };
    const errors = validateAgentDraft(draft, SAMPLE_PROVIDERS, []);
    expect(errors['name']).toBeDefined();
    expect(errors['role']).toBeDefined();
    expect(errors['runtime.provider']).toContain('not installed');
    // An empty model is valid ("CLI default").
    expect(errors['runtime.model']).toBeUndefined();
    expect(errors['budgets.timeout_secs']).toBeDefined();
    expect(errors['budgets.max_turns']).toBeDefined();
    expect(errors['budgets.max_consults']).toBeDefined();
  });

  it('detects case-insensitive duplicate names within scope while respecting editingAgentId and other scopes', () => {
    const existing = [
      makeExistingAgent({
        id: 'agt_global_1',
        project_id: null,
        name: 'Backend Dev',
      }),
      makeExistingAgent({
        id: 'agt_proj_1',
        project_id: 'prj_alpha',
        name: 'QA Lead',
      }),
    ];

    const duplicateGlobal = {
      ...createEmptyAgentDraft(SAMPLE_PROVIDERS, null),
      name: '  backend dev  ',
      role: 'Engineer',
    };
    expect(
      validateAgentDraft(duplicateGlobal, SAMPLE_PROVIDERS, existing)['name'],
    ).toContain('already exists');

    // Editing the same agent keeps its name valid even with altered casing.
    expect(
      validateAgentDraft(
        duplicateGlobal,
        SAMPLE_PROVIDERS,
        existing,
        'agt_global_1',
      )['name'],
    ).toBeUndefined();

    // Same name in a project scope does not collide with global scope.
    const sameNameDifferentScope = {
      ...duplicateGlobal,
      projectId: 'prj_alpha',
    };
    expect(
      validateAgentDraft(sameNameDifferentScope, SAMPLE_PROVIDERS, existing)[
        'name'
      ],
    ).toBeUndefined();
  });

  it('enforces catalog effort rules and allows any effort for custom free-text models', () => {
    const base = {
      ...createEmptyAgentDraft(SAMPLE_PROVIDERS),
      name: 'Planner',
      role: 'Planner',
    };

    // Catalog model with empty supported_efforts rejects non-null effort.
    const haikuWithEffort = {
      ...base,
      model: 'claude-haiku-4-5',
      effort: 'Low' as const,
    };
    expect(
      validateAgentDraft(haikuWithEffort, SAMPLE_PROVIDERS, [])[
        'runtime.effort'
      ],
    ).toContain('does not support effort levels');
    expect(
      validateAgentDraft(
        { ...haikuWithEffort, effort: null },
        SAMPLE_PROVIDERS,
        [],
      )['runtime.effort'],
    ).toBeUndefined();

    // Catalog model supporting Low/Medium/High rejects Max.
    const sonnetMax = {
      ...base,
      model: 'claude-sonnet-4-6',
      effort: 'Max' as const,
    };
    expect(
      validateAgentDraft(sonnetMax, SAMPLE_PROVIDERS, [])['runtime.effort'],
    ).toContain('Max');
    expect(
      validateAgentDraft(
        { ...sonnetMax, model: 'claude-sonnet-4-6  ' },
        SAMPLE_PROVIDERS,
        [],
      )['runtime.effort'],
    ).toContain('Max');
    expect(
      validateAgentDraft({ ...sonnetMax, effort: 'High' }, SAMPLE_PROVIDERS, [])[
        'runtime.effort'
      ],
    ).toBeUndefined();

    // Custom free-text model allows Max.
    const customMax = {
      ...base,
      model: 'my-custom-claude-fork',
      effort: 'Max' as const,
    };
    expect(
      validateAgentDraft(customMax, SAMPLE_PROVIDERS, [])['runtime.effort'],
    ).toBeUndefined();
  });

  it('rejects path traversal entries in expected_files for Text output contracts', () => {
    const draft = {
      ...createEmptyAgentDraft(SAMPLE_PROVIDERS),
      name: 'Spec Writer',
      role: 'Writer',
      outputKind: 'Text' as const,
      expectedFilesText: 'docs/spec.md\n../secrets.env',
    };
    const errors = validateAgentDraft(draft, SAMPLE_PROVIDERS, []);
    expect(errors['output_contract.expected_files']).toContain('../secrets.env');

    // Non-Text output contracts ignore expectedFilesText.
    const codeDraft = {
      ...draft,
      outputKind: 'Code' as const,
    };
    expect(
      validateAgentDraft(codeDraft, SAMPLE_PROVIDERS, [])[
        'output_contract.expected_files'
      ],
    ).toBeUndefined();
  });

  it('maps ApiErrorEnvelope and FieldValidationError arrays to field error maps', () => {
    const fields: readonly FieldValidationError[] = [
      {
        field: 'name',
        code: 'duplicate_name',
        message: 'Name already taken',
      },
      {
        field: 'runtime.effort',
        code: 'unsupported_effort',
        message: 'Max is not supported',
      },
    ];
    const envelope: ApiErrorEnvelope = {
      status: 422,
      detail: 'Validation failed',
      fields: [...fields],
    };

    expect(mapApiErrorsToFields(envelope)).toEqual({
      name: 'Name already taken',
      'runtime.effort': 'Max is not supported',
    });
    expect(mapApiErrorsToFields(fields)).toEqual({
      name: 'Name already taken',
      'runtime.effort': 'Max is not supported',
    });
  });
});
