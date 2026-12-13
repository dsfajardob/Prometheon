import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  AgentId,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowGraph,
  FlowInputMediaKind,
  FlowNode,
  FlowNodeUiMeta,
  FlowTurnDef,
  FlowValue,
  LoopPolicy,
  NodeId,
  NodeKind,
  NodePosition,
  OutputKind,
  PortId,
} from '@prometheon/contracts';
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

function makeInputNode(fields: {
  readonly id: NodeId;
  readonly label: string;
  readonly position: NodePosition;
  readonly mediaKind: FlowInputMediaKind;
  readonly value: FlowValue;
  readonly turnId: string | null;
}): FlowNode {
  const kind: NodeKind = { Input: { value: fields.value } };
  const ports = createDefaultPortsForKind(kind);
  const uiMeta: FlowNodeUiMeta = {
    turn_id: fields.turnId,
    agent_id: null,
    agent_name: null,
    agent_role: null,
    agent_output_kind: null,
    input_media_kind: fields.mediaKind,
    loop_member_ids: null,
  };
  return {
    id: fields.id,
    label: fields.label,
    position: fields.position,
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: uiMeta,
  };
}

function makeAgentNode(fields: {
  readonly id: NodeId;
  readonly label: string;
  readonly position: NodePosition;
  readonly cliBin: string;
  readonly promptTemplate: string;
  readonly outputGlobs: readonly string[];
  readonly turnId: string | null;
  readonly agentId: AgentId;
  readonly agentName: string;
  readonly agentRole: string;
  readonly outputKind: OutputKind;
}): FlowNode {
  const kind: NodeKind = {
    Harness: {
      cli_bin: fields.cliBin,
      args_template: ['--prompt', '{{prompt}}'],
      prompt_template: fields.promptTemplate,
      output_globs: [...fields.outputGlobs],
    },
  };
  const ports = createDefaultPortsForKind(kind);
  const uiMeta: FlowNodeUiMeta = {
    turn_id: fields.turnId,
    agent_id: fields.agentId,
    agent_name: fields.agentName,
    agent_role: fields.agentRole,
    agent_output_kind: fields.outputKind,
    input_media_kind: null,
    loop_member_ids: null,
  };
  return {
    id: fields.id,
    label: fields.label,
    position: fields.position,
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: uiMeta,
  };
}

function makeLoopNode(fields: {
  readonly id: NodeId;
  readonly label: string;
  readonly position: NodePosition;
  readonly turnId: string | null;
  readonly memberIds: readonly NodeId[];
  readonly policy: LoopPolicy;
}): FlowNode {
  const kind: NodeKind = {
    LoopController: {
      policy: fields.policy,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  const uiMeta: FlowNodeUiMeta = {
    turn_id: fields.turnId,
    agent_id: null,
    agent_name: null,
    agent_role: null,
    agent_output_kind: null,
    input_media_kind: null,
    loop_member_ids: [...fields.memberIds],
  };
  return {
    id: fields.id,
    label: fields.label,
    position: fields.position,
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: uiMeta,
  };
}

function makeEdge(fields: {
  readonly id: string;
  readonly sourceNode: NodeId;
  readonly sourcePort: PortId;
  readonly targetNode: NodeId;
  readonly targetPort: PortId;
  readonly kind: EdgeKind;
  readonly interaction: EdgeInteraction;
}): FlowEdge {
  return {
    id: fields.id,
    source_node: fields.sourceNode,
    source_port: fields.sourcePort,
    target_node: fields.targetNode,
    target_port: fields.targetPort,
    kind: fields.kind,
    interaction: fields.interaction,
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

export function createSoftwareFactoryTemplateFlow(
  repoPath?: string,
): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const codexBin = getHarnessClass('Codex').binaryName;
  const agyBin = getHarnessClass('Antigravity').binaryName;

  const turns: FlowTurnDef[] = [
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
      title: '4 Visual Assets',
      description: 'Nano Banana visual polish',
    },
    {
      id: 'turn_5_ship',
      order_index: 5,
      title: '5 Integration',
      description: 'Final docs and delivery',
    },
  ];

  const inputWorkspace = makeInputNode({
    id: 'input-workspace',
    label: 'Workspace',
    position: { x: 60, y: 160 },
    mediaKind: 'Workspace',
    value: makeWorkspaceValue(resolvedRepoPath),
    turnId: 'turn_1_spec',
  });

  const inputBrief = makeInputNode({
    id: 'input-brief',
    label: 'Product Brief',
    position: { x: 60, y: 400 },
    mediaKind: 'Text',
    value: {
      Text: 'Build the requested feature end-to-end with verified tests, visual polish, and concise operator docs.',
    },
    turnId: 'turn_1_spec',
  });

  const architect = makeAgentNode({
    id: 'agent-architect',
    label: 'Architect',
    position: { x: 420, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Clarify product brief and define crate/module boundaries in docs/architecture.md.',
    outputGlobs: ['docs/architecture.md'],
    turnId: 'turn_1_spec',
    agentId: 'agt_starter_architect',
    agentName: 'Architect',
    agentRole: 'System Architect',
    outputKind: 'Text',
  });

  const pm = makeAgentNode({
    id: 'agent-pm',
    label: 'PM',
    position: { x: 780, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Break the architecture spec into dependency-ordered Kanban cards (placeholder).',
    outputGlobs: ['docs/plan-cards.json'],
    turnId: 'turn_2_plan',
    agentId: 'agt_starter_pm',
    agentName: 'PM',
    agentRole: 'Product Manager',
    outputKind: 'Cards',
  });

  const devLoop = makeLoopNode({
    id: 'dev-loop',
    label: 'dev-loop',
    position: { x: 1120, y: 120 },
    turnId: 'turn_3_impl',
    memberIds: ['agent-backend-dev', 'agent-frontend-dev', 'agent-qa'],
    policy: createDefaultVerdictLoopPolicy(5),
  });

  const backendDev = makeAgentNode({
    id: 'agent-backend-dev',
    label: 'Backend Dev',
    position: { x: 1180, y: 240 },
    cliBin: codexBin,
    promptTemplate:
      'Implement backend contracts, domain logic, and persistence in an isolated git worktree.',
    outputGlobs: ['crates/**/*.rs', 'packages/domain/src/**/*.ts'],
    turnId: 'turn_3_impl',
    agentId: 'agt_starter_backend',
    agentName: 'Backend Dev',
    agentRole: 'Backend Engineer',
    outputKind: 'Code',
  });

  const frontendDev = makeAgentNode({
    id: 'agent-frontend-dev',
    label: 'Frontend Dev',
    position: { x: 1540, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Implement frontend views and wire them cleanly to Backend Dev contracts.',
    outputGlobs: ['packages/**/*.tsx', 'packages/**/*.ts'],
    turnId: 'turn_3_impl',
    agentId: 'agt_starter_frontend',
    agentName: 'Frontend Dev',
    agentRole: 'Frontend Engineer',
    outputKind: 'Code',
  });

  const qa = makeAgentNode({
    id: 'agent-qa',
    label: 'QA',
    position: { x: 1900, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Run workspace tests and linters; emit JSON verdict with /tests_passed.',
    outputGlobs: [],
    turnId: 'turn_3_impl',
    agentId: 'agt_starter_qa',
    agentName: 'QA',
    agentRole: 'Quality Assurance',
    outputKind: 'Verdict',
  });

  const artist = makeAgentNode({
    id: 'agent-artist',
    label: 'Nano Banana Artist',
    position: { x: 2340, y: 240 },
    cliBin: agyBin,
    promptTemplate:
      'Run /nano-banana to polish visual assets, icons, and 3D viewport props.',
    outputGlobs: ['assets/**/*.png', 'assets/**/*.webp', 'assets/**/*.glb'],
    turnId: 'turn_4_assets',
    agentId: 'agt_starter_artist',
    agentName: 'Nano Banana Artist',
    agentRole: 'Visual & Asset Artist',
    outputKind: 'Asset',
  });

  const writer = makeAgentNode({
    id: 'agent-writer',
    label: 'Technical Writer',
    position: { x: 2700, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Synthesize architecture, verification results, and asset inventory into docs/guide.md.',
    outputGlobs: ['docs/guide.md'],
    turnId: 'turn_5_ship',
    agentId: 'agt_starter_writer',
    agentName: 'Technical Writer',
    agentRole: 'Specs & Documentation Writer',
    outputKind: 'Text',
  });

  return {
    id: 'tpl-software-factory',
    name: 'Software Factory',
    description:
      'Multi-turn Software Factory graph with spec, planning cards, bounded Dev/QA implementation loop, Nano Banana visual polish, and integration docs.',
    nodes: [
      inputWorkspace,
      inputBrief,
      architect,
      pm,
      devLoop,
      backendDev,
      frontendDev,
      qa,
      artist,
      writer,
    ],
    edges: [
      makeEdge({
        id: 'edge-sf-ws-arch',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: architect.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-brief-arch',
        sourceNode: inputBrief.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: architect.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-arch-pm',
        sourceNode: architect.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: pm.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-pm-loop',
        sourceNode: pm.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        targetNode: devLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-ws-backend',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: backendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-ws-frontend',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: frontendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-ws-qa',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-loop-backend',
        sourceNode: devLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_CONTINUE,
        targetNode: backendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-loop-frontend',
        sourceNode: devLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_CONTINUE,
        targetNode: frontendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-backend-frontend-chat',
        sourceNode: backendDev.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: frontendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'Conversation',
      }),
      makeEdge({
        id: 'edge-sf-backend-qa',
        sourceNode: backendDev.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-frontend-qa',
        sourceNode: frontendDev.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-qa-loopback',
        sourceNode: qa.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        targetNode: devLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-loop-artist',
        sourceNode: devLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_EXIT,
        targetNode: artist.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-ws-artist',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: artist.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-artist-writer',
        sourceNode: artist.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: writer.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-sf-ws-writer',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: writer.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
    ],
    ui_meta: {
      is_template: true,
      template_badge: 'Multi-Turn Factory',
      turns,
    },
  };
}

export function createNanoBananaStudioTemplateFlow(
  repoPath?: string,
): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const agyBin = getHarnessClass('Antigravity').binaryName;

  const turns: FlowTurnDef[] = [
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
  ];

  const inputWorkspace = makeInputNode({
    id: 'input-workspace',
    label: 'Workspace',
    position: { x: 60, y: 140 },
    mediaKind: 'Workspace',
    value: makeWorkspaceValue(resolvedRepoPath),
    turnId: 'turn_1_brief',
  });

  const inputRefImage = makeInputNode({
    id: 'input-reference-image',
    label: 'Reference Image',
    position: { x: 60, y: 380 },
    mediaKind: 'Image',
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
    turnId: 'turn_1_brief',
  });

  const pm = makeAgentNode({
    id: 'agent-pm',
    label: 'PM',
    position: { x: 420, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Break the visual direction into asset cards and acceptance criteria.',
    outputGlobs: ['docs/asset-cards.json'],
    turnId: 'turn_1_brief',
    agentId: 'agt_starter_pm',
    agentName: 'PM',
    agentRole: 'Product Manager',
    outputKind: 'Cards',
  });

  const assetLoop = makeLoopNode({
    id: 'asset-loop',
    label: 'asset-loop',
    position: { x: 760, y: 120 },
    turnId: 'turn_2_studio',
    memberIds: ['agent-artist', 'agent-qa'],
    policy: createDefaultVerdictLoopPolicy(4),
  });

  const artist = makeAgentNode({
    id: 'agent-artist',
    label: 'Nano Banana Artist',
    position: { x: 820, y: 240 },
    cliBin: agyBin,
    promptTemplate:
      'Generate PNG, WebP, or GLB assets via /nano-banana matching the reference moodboard.',
    outputGlobs: ['assets/**/*.png', 'assets/**/*.webp', 'assets/**/*.glb'],
    turnId: 'turn_2_studio',
    agentId: 'agt_starter_artist',
    agentName: 'Nano Banana Artist',
    agentRole: 'Visual & Asset Artist',
    outputKind: 'Asset',
  });

  const qa = makeAgentNode({
    id: 'agent-qa',
    label: 'QA',
    position: { x: 1180, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Validate asset resolution, contrast, and MIME conformance; emit /tests_passed verdict.',
    outputGlobs: [],
    turnId: 'turn_2_studio',
    agentId: 'agt_starter_qa',
    agentName: 'QA',
    agentRole: 'Quality Assurance',
    outputKind: 'Verdict',
  });

  const frontendDev = makeAgentNode({
    id: 'agent-frontend-dev',
    label: 'Frontend Dev',
    position: { x: 1620, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Integrate verified visual assets into the application UI and scene components.',
    outputGlobs: ['packages/**/*.tsx'],
    turnId: 'turn_3_integrate',
    agentId: 'agt_starter_frontend',
    agentName: 'Frontend Dev',
    agentRole: 'Frontend Engineer',
    outputKind: 'Code',
  });

  return {
    id: 'tpl-nano-banana-studio',
    name: 'Nano Banana Asset Studio',
    description:
      'Reference-image driven asset creation loop powered by Antigravity Nano Banana, QA verification, and frontend integration.',
    nodes: [
      inputWorkspace,
      inputRefImage,
      pm,
      assetLoop,
      artist,
      qa,
      frontendDev,
    ],
    edges: [
      makeEdge({
        id: 'edge-nb-ws-pm',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: pm.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-ref-pm',
        sourceNode: inputRefImage.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: pm.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-pm-loop',
        sourceNode: pm.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        targetNode: assetLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-ws-artist',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: artist.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-ref-artist',
        sourceNode: inputRefImage.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: artist.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-loop-artist',
        sourceNode: assetLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_CONTINUE,
        targetNode: artist.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-ws-qa',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-artist-qa',
        sourceNode: artist.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-qa-loopback',
        sourceNode: qa.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        targetNode: assetLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-ws-frontend',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: frontendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-nb-loop-frontend',
        sourceNode: assetLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_EXIT,
        targetNode: frontendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
    ],
    ui_meta: {
      is_template: true,
      template_badge: 'Nano Banana Pipeline',
      turns,
    },
  };
}

export function createCodeVerificationLoopTemplateFlow(
  repoPath?: string,
): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';
  const claudeBin = getHarnessClass('ClaudeCode').binaryName;
  const codexBin = getHarnessClass('Codex').binaryName;

  const turns: FlowTurnDef[] = [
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
  ];

  const inputWorkspace = makeInputNode({
    id: 'input-workspace',
    label: 'Workspace',
    position: { x: 60, y: 140 },
    mediaKind: 'Workspace',
    value: makeWorkspaceValue(resolvedRepoPath),
    turnId: 'turn_1_design',
  });

  const inputCode = makeInputNode({
    id: 'input-code-snippet',
    label: 'Code Snippet',
    position: { x: 60, y: 380 },
    mediaKind: 'Code',
    value: {
      Text: 'pub fn evaluate_loop_break(ctx: &ExecutionContext) -> Option<BreakReason> {\n  None\n}',
    },
    turnId: 'turn_1_design',
  });

  const architect = makeAgentNode({
    id: 'agent-architect',
    label: 'Architect',
    position: { x: 420, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Review the input code snippet and write strict boundary specifications.',
    outputGlobs: ['docs/architecture.md'],
    turnId: 'turn_1_design',
    agentId: 'agt_starter_architect',
    agentName: 'Architect',
    agentRole: 'System Architect',
    outputKind: 'Text',
  });

  const verifyLoop = makeLoopNode({
    id: 'verify-loop',
    label: 'verify-loop',
    position: { x: 760, y: 120 },
    turnId: 'turn_2_verify',
    memberIds: ['agent-backend-dev', 'agent-qa'],
    policy: createDefaultVerdictLoopPolicy(5),
  });

  const backendDev = makeAgentNode({
    id: 'agent-backend-dev',
    label: 'Backend Dev',
    position: { x: 820, y: 240 },
    cliBin: codexBin,
    promptTemplate:
      'Implement the specified module changes and unit tests cleanly.',
    outputGlobs: ['crates/**/*.rs'],
    turnId: 'turn_2_verify',
    agentId: 'agt_starter_backend',
    agentName: 'Backend Dev',
    agentRole: 'Backend Engineer',
    outputKind: 'Code',
  });

  const qa = makeAgentNode({
    id: 'agent-qa',
    label: 'QA',
    position: { x: 1180, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Execute `cargo test --workspace` and emit JSON /tests_passed verdict.',
    outputGlobs: [],
    turnId: 'turn_2_verify',
    agentId: 'agt_starter_qa',
    agentName: 'QA',
    agentRole: 'Quality Assurance',
    outputKind: 'Verdict',
  });

  const writer = makeAgentNode({
    id: 'agent-writer',
    label: 'Technical Writer',
    position: { x: 1620, y: 240 },
    cliBin: claudeBin,
    promptTemplate:
      'Summarize verified code changes and test evidence into docs/guide.md.',
    outputGlobs: ['docs/guide.md'],
    turnId: 'turn_3_docs',
    agentId: 'agt_starter_writer',
    agentName: 'Technical Writer',
    agentRole: 'Specs & Documentation Writer',
    outputKind: 'Text',
  });

  return {
    id: 'tpl-code-verification-loop',
    name: 'Code Verification Loop',
    description:
      'Architecture-guided code refinement loop combining Backend Dev and QA verdict checks before technical documentation.',
    nodes: [
      inputWorkspace,
      inputCode,
      architect,
      verifyLoop,
      backendDev,
      qa,
      writer,
    ],
    edges: [
      makeEdge({
        id: 'edge-cv-ws-arch',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: architect.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-code-arch',
        sourceNode: inputCode.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: architect.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-arch-loop',
        sourceNode: architect.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: verifyLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_IN,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-ws-backend',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: backendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-loop-backend',
        sourceNode: verifyLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_CONTINUE,
        targetNode: backendDev.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-ws-qa',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-backend-qa',
        sourceNode: backendDev.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        targetNode: qa.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-qa-loopback',
        sourceNode: qa.id,
        sourcePort: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        targetNode: verifyLoop.id,
        targetPort: CANONICAL_PORTS.LOOP_FEEDBACK,
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-ws-writer',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: writer.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cv-loop-writer',
        sourceNode: verifyLoop.id,
        sourcePort: CANONICAL_PORTS.LOOP_EXIT,
        targetNode: writer.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
    ],
    ui_meta: {
      is_template: true,
      template_badge: 'Bounded Code Loop',
      turns,
    },
  };
}

export function createDirectCliHarnessTemplateFlow(
  repoPath?: string,
): FlowGraph {
  const resolvedRepoPath = repoPath ?? '.';
  const agyBin = getHarnessClass('Antigravity').binaryName;

  const turns: FlowTurnDef[] = [
    {
      id: 'turn_1_exec',
      order_index: 1,
      title: '1 Execute',
      description: 'Run raw Antigravity CLI harness directly against workspace',
    },
  ];

  const inputWorkspace = makeInputNode({
    id: 'input-workspace',
    label: 'Workspace',
    position: { x: 80, y: 140 },
    mediaKind: 'Workspace',
    value: makeWorkspaceValue(resolvedRepoPath),
    turnId: 'turn_1_exec',
  });

  const inputPrompt = makeInputNode({
    id: 'input-prompt',
    label: 'Prompt',
    position: { x: 80, y: 360 },
    mediaKind: 'Text',
    value: {
      Text: 'Inspect the repository and execute the requested task directly.',
    },
    turnId: 'turn_1_exec',
  });

  const antigravity = makeAgentNode({
    id: 'agent-antigravity',
    label: 'Antigravity',
    position: { x: 460, y: 240 },
    cliBin: agyBin,
    promptTemplate: '{{prompt}}',
    outputGlobs: [],
    turnId: 'turn_1_exec',
    agentId: 'agt_cli_antigravity',
    agentName: 'Antigravity',
    agentRole: 'CLI Harness',
    outputKind: 'Any',
  });

  return {
    id: 'tpl-direct-cli-harness',
    name: 'Direct CLI Harness',
    description:
      'Minimal Workspace + Prompt graph invoking the raw Antigravity CLI harness directly.',
    nodes: [inputWorkspace, inputPrompt, antigravity],
    edges: [
      makeEdge({
        id: 'edge-cli-ws-agy',
        sourceNode: inputWorkspace.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: antigravity.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
      makeEdge({
        id: 'edge-cli-prompt-agy',
        sourceNode: inputPrompt.id,
        sourcePort: CANONICAL_PORTS.INPUT_OUT,
        targetNode: antigravity.id,
        targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      }),
    ],
    ui_meta: {
      is_template: true,
      template_badge: 'Raw CLI',
      turns,
    },
  };
}

export function listBuiltInFlowGraphTemplates(
  repoPath?: string,
): readonly FlowGraph[] {
  return [
    createSoftwareFactoryTemplateFlow(repoPath),
    createNanoBananaStudioTemplateFlow(repoPath),
    createCodeVerificationLoopTemplateFlow(repoPath),
    createDirectCliHarnessTemplateFlow(repoPath),
  ];
}

export function instantiateFlowFromTemplate(
  template: FlowGraph,
  customName?: string,
): FlowGraph {
  const trimmedName = customName?.trim() ?? '';
  const name = trimmedName.length > 0 ? trimmedName : template.name;
  const turns =
    template.ui_meta !== undefined && template.ui_meta !== null
      ? template.ui_meta.turns.map((turn) => ({ ...turn }))
      : [];
  const badge = template.ui_meta?.template_badge ?? null;

  return {
    id: `flow-${nextUniqueSuffix()}`,
    name,
    description: template.description,
    nodes: template.nodes.map((node) => ({
      ...node,
      position: { ...node.position },
      inputs: node.inputs.map((port) => ({ ...port })),
      outputs: node.outputs.map((port) => ({ ...port })),
      ...(node.ui_meta !== undefined && node.ui_meta !== null
        ? {
            ui_meta: {
              ...node.ui_meta,
              loop_member_ids:
                node.ui_meta.loop_member_ids !== undefined &&
                node.ui_meta.loop_member_ids !== null
                  ? [...node.ui_meta.loop_member_ids]
                  : null,
            },
          }
        : {}),
    })),
    edges: template.edges.map((edge) => ({ ...edge })),
    ui_meta: {
      turns,
      is_template: false,
      template_badge: badge,
    },
  };
}

export function createBlankTurnAwareFlow(name?: string): FlowGraph {
  const trimmedName = name?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : 'Untitled Flow';
  const starterTurns: FlowTurnDef[] = [
    {
      id: 'turn_1_plan',
      order_index: 1,
      title: '1 Plan',
      description: 'Gather workspace inputs and plan execution',
    },
    {
      id: 'turn_2_execute',
      order_index: 2,
      title: '2 Execute',
      description: 'Run agents and produce deliverables',
    },
  ];
  const workspaceNode = makeInputNode({
    id: 'input-workspace',
    label: 'Workspace',
    position: { x: 80, y: 200 },
    mediaKind: 'Workspace',
    value: makeWorkspaceValue('.'),
    turnId: 'turn_1_plan',
  });

  return {
    id: `flow-${nextUniqueSuffix()}`,
    name: resolvedName,
    description: 'Custom turn-aware flow graph.',
    nodes: [workspaceNode],
    edges: [],
    ui_meta: {
      turns: starterTurns,
      is_template: false,
      template_badge: null,
    },
  };
}
