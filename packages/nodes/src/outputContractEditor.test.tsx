import { useState } from 'react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type {
  AgentProfile,
  CreateAgentProfileRequest,
  DataFieldDef,
  HarnessCapabilities,
  HarnessOverview,
  OutputKind,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { AgentProfileForm } from './AgentProfileForm';
import { OutputContractEditor } from './OutputContractEditor';

const FORBIDDEN_TOKEN_RE =
  /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;

const EMPTY_CAPS: HarnessCapabilities = {
  structured_stream: true,
  system_prompt: true,
  resume: true,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
};

const HARNESSES: readonly HarnessOverview[] = [
  {
    descriptor: {
      harness_id: 'ClaudeCode',
      harness_class: 'ClaudeCodeHarness',
      display_name: 'Claude Code',
      binary_name: 'claude',
      capabilities: EMPTY_CAPS,
      commands: [],
      models: [{ id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: ['Low', 'Medium', 'High'] }],
    },
    detection: {
      harness_id: 'ClaudeCode',
      installed: true,
      version: '2.1.12',
      resolved_path: '/usr/local/bin/claude',
      login: 'unknown',
    },
  },
];

function makeCodeAgent(): AgentProfile {
  return {
    id: 'agt_output_01',
    project_id: 'prj_01',
    name: 'Code Builder',
    role: 'Builds features',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'Medium',
      system_prompt: 'Be concise.',
      main_prompt: '{{brief}}',
      tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'code', check_command: 'cargo test --locked' },
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    created_at_utc_ms: 1700000000000,
    updated_at_utc_ms: 1700000000000,
  };
}

function StatefulOutputEditorHarness(props: {
  readonly initialKind?: OutputKind;
  readonly initialSubdir?: string;
}): ReactElement {
  const [kind, setKind] = useState<OutputKind>(props.initialKind ?? 'Text');
  const [expectedFilesText, setExpectedFilesText] = useState<string>('');
  const [acceptedMimesText, setAcceptedMimesText] = useState<string>('image/png');
  const [subdir, setSubdir] = useState<string>(props.initialSubdir ?? 'outputs');
  const [dataFields, setDataFields] = useState<readonly DataFieldDef[]>([]);

  return (
    <OutputContractEditor
      outputKind={kind}
      expectedFilesText={expectedFilesText}
      checkCommand=""
      acceptedMimesText={acceptedMimesText}
      dataFields={dataFields}
      assetOutputSubdir={subdir}
      getFieldError={(): undefined => undefined}
      clearLocalErrors={(): void => undefined}
      onOutputKindChange={setKind}
      onExpectedFilesTextChange={setExpectedFilesText}
      onAcceptedMimesTextChange={setAcceptedMimesText}
      onDataFieldsChange={setDataFields}
      onAssetOutputSubdirChange={setSubdir}
    />
  );
}

describe('OutputContractEditor & OUTPUT-04 invariants', () => {
  afterEach(() => {
    cleanup();
  });

  it('validates Text expected_files inline for parent traversal and absolute paths', () => {
    const { container } = render(<StatefulOutputEditorHarness initialKind="Text" />);
    const textarea = container.querySelector('#agent-expected-files');
    expect(textarea).toBeInstanceOf(HTMLTextAreaElement);
    if (!(textarea instanceof HTMLTextAreaElement)) return;

    fireEvent.change(textarea, { target: { value: 'docs/spec.md, ../escape.md' } });
    expect(container.querySelector('#agent-expected-files-error')?.textContent).toContain('../escape.md');

    fireEvent.change(textarea, { target: { value: '/etc/passwd' } });
    expect(container.querySelector('#agent-expected-files-error')?.textContent).toContain('/etc/passwd');

    fireEvent.change(textarea, { target: { value: 'docs/spec.md, notes/out.md' } });
    expect(container.querySelector('#agent-expected-files-error')).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);
  });

  it('edits typed Data fields and validates duplicate and empty field names inline', () => {
    const { container } = render(<StatefulOutputEditorHarness initialKind="Data" />);

    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: 'score' } });
    fireEvent.change(screen.getByTestId('data-field-type-0'), { target: { value: 'number' } });
    const requiredCheckbox = screen.getByTestId('data-field-required-0');
    fireEvent.click(requiredCheckbox);
    expect(requiredCheckbox).toBeInstanceOf(HTMLInputElement);
    if (requiredCheckbox instanceof HTMLInputElement) {
      expect(requiredCheckbox.checked).toBe(false);
    }

    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    fireEvent.change(screen.getByTestId('data-field-name-1'), { target: { value: 'score' } });
    expect(screen.getByText(/already declared/i)).toBeDefined();

    fireEvent.change(screen.getByTestId('data-field-name-1'), { target: { value: '' } });
    expect(screen.getByText(/lowercase letters, digits, and underscores/i)).toBeDefined();

    fireEvent.change(screen.getByTestId('data-field-name-1'), { target: { value: 'summary' } });
    expect(screen.queryByText(/already declared/i)).toBeNull();
    expect(screen.queryByText(/lowercase letters, digits, and underscores/i)).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);
  });

  it('edits Asset accepted_mimes and output_subdir with safe relative path validation', () => {
    const { container } = render(<StatefulOutputEditorHarness initialKind="Asset" />);
    const mimes = container.querySelector('#agent-accepted-mimes');
    const subdir = container.querySelector('#agent-asset-output-subdir');
    expect(mimes).toBeInstanceOf(HTMLInputElement);
    expect(subdir).toBeInstanceOf(HTMLInputElement);
    if (!(mimes instanceof HTMLInputElement) || !(subdir instanceof HTMLInputElement)) return;

    fireEvent.change(mimes, { target: { value: 'image/png, image/webp' } });
    expect(mimes.value).toBe('image/png, image/webp');

    fireEvent.change(subdir, { target: { value: '../outside' } });
    expect(container.querySelector('#agent-asset-output-subdir-error')?.textContent).toContain('../outside');

    fireEvent.change(subdir, { target: { value: 'generated/assets' } });
    expect(container.querySelector('#agent-asset-output-subdir-error')).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);
  });

  it('removes Code agent-level check_command input in AgentProfileForm, points to Project Linked Folders, and round-trips legacy value', () => {
    const agent = makeCodeAgent();
    const onSubmit =
      vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();

    const { container } = render(
      <AgentProfileForm
        initialAgent={agent}
        projectId="prj_01"
        harnesses={HARNESSES}
        existingAgents={[agent]}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );

    expect(container.querySelector('#agent-check-command')).toBeNull();
    expect(container.querySelector('input[name="output_contract.check_command"]')).toBeNull();
    expect(screen.getByTestId('code-check-command-pointer').textContent).toContain(
      'Project Linked Folders',
    );
    expect(screen.getByTestId('code-check-command-legacy-note').textContent).toContain(
      'cargo test --locked',
    );
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0]?.[0]?.output_contract).toEqual({
      kind: 'code',
      check_command: 'cargo test --locked',
    });
  });

  it('renders Verdict and Cards contract notices without DESIGN.md token violations', () => {
    const { container } = render(<StatefulOutputEditorHarness initialKind="Verdict" />);
    expect(screen.getByTestId('verdict-output-notice').textContent).toContain('approved');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);

    const kindSelect = container.querySelector('#agent-output-kind');
    expect(kindSelect).toBeInstanceOf(HTMLSelectElement);
    if (kindSelect instanceof HTMLSelectElement) {
      fireEvent.change(kindSelect, { target: { value: 'Cards' } });
    }
    expect(screen.getByTestId('cards-output-notice').textContent).toContain('Kanban');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKEN_RE);
  });
});
