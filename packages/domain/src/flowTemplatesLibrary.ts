import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  FlowConfigFile,
  FlowGraph,
  FlowValue,
  LoopPolicy,
} from '@prometheon/contracts';
import { turnRoundFlowEngine } from './flowEngineClass';
import { getHarnessClass } from './harnessClasses';

let generatedIdCounter = 0;

function nextUniqueSuffix(): string {
  generatedIdCounter += 1;
  return `${Date.now().toString(36)}-${String(generatedIdCounter)}`;
}

function makeWorkspaceValue(repoPath: string): FlowValue {
  return {
    Workspace: {
      repo_root: repoPath,
      commit_sha: 'HEAD',
      hidden_ref: 'HEAD',
      diff_asset: null,
    },
  };
}

function createDefaultVerdictLoopPolicy(maxIterations: number = 4): LoopPolicy {
  return {
    max_iterations: maxIterations,
    max_duration_ms: 300_000,
    max_loop_tokens: 120_000,
    max_run_tokens: null,
    break_on_quota_warning: true,
    until_data: [
      {
        JsonPointerTruthy: {
          port: CANONICAL_PORTS.LOOP_FEEDBACK,
          pointer: '/tests_passed',
        },
      },
    ],
  };
}

export function createSoftwareFactoryConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const codexBin = getHarnessClass('Codex').binaryName;
  const agyBin = getHarnessClass('Antigravity').binaryName;

  return {
    schema_version: 1,
    flow_id: 'tpl-software-factory',
    name: 'Software Factory',
    description:
      'Multi-turn Software Factory graph with spec, planning cards, bounded Dev/QA implementation loop, human review, and integration delivery.',
    is_template: true,
    template_badge: 'Multi-Turn Factory',
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 3940, y: 340 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1',
        turn_ids: ['turn_1_spec', 'turn_2_plan'],
        auto_advance: true,
      },
      {
        id: 'round_2',
        order_index: 2,
        short_label: 'R2',
        title: 'Round 2',
        turn_ids: ['turn_3_impl'],
        auto_advance: true,
      },
      {
        id: 'round_3',
        order_index: 3,
        short_label: 'R3',
        title: 'Round 3',
        turn_ids: ['turn_3_impl', 'turn_4_assets', 'turn_5_ship'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_spec',
        order_index: 1,
        title: '1 Spec',
        description: 'Clarify brief and architecture boundaries',
      },
      {
        id: 'turn_2_plan',
        order_index: 2,
        title: '2 Planning',
        description: 'Emit Kanban task cards placeholder',
      },
      {
        id: 'turn_3_impl',
        order_index: 3,
        title: '3 Implementation',
        description: 'Dev & QA bounded loop with conversation',
      },
      {
        id: 'turn_4_assets',
        order_index: 4,
        title: '4 Review',
        description: 'Human review gate and visual polish checks',
      },
      {
        id: 'turn_5_ship',
        order_index: 5,
        title: '5 Integration',
        description: 'Final docs, integration checks, and delivery',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue(resolvedRepoPath),
        turn_id: null,
        position: { x: 220, y: 140 },
      },
      {
        node_id: 'input-brief',
        label: 'Product Brief',
        media_kind: 'Text',
        value: {
          Text: 'Build the requested feature end-to-end with verified tests, visual polish, and concise operator docs.',
        },
        turn_id: null,
        position: { x: 220, y: 380 },
      },
    ],
    agents: [
      {
        node_id: 'agent-architect',
        label: 'Architect',
        agent_id: 'agt_starter_architect',
        agent_name: 'Architect',
        agent_role: 'System Architect',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Clarify product brief and define crate/module boundaries in docs/architecture.md.',
        output_kind: 'Text',
        turn_id: 'turn_1_spec',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: ['Backend Dev', 'Frontend Dev'],
        position: { x: 600, y: 140 },
      },
      {
        node_id: 'agent-pm-spec',
        label: 'PM',
        agent_id: 'agt_starter_pm',
        agent_name: 'PM',
        agent_role: 'Product Manager',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Validate acceptance criteria and scope alignment with Architect.',
        output_kind: 'Text',
        turn_id: 'turn_1_spec',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        position: { x: 600, y: 420 },
      },
      {
        node_id: 'agent-pm',
        label: 'PM (Planning)',
        agent_id: 'agt_starter_pm',
        agent_name: 'PM',
        agent_role: 'Product Manager',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Break the architecture spec into dependency-ordered Kanban cards (placeholder).',
        output_kind: 'Cards',
        turn_id: 'turn_2_plan',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: ['Architect', 'Backend Dev', 'Frontend Dev'],
        position: { x: 1060, y: 260 },
      },
      {
        node_id: 'gate-select-cards',
        label: 'select cards · auto',
        agent_id: null,
        agent_name: 'select cards · auto',
        agent_role: 'Auto Decision Gate',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Select ready Kanban cards and dispatch them into the implementation loop.',
        output_kind: 'Verdict',
        turn_id: null,
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: 'AutoDecision',
        consult_agent_names: null,
        position: { x: 1480, y: 320 },
      },
      {
        node_id: 'agent-backend-dev',
        label: 'Backend Dev',
        agent_id: 'agt_starter_backend',
        agent_name: 'Backend Dev',
        agent_role: 'Backend Engineer',
        cli_bin: codexBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Implement backend contracts, domain logic, and persistence in an isolated git worktree.',
        output_kind: 'Code',
        turn_id: 'turn_3_impl',
        round_id: 'round_3',
        parent_loop_id: 'dev-loop',
        gate_role: null,
        consult_agent_names: ['Architect', 'PM'],
        position: { x: 1900, y: 140 },
      },
      {
        node_id: 'agent-frontend-dev',
        label: 'Frontend Dev',
        agent_id: 'agt_starter_frontend',
        agent_name: 'Frontend Dev',
        agent_role: 'Frontend Engineer',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Implement frontend views and wire them cleanly to Backend Dev contracts.',
        output_kind: 'Code',
        turn_id: 'turn_3_impl',
        round_id: 'round_3',
        parent_loop_id: 'dev-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 1900, y: 420 },
      },
      {
        node_id: 'agent-qa',
        label: 'QA',
        agent_id: 'agt_starter_qa',
        agent_name: 'QA',
        agent_role: 'Quality Assurance',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Run workspace tests and linters; emit JSON verdict with /tests_passed.',
        output_kind: 'Verdict',
        turn_id: 'turn_3_impl',
        round_id: 'round_3',
        parent_loop_id: 'dev-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 2260, y: 280 },
      },
      {
        node_id: 'agent-review-gate',
        label: 'Review Gate',
        agent_id: 'agt_starter_artist',
        agent_name: 'Review Gate',
        agent_role: 'Human Review Gate',
        cli_bin: agyBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Verify visual polish and diff quality before human sign-off.',
        output_kind: 'Verdict',
        turn_id: 'turn_4_assets',
        round_id: 'round_3',
        parent_loop_id: null,
        gate_role: 'HumanReview',
        consult_agent_names: null,
        position: { x: 2800, y: 320 },
      },
      {
        node_id: 'agent-writer',
        label: 'Technical Writer',
        agent_id: 'agt_starter_writer',
        agent_name: 'Technical Writer',
        agent_role: 'Integration & Docs',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Synthesize architecture, verification results, and integration notes into docs/guide.md.',
        output_kind: 'Text',
        turn_id: 'turn_5_ship',
        round_id: 'round_3',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        position: { x: 3200, y: 260 },
      },
      {
        node_id: 'gate-approve-fixes',
        label: 'approve fixes · auto',
        agent_id: null,
        agent_name: 'approve fixes · auto',
        agent_role: 'Auto Decision Gate',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Verify all integration checks pass and approve final round delivery.',
        output_kind: 'Verdict',
        turn_id: null,
        round_id: 'round_3',
        parent_loop_id: null,
        gate_role: 'AutoDecision',
        consult_agent_names: null,
        position: { x: 3620, y: 320 },
      },
    ],
    loops: [
      {
        node_id: 'dev-loop',
        label: 'dev-loop',
        turn_id: 'turn_3_impl',
        round_id: 'round_3',
        member_node_ids: [
          'agent-backend-dev',
          'agent-frontend-dev',
          'agent-qa',
        ],
        policy: createDefaultVerdictLoopPolicy(5),
        position: { x: 1840, y: 200 },
      },
    ],
    connections: [
      {
        id: 'edge-sf-start-arch',
        from_node: 'node-start',
        from_port: CANONICAL_PORTS.START_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-start-pm-spec',
        from_node: 'node-start',
        from_port: CANONICAL_PORTS.START_OUT,
        to_node: 'agent-pm-spec',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-ws-arch',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-brief-arch',
        from_node: 'input-brief',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-brief-pm-spec',
        from_node: 'input-brief',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-pm-spec',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-arch-pm-spec-chat',
        from_node: 'agent-architect',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-pm-spec',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'Conversation',
      },
      {
        id: 'edge-sf-arch-pm',
        from_node: 'agent-architect',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-pm',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-pm-spec-pm',
        from_node: 'agent-pm-spec',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-pm',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-pm-gate',
        from_node: 'agent-pm',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'gate-select-cards',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-gate-loop',
        from_node: 'gate-select-cards',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'dev-loop',
        to_port: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-ws-backend',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-backend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-ws-frontend',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-frontend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-ws-qa',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-loop-backend',
        from_node: 'dev-loop',
        from_port: CANONICAL_PORTS.LOOP_CONTINUE,
        to_node: 'agent-backend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-loop-frontend',
        from_node: 'dev-loop',
        from_port: CANONICAL_PORTS.LOOP_CONTINUE,
        to_node: 'agent-frontend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-backend-frontend-chat',
        from_node: 'agent-backend-dev',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-frontend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'Conversation',
      },
      {
        id: 'edge-sf-backend-qa',
        from_node: 'agent-backend-dev',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-frontend-qa',
        from_node: 'agent-frontend-dev',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-qa-loopback',
        from_node: 'agent-qa',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'dev-loop',
        to_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-loop-review',
        from_node: 'dev-loop',
        from_port: CANONICAL_PORTS.LOOP_EXIT,
        to_node: 'agent-review-gate',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-ws-review',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-review-gate',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-review-writer',
        from_node: 'agent-review-gate',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-writer',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'NextRound',
      },
      {
        id: 'edge-sf-ws-writer',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-writer',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-writer-approve',
        from_node: 'agent-writer',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'gate-approve-fixes',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-sf-approve-end',
        from_node: 'gate-approve-fixes',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'node-end',
        to_port: CANONICAL_PORTS.END_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
  };
}

export function createNanoBananaStudioConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const agyBin = getHarnessClass('Antigravity').binaryName;

  return {
    schema_version: 1,
    flow_id: 'tpl-nano-banana-studio',
    name: 'Nano Banana Asset Studio',
    description:
      'Reference-image driven asset creation loop powered by Antigravity Nano Banana, QA verification, and frontend integration.',
    is_template: true,
    template_badge: 'Nano Banana Pipeline',
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 2440, y: 340 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1',
        turn_ids: ['turn_1_brief', 'turn_2_studio', 'turn_3_integrate'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_brief',
        order_index: 1,
        title: '1 Art Direction',
        description: 'Organize reference art and Kanban asset deliverables',
      },
      {
        id: 'turn_2_studio',
        order_index: 2,
        title: '2 Asset Loop',
        description: 'Iterate with Nano Banana and QA visual quality checks',
      },
      {
        id: 'turn_3_integrate',
        order_index: 3,
        title: '3 UI Integration',
        description: 'Wire generated assets into frontend components',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue(resolvedRepoPath),
        turn_id: null,
        position: { x: 220, y: 140 },
      },
      {
        node_id: 'input-reference-image',
        label: 'Reference Image',
        media_kind: 'Image',
        value: {
          Asset: {
            hash: 'blake3-ref-image-placeholder',
            kind: 'Image',
            mime: 'image/png',
            size_bytes: 0,
            filename: 'reference-moodboard.png',
            producer_node: 'input-reference-image',
          },
        },
        turn_id: null,
        position: { x: 220, y: 380 },
      },
    ],
    agents: [
      {
        node_id: 'agent-pm',
        label: 'PM',
        agent_id: 'agt_starter_pm',
        agent_name: 'PM',
        agent_role: 'Product Manager',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Break the visual direction into asset cards and acceptance criteria.',
        output_kind: 'Cards',
        turn_id: 'turn_1_brief',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: ['Nano Banana Artist'],
        position: { x: 600, y: 260 },
      },
      {
        node_id: 'agent-artist',
        label: 'Nano Banana Artist',
        agent_id: 'agt_starter_artist',
        agent_name: 'Nano Banana Artist',
        agent_role: 'Visual & Asset Artist',
        cli_bin: agyBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Generate PNG, WebP, or GLB assets via /nano-banana matching the reference moodboard.',
        output_kind: 'Asset',
        turn_id: 'turn_2_studio',
        round_id: 'round_1',
        parent_loop_id: 'asset-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 1120, y: 260 },
      },
      {
        node_id: 'agent-qa',
        label: 'QA',
        agent_id: 'agt_starter_qa',
        agent_name: 'QA',
        agent_role: 'Quality Assurance',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Validate asset resolution, contrast, and MIME conformance; emit /tests_passed verdict.',
        output_kind: 'Verdict',
        turn_id: 'turn_2_studio',
        round_id: 'round_1',
        parent_loop_id: 'asset-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 1480, y: 260 },
      },
      {
        node_id: 'agent-frontend-dev',
        label: 'Frontend Dev',
        agent_id: 'agt_starter_frontend',
        agent_name: 'Frontend Dev',
        agent_role: 'Frontend Engineer',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Integrate verified visual assets into the application UI and scene components.',
        output_kind: 'Code',
        turn_id: 'turn_3_integrate',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        position: { x: 2020, y: 260 },
      },
    ],
    loops: [
      {
        node_id: 'asset-loop',
        label: 'asset-loop',
        turn_id: 'turn_2_studio',
        round_id: 'round_1',
        member_node_ids: ['agent-artist', 'agent-qa'],
        policy: createDefaultVerdictLoopPolicy(4),
        position: { x: 1060, y: 200 },
      },
    ],
    connections: [
      {
        id: 'edge-nb-start-pm',
        from_node: 'node-start',
        from_port: CANONICAL_PORTS.START_OUT,
        to_node: 'agent-pm',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ws-pm',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-pm',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ref-pm',
        from_node: 'input-reference-image',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-pm',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-pm-loop',
        from_node: 'agent-pm',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'asset-loop',
        to_port: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ws-artist',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-artist',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ref-artist',
        from_node: 'input-reference-image',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-artist',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-loop-artist',
        from_node: 'asset-loop',
        from_port: CANONICAL_PORTS.LOOP_CONTINUE,
        to_node: 'agent-artist',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ws-qa',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-artist-qa',
        from_node: 'agent-artist',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-qa-loopback',
        from_node: 'agent-qa',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'asset-loop',
        to_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-ws-frontend',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-frontend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-loop-frontend',
        from_node: 'asset-loop',
        from_port: CANONICAL_PORTS.LOOP_EXIT,
        to_node: 'agent-frontend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-nb-frontend-end',
        from_node: 'agent-frontend-dev',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'node-end',
        to_port: CANONICAL_PORTS.END_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
  };
}

export function createCodeVerificationLoopConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const codexBin = getHarnessClass('Codex').binaryName;

  return {
    schema_version: 1,
    flow_id: 'tpl-code-verification-loop',
    name: 'Code Verification Loop',
    description:
      'Architecture-guided code refinement loop combining Backend Dev and QA verdict checks before technical documentation.',
    is_template: true,
    template_badge: 'Bounded Code Loop',
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 2440, y: 340 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1',
        turn_ids: ['turn_1_design', 'turn_2_verify', 'turn_3_docs'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_design',
        order_index: 1,
        title: '1 Architecture',
        description: 'Review code snippet and define implementation invariants',
      },
      {
        id: 'turn_2_verify',
        order_index: 2,
        title: '2 Verify Loop',
        description: 'Iterative Backend Dev and QA test verification loop',
      },
      {
        id: 'turn_3_docs',
        order_index: 3,
        title: '3 Documentation',
        description: 'Document verified changes and usage guide',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue(resolvedRepoPath),
        turn_id: null,
        position: { x: 220, y: 140 },
      },
      {
        node_id: 'input-code-snippet',
        label: 'Code Snippet',
        media_kind: 'Code',
        value: {
          Text: 'pub fn evaluate_loop_break(ctx: &ExecutionContext) -> Option<BreakReason> {\n  None\n}',
        },
        turn_id: null,
        position: { x: 220, y: 380 },
      },
    ],
    agents: [
      {
        node_id: 'agent-architect',
        label: 'Architect',
        agent_id: 'agt_starter_architect',
        agent_name: 'Architect',
        agent_role: 'System Architect',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Review the input code snippet and write strict boundary specifications.',
        output_kind: 'Text',
        turn_id: 'turn_1_design',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: ['Backend Dev'],
        position: { x: 600, y: 260 },
      },
      {
        node_id: 'agent-backend-dev',
        label: 'Backend Dev',
        agent_id: 'agt_starter_backend',
        agent_name: 'Backend Dev',
        agent_role: 'Backend Engineer',
        cli_bin: codexBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Implement the specified module changes and unit tests cleanly.',
        output_kind: 'Code',
        turn_id: 'turn_2_verify',
        round_id: 'round_1',
        parent_loop_id: 'verify-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 1120, y: 260 },
      },
      {
        node_id: 'agent-qa',
        label: 'QA',
        agent_id: 'agt_starter_qa',
        agent_name: 'QA',
        agent_role: 'Quality Assurance',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Execute `cargo test --workspace` and emit JSON /tests_passed verdict.',
        output_kind: 'Verdict',
        turn_id: 'turn_2_verify',
        round_id: 'round_1',
        parent_loop_id: 'verify-loop',
        gate_role: null,
        consult_agent_names: null,
        position: { x: 1480, y: 260 },
      },
      {
        node_id: 'agent-writer',
        label: 'Technical Writer',
        agent_id: 'agt_starter_writer',
        agent_name: 'Technical Writer',
        agent_role: 'Specs & Documentation Writer',
        cli_bin: claudeBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template:
          'Summarize verified code changes and test evidence into docs/guide.md.',
        output_kind: 'Text',
        turn_id: 'turn_3_docs',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        position: { x: 2020, y: 260 },
      },
    ],
    loops: [
      {
        node_id: 'verify-loop',
        label: 'verify-loop',
        turn_id: 'turn_2_verify',
        round_id: 'round_1',
        member_node_ids: ['agent-backend-dev', 'agent-qa'],
        policy: createDefaultVerdictLoopPolicy(5),
        position: { x: 1060, y: 200 },
      },
    ],
    connections: [
      {
        id: 'edge-cv-start-arch',
        from_node: 'node-start',
        from_port: CANONICAL_PORTS.START_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-ws-arch',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-code-arch',
        from_node: 'input-code-snippet',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-architect',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-arch-loop',
        from_node: 'agent-architect',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'verify-loop',
        to_port: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-ws-backend',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-backend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-loop-backend',
        from_node: 'verify-loop',
        from_port: CANONICAL_PORTS.LOOP_CONTINUE,
        to_node: 'agent-backend-dev',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-ws-qa',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-backend-qa',
        from_node: 'agent-backend-dev',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'agent-qa',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-qa-loopback',
        from_node: 'agent-qa',
        from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        to_node: 'verify-loop',
        to_port: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-ws-writer',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-writer',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-loop-writer',
        from_node: 'verify-loop',
        from_port: CANONICAL_PORTS.LOOP_EXIT,
        to_node: 'agent-writer',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cv-writer-end',
        from_node: 'agent-writer',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'node-end',
        to_port: CANONICAL_PORTS.END_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
  };
}

export function createDirectCliHarnessConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  const resolvedRepoPath = repoPath ?? '.';
  const agyBin = getHarnessClass('Antigravity').binaryName;

  return {
    schema_version: 1,
    flow_id: 'tpl-direct-cli-harness',
    name: 'Direct CLI Harness',
    description:
      'Minimal Workspace + Prompt graph invoking the raw Antigravity CLI harness directly.',
    is_template: true,
    template_badge: 'Raw CLI',
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 1020, y: 340 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1',
        turn_ids: ['turn_1_exec'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_exec',
        order_index: 1,
        title: '1 Execute',
        description:
          'Run raw Antigravity CLI harness directly against workspace',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue(resolvedRepoPath),
        turn_id: null,
        position: { x: 220, y: 140 },
      },
      {
        node_id: 'input-prompt',
        label: 'Prompt',
        media_kind: 'Text',
        value: {
          Text: 'Inspect the repository and execute the requested task directly.',
        },
        turn_id: null,
        position: { x: 220, y: 380 },
      },
    ],
    agents: [
      {
        node_id: 'agent-antigravity',
        label: 'Antigravity',
        agent_id: 'agt_cli_antigravity',
        agent_name: 'Antigravity',
        agent_role: 'CLI Harness',
        cli_bin: agyBin,
        args_template: ['--prompt', '{{prompt}}'],
        prompt_template: '{{prompt}}',
        output_kind: 'Any',
        turn_id: 'turn_1_exec',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        position: { x: 600, y: 260 },
      },
    ],
    loops: [],
    connections: [
      {
        id: 'edge-cli-start-agy',
        from_node: 'node-start',
        from_port: CANONICAL_PORTS.START_OUT,
        to_node: 'agent-antigravity',
        to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cli-ws-agy',
        from_node: 'input-workspace',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-antigravity',
        to_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cli-prompt-agy',
        from_node: 'input-prompt',
        from_port: CANONICAL_PORTS.INPUT_OUT,
        to_node: 'agent-antigravity',
        to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-cli-agy-end',
        from_node: 'agent-antigravity',
        from_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        to_node: 'node-end',
        to_port: CANONICAL_PORTS.END_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
  };
}

export function createSoftwareFactoryTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createSoftwareFactoryConfigDefinition(repoPath),
  );
}

export function createNanoBananaStudioTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createNanoBananaStudioConfigDefinition(repoPath),
  );
}

export function createCodeVerificationLoopTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createCodeVerificationLoopConfigDefinition(repoPath),
  );
}

export function createDirectCliHarnessTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createDirectCliHarnessConfigDefinition(repoPath),
  );
}

export function listBuiltInFlowConfigDefinitions(
  repoPath?: string,
): readonly FlowConfigFile[] {
  return [
    createSoftwareFactoryConfigDefinition(repoPath),
    createNanoBananaStudioConfigDefinition(repoPath),
    createCodeVerificationLoopConfigDefinition(repoPath),
    createDirectCliHarnessConfigDefinition(repoPath),
  ];
}

export function listBuiltInFlowGraphTemplates(
  repoPath?: string,
): readonly FlowGraph[] {
  return listBuiltInFlowConfigDefinitions(repoPath).map((config) =>
    turnRoundFlowEngine.compileConfigToGraph(config),
  );
}

export function instantiateFlowFromTemplate(
  template: FlowGraph,
  customName?: string,
): FlowGraph {
  const trimmedName = customName?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : template.name;
  const normalized = turnRoundFlowEngine.ensureStartAndEndNodes(template);
  const duplicated = turnRoundFlowEngine.duplicateFlowGraph(normalized, {
    asTemplate: false,
    customName: resolvedName,
  });

  const existingRounds = duplicated.ui_meta?.rounds ?? [];
  if (existingRounds.length > 0) {
    return duplicated;
  }

  const starterTurnIds = (duplicated.ui_meta?.turns ?? []).map(
    (turn) => turn.id,
  );
  const defaultRound = {
    id: 'round_1',
    order_index: 1,
    short_label: 'R1',
    title: 'Round 1',
    turn_ids: starterTurnIds,
    auto_advance: true,
  };

  return {
    ...duplicated,
    ui_meta: {
      turns: duplicated.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: duplicated.ui_meta?.template_badge ?? null,
      rounds: [defaultRound],
      active_round_id: defaultRound.id,
      engine_class:
        duplicated.ui_meta?.engine_class ?? turnRoundFlowEngine.className,
      config_file_path:
        duplicated.ui_meta?.config_file_path ?? `flows/${duplicated.id}.json`,
    },
  };
}

export function createBlankTurnAwareFlow(name?: string): FlowGraph {
  const trimmedName = name?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : 'Untitled Flow';
  const flowId = `flow-${nextUniqueSuffix()}`;

  const config: FlowConfigFile = {
    schema_version: 1,
    flow_id: flowId,
    name: resolvedName,
    description: 'Custom turn-aware flow graph.',
    is_template: false,
    template_badge: null,
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 680, y: 260 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1',
        turn_ids: ['turn_1_spec', 'turn_2_impl'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_spec',
        order_index: 1,
        title: '1 Spec',
        description: 'Gather workspace inputs and plan execution',
      },
      {
        id: 'turn_2_impl',
        order_index: 2,
        title: '2 Implementation',
        description: 'Run agents and produce deliverables',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue('.'),
        turn_id: 'turn_1_spec',
        position: { x: 260, y: 200 },
      },
    ],
    agents: [],
    loops: [],
    connections: [],
  };

  return turnRoundFlowEngine.compileConfigToGraph(config);
}
