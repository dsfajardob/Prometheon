import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  FlowGateRole,
  FlowNode,
  FlowNodeUiMeta,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  NodeRuntimeState,
  OutputKind,
  PortSchema,
} from '@prometheon/contracts';
import { Button, NodeStatusBadge } from '@prometheon/ui';
import { Handle, Position } from '@xyflow/react';
import { ArrowLeftRight, Play, Terminal, User } from 'lucide-react';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell } from './NodeCardShell';

const HARNESS_ACCENT_CLASS: string =
  'border-status-running/35 bg-status-running/12 text-status-running';

const EDITOR_INPUT_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

const EDITOR_MONO_TEXTAREA_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

interface HarnessProfilePreset {
  readonly id: string;
  readonly label: string;
  readonly cliBin: string;
  readonly defaultArgs: readonly string[];
}

const HARNESS_PROFILE_PRESETS: readonly HarnessProfilePreset[] = [
  {
    id: 'claude',
    label: 'claude',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
  },
  {
    id: 'codex',
    label: 'codex',
    cliBin: 'codex',
    defaultArgs: ['exec', '{{prompt}}'],
  },
  {
    id: 'agy',
    label: 'agy',
    cliBin: 'agy',
    defaultArgs: ['--prompt', '{{prompt}}'],
  },
  {
    id: 'pi',
    label: 'pi',
    cliBin: 'pi',
    defaultArgs: ['--prompt', '{{prompt}}'],
  },
  {
    id: 'opencode',
    label: 'opencode',
    cliBin: 'opencode',
    defaultArgs: ['run', '{{prompt}}'],
  },
  {
    id: 'hermes',
    label: 'hermes',
    cliBin: 'hermes',
    defaultArgs: ['--prompt', '{{prompt}}'],
  },
  {
    id: 'fake-harness',
    label: 'fake-harness',
    cliBin: 'fake-harness',
    defaultArgs: ['--prompt', '{{prompt}}'],
  },
];

interface AgentNodeRolePreset {
  readonly id: string;
  readonly label: string;
  readonly role: string;
  readonly cliBin: string;
  readonly defaultArgs: readonly string[];
  readonly outputKind: OutputKind;
}

const AGENT_NODE_ROLE_PRESETS: readonly AgentNodeRolePreset[] = [
  {
    id: 'raw-antigravity',
    label: 'Antigravity',
    role: 'Raw Antigravity CLI',
    cliBin: 'agy',
    defaultArgs: ['--prompt', '{{prompt}}'],
    outputKind: 'Any',
  },
  {
    id: 'raw-claude-code',
    label: 'Claude Code',
    role: 'Raw Claude Code CLI',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Any',
  },
  {
    id: 'raw-codex',
    label: 'Codex',
    role: 'Raw Codex CLI',
    cliBin: 'codex',
    defaultArgs: ['exec', '{{prompt}}'],
    outputKind: 'Any',
  },
  {
    id: 'raw-pi',
    label: 'Pi',
    role: 'Raw Pi CLI',
    cliBin: 'pi',
    defaultArgs: ['--prompt', '{{prompt}}'],
    outputKind: 'Any',
  },
  {
    id: 'raw-opencode',
    label: 'OpenCode',
    role: 'Raw OpenCode CLI',
    cliBin: 'opencode',
    defaultArgs: ['run', '{{prompt}}'],
    outputKind: 'Any',
  },
  {
    id: 'dev-backend',
    label: 'Backend Engineer',
    role: 'Backend Engineer',
    cliBin: 'codex',
    defaultArgs: ['exec', '{{prompt}}'],
    outputKind: 'Code',
  },
  {
    id: 'dev-frontend',
    label: 'Frontend Engineer',
    role: 'Frontend Engineer',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Code',
  },
  {
    id: 'dev-systems',
    label: 'Systems Engineer',
    role: 'Systems Engineer',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Code',
  },
  {
    id: 'nano-banana-artist',
    label: 'Nano Banana Artist',
    role: 'Visual & Asset Artist',
    cliBin: 'agy',
    defaultArgs: ['--nano-banana', '--prompt', '{{prompt}}'],
    outputKind: 'Asset',
  },
  {
    id: 'pm',
    label: 'PM',
    role: 'Product Manager',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Cards',
  },
  {
    id: 'qa',
    label: 'QA',
    role: 'QA Reviewer',
    cliBin: 'codex',
    defaultArgs: ['exec', '{{prompt}}'],
    outputKind: 'Verdict',
  },
  {
    id: 'architect',
    label: 'Architect',
    role: 'Principal Architect',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Text',
  },
  {
    id: 'deep-researcher',
    label: 'Deep Researcher',
    role: 'Deep Researcher',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Text',
  },
  {
    id: 'technical-writer',
    label: 'Technical Writer',
    role: 'Technical Writer',
    cliBin: 'claude',
    defaultArgs: ['--print', '{{prompt}}'],
    outputKind: 'Text',
  },
];

interface ProfilePresentation {
  readonly label: string;
}

function extractBinaryBasename(cliBin: string): string {
  const trimmed = cliBin.trim();
  if (trimmed.length === 0) {
    return '';
  }
  const segments = trimmed.split(/[\\/]/).filter((part) => part.length > 0);
  const last = segments[segments.length - 1];
  return last ?? trimmed;
}

function classifyCliProfile(cliBin: string): ProfilePresentation {
  const basename = extractBinaryBasename(cliBin);
  if (basename.length === 0) {
    return { label: 'unset binary' };
  }

  const lower = basename.toLowerCase();
  const stem = lower.replace(/\.(sh|exe|cmd|bat|mjs|js|py)$/, '');

  if (
    stem === 'claude' ||
    stem === 'codex' ||
    stem === 'agy' ||
    stem === 'pi' ||
    stem === 'opencode' ||
    stem === 'hermes'
  ) {
    return { label: stem };
  }

  if (lower.includes('fake') || lower.includes('fixture')) {
    return { label: basename };
  }

  return { label: `custom: ${basename}` };
}

function parseOutputKind(raw: string): OutputKind | null {
  switch (raw) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return raw;
    default:
      return null;
  }
}

function parseGateRole(raw: string): FlowGateRole | null {
  switch (raw) {
    case 'AutoDecision':
    case 'LoopRouter':
    case 'HumanReview':
      return raw;
    default:
      return null;
  }
}

function truncatePrompt(prompt: string, maxLength: number): string {
  const normalized = prompt.replace(/\s+/g, ' ').trim();
  if (normalized.length === 0) {
    return 'No prompt template configured.';
  }
  if (normalized.length <= maxLength) {
    return normalized;
  }
  return `${normalized.slice(0, Math.max(0, maxLength - 1))}…`;
}

function parseArgsLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

function parseGlobList(text: string): string[] {
  return text
    .split(/[\r\n,]+/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

function stringArraysEqual(
  left: readonly string[],
  right: readonly string[],
): boolean {
  if (left.length !== right.length) {
    return false;
  }
  return left.every((value, index) => value === right[index]);
}

function getAgentRoleAccentClass(node: FlowNode): string {
  const combined = `${node.ui_meta?.agent_role ?? ''} ${node.label}`.toLowerCase();
  if (/\bpm\b/.test(combined) || combined.includes('product')) {
    return 'border-status-accent/35 bg-status-accent/12 text-status-accent';
  }
  if (
    /\bqa\b/.test(combined) ||
    combined.includes('review') ||
    combined.includes('test')
  ) {
    return 'border-status-success/35 bg-status-success/12 text-status-success';
  }
  if (
    /\bart\b/.test(combined) ||
    combined.includes('artist') ||
    combined.includes('banana') ||
    combined.includes('design')
  ) {
    return 'border-status-warning/35 bg-status-warning/12 text-status-warning';
  }
  if (
    combined.includes('backend') ||
    combined.includes('frontend') ||
    /\bdev\b/.test(combined) ||
    combined.includes('engineer')
  ) {
    return 'border-status-running/35 bg-status-running/12 text-status-running';
  }
  return HARNESS_ACCENT_CLASS;
}

interface GateVariantCardProps {
  readonly node: FlowNode;
  readonly gateRole: FlowGateRole;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSchema[];
  readonly outputs: readonly PortSchema[];
  readonly outputKind: OutputKind;
  readonly turnId: string;
}

function renderGateHandles(
  nodeId: NodeId,
  side: 'in' | 'out',
  ports: readonly PortSchema[],
  topClass: string,
): ReactElement | null {
  if (ports.length === 0) {
    return null;
  }
  const isInput = side === 'in';
  return (
    <div
      className={joinClassNames(
        'pointer-events-none absolute z-10 flex -translate-y-1/2 flex-col gap-0.5',
        topClass,
        isInput ? 'left-0' : 'right-0',
      )}
    >
      {ports.map((port) => {
        const portTitle = `${port.label} (${port.data_type})`;
        return (
          <div
            key={port.id}
            data-testid={
              isInput ? `port-row-in-${port.id}` : `port-row-out-${port.id}`
            }
            className="relative flex h-3.5 w-3.5 items-center justify-center"
          >
            <Handle
              type={isInput ? 'target' : 'source'}
              position={isInput ? Position.Left : Position.Right}
              id={port.id}
              title={portTitle}
              data-port-type={port.data_type}
              data-port-direction={isInput ? 'Input' : 'Output'}
              data-port-node-id={nodeId}
              data-port-id={port.id}
              {...(port.is_loop_feedback ? { 'data-port-feedback': 'true' } : {})}
              className="prometheon-port-handle !pointer-events-auto"
            />
            <span className="sr-only">{portTitle}</span>
          </div>
        );
      })}
    </div>
  );
}

function GateVariantCard(props: GateVariantCardProps): ReactElement {
  const {
    node,
    gateRole,
    selected,
    runtime,
    inputs,
    outputs,
    outputKind,
    turnId,
  } = props;
  const outputStyle = getOutputKindBadgeStyle(outputKind);
  const trimmedAgentId = node.ui_meta?.agent_id?.trim() ?? '';

  let wrapperClass: string;
  let handleTopClass: string;
  let gateContent: ReactElement;

  switch (gateRole) {
    case 'AutoDecision': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'select cards · auto';
      wrapperClass = 'w-[132px] flex flex-col items-center gap-1.5';
      handleTopClass = 'top-[20px]';
      gateContent = (
        <div className="flex w-full flex-col items-center gap-1.5 text-center">
          <div className="flex h-[40px] w-full items-center justify-center">
            <span
              aria-hidden="true"
              data-selected={selected ? 'true' : 'false'}
              className={joinClassNames(
                'prometheon-node-card flex h-[34px] w-[34px] rotate-45 items-center justify-center rounded-md border bg-card transition-[border-color,box-shadow,background-color]',
                selected
                  ? 'border-primary'
                  : runtime?.status === 'Succeeded'
                    ? 'border-status-success/55'
                    : runtime?.status === 'Running'
                      ? 'border-status-running'
                      : runtime?.status === 'RolledBack'
                        ? 'border-status-warning/60'
                        : runtime?.status === 'Failed'
                          ? 'border-status-error/65'
                          : 'border-border hover:border-border-strong',
              )}
            >
              <span
                className={joinClassNames(
                  '-rotate-45 text-[10px] leading-none',
                  runtime?.status === 'Succeeded'
                    ? 'text-status-success'
                    : 'text-muted-foreground',
                )}
              >
                {runtime?.status === 'Succeeded' ? '✓' : ''}
              </span>
            </span>
          </div>
          <span
            title={displayLabel}
            className="max-w-full truncate text-[10px] font-medium leading-tight text-muted-foreground"
          >
            {displayLabel}
          </span>
          <span data-testid="agent-node-gate-badge" className="sr-only">
            ◇ auto
          </span>
        </div>
      );
      break;
    }
    case 'LoopRouter': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'Router';
      wrapperClass = joinClassNames(
        'prometheon-node-card w-[124px] rounded-lg border bg-card px-2.5 py-1.5 text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected ? 'border-primary' : 'border-border hover:border-border-strong',
      );
      handleTopClass = 'top-1/2';
      gateContent = (
        <div className="flex min-w-0 items-center justify-center gap-1.5">
          <ArrowLeftRight
            className="h-3 w-3 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <Play
            className="h-2.5 w-2.5 shrink-0 text-card-foreground"
            aria-hidden="true"
          />
          <span
            data-testid="agent-node-gate-badge"
            className="truncate text-[11px] font-semibold leading-4 text-card-foreground"
          >
            <span className="sr-only">⇄ ▷ </span>
            {displayLabel}
          </span>
        </div>
      );
      break;
    }
    case 'HumanReview': {
      const displayLabel =
        node.label.trim().length > 0 ? node.label : 'You · auto';
      const roleSubline = node.ui_meta?.agent_role?.trim() ?? '';
      const sublineText =
        roleSubline.length > 0
          ? roleSubline
          : displayLabel === 'You · auto'
            ? 'Human review gate'
            : 'You · auto';
      wrapperClass = joinClassNames(
        'prometheon-node-card w-[184px] rounded-lg border bg-card px-3 py-2 text-card-foreground transition-[border-color,box-shadow,background-color]',
        selected
          ? 'border-primary'
          : 'border-status-warning/45 hover:border-status-warning/70',
      );
      handleTopClass = 'top-1/2';
      gateContent = (
        <div className="space-y-0.5">
          <div className="flex min-w-0 items-center justify-between gap-1.5">
            <div className="flex min-w-0 items-center gap-1.5">
              <span
                aria-hidden="true"
                className="flex h-4 w-4 shrink-0 items-center justify-center rounded bg-status-warning/12 text-status-warning"
              >
                <User className="h-3 w-3" aria-hidden="true" />
              </span>
              <span
                data-testid="agent-node-gate-badge"
                className="truncate text-xs font-medium leading-4 text-card-foreground"
              >
                {displayLabel}
                {displayLabel !== 'You · auto' ? (
                  <span className="sr-only"> (You · auto)</span>
                ) : null}
              </span>
            </div>
            {runtime?.status === 'Succeeded' ? (
              <span
                aria-hidden="true"
                className="shrink-0 text-[11px] font-semibold leading-none text-status-success"
              >
                ✓
              </span>
            ) : null}
          </div>
          <p className="truncate pl-5.5 text-[10px] leading-4 text-muted-foreground">
            {sublineText}
          </p>
        </div>
      );
      break;
    }
    default:
      return gateRole satisfies never;
  }

  return (
    <div
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-gate-role={gateRole}
      data-testid={`node-card-${node.id}`}
      {...(trimmedAgentId.length > 0 ? { 'data-agent-id': trimmedAgentId } : {})}
      className={joinClassNames('relative text-card-foreground', wrapperClass)}
    >
      {renderGateHandles(node.id, 'in', inputs, handleTopClass)}
      {renderGateHandles(node.id, 'out', outputs, handleTopClass)}

      {gateContent}

      <div className="sr-only">
        <span data-testid="agent-node-output-kind">
          <span className="sr-only">Output: </span>
          {outputStyle.label}
        </span>
        {turnId.length > 0 ? (
          <span data-testid="agent-node-turn-badge">{`Step: ${turnId}`}</span>
        ) : null}
        {runtime !== undefined ? (
          <NodeStatusBadge
            status={runtime.status}
            testId={`node-status-${node.id}`}
          />
        ) : null}
      </div>
    </div>
  );
}

function HarnessNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime, footerSlot } = props;
  const ports = harnessNodePlugin.getPorts(node);

  if (!('Harness' in node.kind)) {
    return (
      <NodeCardShell
        nodeId={node.id}
        title={node.label}
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass={HARNESS_ACCENT_CLASS}
        icon={<Terminal className="h-3 w-3" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        agentId={node.ui_meta?.agent_id}
      >
        <p className="text-status-error">
          Mismatched node kind for Agent plugin.
        </p>
      </NodeCardShell>
    );
  }

  const harness = node.kind.Harness;
  const profile = classifyCliProfile(harness.cli_bin);
  const globCount = harness.output_globs.length;
  const globLabel =
    globCount === 1 ? '1 output glob' : `${String(globCount)} output globs`;

  const turnId = node.ui_meta?.turn_id?.trim() ?? '';
  const agentRole = node.ui_meta?.agent_role?.trim() ?? '';
  const roleLabel = agentRole.length > 0 ? agentRole : 'CLI Harness';
  const subtitle = `${profile.label} · ${roleLabel}`;
  const outputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
  const outputStyle = getOutputKindBadgeStyle(outputKind);
  const gateRole = node.ui_meta?.gate_role ?? null;

  if (gateRole !== null) {
    return (
      <GateVariantCard
        node={node}
        gateRole={gateRole}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
        outputKind={outputKind}
        turnId={turnId}
      />
    );
  }

  return (
    <NodeCardShell
      nodeId={node.id}
      title={node.label}
      kindLabel="Agent"
      kindBadgeTone="info"
      accentClass={getAgentRoleAccentClass(node)}
      icon={<Terminal className="h-3 w-3" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
      widthClass="w-[212px]"
      minHeightClass="min-h-[82px]"
      agentId={node.ui_meta?.agent_id}
      headerRight={
        <span
          title={`Produces ${outputStyle.label}`}
          className="font-mono text-[10px] font-medium leading-none text-muted-foreground"
        >
          {`→ ${outputStyle.label}`}
        </span>
      }
      footerSlot={footerSlot}
    >
      <div className="space-y-0.5">
        <div className="flex min-w-0 items-center justify-between gap-1.5 text-[10px] leading-3.5 text-muted-foreground">
          <span
            data-testid={`agent-node-subtitle-${node.id}`}
            title={subtitle}
            className="min-w-0 truncate"
          >
            {roleLabel}
          </span>
          <span
            data-testid={`harness-profile-${node.id}`}
            className="shrink-0 font-mono text-[9.5px] text-muted-foreground/85"
          >
            {profile.label}
          </span>
        </div>

        {runtime === undefined ? (
          <p
            data-testid={`harness-prompt-preview-${node.id}`}
            title={harness.prompt_template}
            className="line-clamp-1 text-[10px] leading-3.5 text-card-foreground/75"
          >
            {truncatePrompt(harness.prompt_template, 72)}
          </p>
        ) : null}

        <div className="sr-only">
          <span data-testid="agent-node-output-kind">
            {`Output: ${outputStyle.label}`}
          </span>
          {turnId.length > 0 ? (
            <span data-testid="agent-node-turn-badge">{`Step: ${turnId}`}</span>
          ) : null}
          <span data-testid={`harness-globs-${node.id}`}>{globLabel}</span>
        </div>
      </div>
    </NodeCardShell>
  );
}

function HarnessNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;
  const harness = 'Harness' in node.kind ? node.kind.Harness : null;

  const incomingArgsKey = harness !== null ? harness.args_template.join('\0') : '';
  const incomingGlobsKey = harness !== null ? harness.output_globs.join('\0') : '';

  const [trackedNodeId, setTrackedNodeId] = useState<NodeId>(node.id);
  const [lastPropArgsKey, setLastPropArgsKey] = useState<string>(incomingArgsKey);
  const [lastPropGlobsKey, setLastPropGlobsKey] =
    useState<string>(incomingGlobsKey);
  const [argsText, setArgsText] = useState<string>(() =>
    harness !== null ? harness.args_template.join('\n') : '',
  );
  const [globsText, setGlobsText] = useState<string>(() =>
    harness !== null ? harness.output_globs.join('\n') : '',
  );

  if (trackedNodeId !== node.id) {
    setTrackedNodeId(node.id);
    setLastPropArgsKey(incomingArgsKey);
    setLastPropGlobsKey(incomingGlobsKey);
    setArgsText(harness !== null ? harness.args_template.join('\n') : '');
    setGlobsText(harness !== null ? harness.output_globs.join('\n') : '');
  } else if (harness !== null) {
    if (incomingArgsKey !== lastPropArgsKey) {
      setLastPropArgsKey(incomingArgsKey);
      if (!stringArraysEqual(parseArgsLines(argsText), harness.args_template)) {
        setArgsText(harness.args_template.join('\n'));
      }
    }
    if (incomingGlobsKey !== lastPropGlobsKey) {
      setLastPropGlobsKey(incomingGlobsKey);
      if (!stringArraysEqual(parseGlobList(globsText), harness.output_globs)) {
        setGlobsText(harness.output_globs.join('\n'));
      }
    }
  }

  if (harness === null) {
    return (
      <p className="text-xs text-status-error">
        Mismatched node kind for Agent config editor.
      </p>
    );
  }

  const currentHarness = harness;
  const currentBasename = extractBinaryBasename(currentHarness.cli_bin).toLowerCase();
  const currentOutputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
  const currentTurnId: string = node.ui_meta?.turn_id ?? '';
  const currentRoleName: string = node.ui_meta?.agent_role ?? '';
  const currentGateRole: FlowGateRole | '' = node.ui_meta?.gate_role ?? '';

  function emitHarnessUpdate(
    patch: Partial<{
      readonly label: string;
      readonly cli_bin: string;
      readonly args_template: string[];
      readonly prompt_template: string;
      readonly output_globs: string[];
      readonly ui_meta: FlowNodeUiMeta;
    }>,
  ): void {
    const nextKind: NodeKind = {
      Harness: {
        cli_bin: patch.cli_bin ?? currentHarness.cli_bin,
        args_template: patch.args_template ?? currentHarness.args_template,
        prompt_template:
          patch.prompt_template ?? currentHarness.prompt_template,
        output_globs: patch.output_globs ?? currentHarness.output_globs,
      },
    };
    const nextUiMeta = patch.ui_meta ?? node.ui_meta;
    onChange({
      ...node,
      label: patch.label ?? node.label,
      kind: nextKind,
      ...(nextUiMeta !== undefined && nextUiMeta !== null
        ? { ui_meta: nextUiMeta }
        : {}),
    });
  }

  function updateUiMeta(patch: Partial<FlowNodeUiMeta>): void {
    const nextUiMeta: FlowNodeUiMeta = {
      ...(node.ui_meta ?? {}),
      ...patch,
    };
    emitHarnessUpdate({ ui_meta: nextUiMeta });
  }

  function applyRolePreset(preset: AgentNodeRolePreset): void {
    const nextArgs = [...preset.defaultArgs];
    setArgsText(nextArgs.join('\n'));
    const nextUiMeta: FlowNodeUiMeta = {
      ...(node.ui_meta ?? {}),
      agent_name: preset.label,
      agent_role: preset.role,
      agent_output_kind: preset.outputKind,
    };
    emitHarnessUpdate({
      label: preset.label,
      cli_bin: preset.cliBin,
      args_template: nextArgs,
      ui_meta: nextUiMeta,
    });
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        <label
          htmlFor={`harness-label-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Node Label
        </label>
        <input
          id={`harness-label-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event) => {
            onChange({
              ...node,
              label: event.target.value,
            });
          }}
          className={EDITOR_INPUT_CLASS}
        />
      </div>

      {/* Agent Preset / Role Quick Selector */}
      <div className="space-y-1.5">
        <span className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
          Agent Preset / Role
        </span>
        <div className="flex flex-wrap gap-1.5">
          {AGENT_NODE_ROLE_PRESETS.map((preset) => {
            const isActive =
              currentRoleName === preset.role &&
              currentBasename === preset.cliBin.toLowerCase() &&
              currentOutputKind === preset.outputKind;
            return (
              <button
                key={preset.id}
                type="button"
                data-testid={`agent-node-preset-${preset.id}`}
                onClick={() => {
                  applyRolePreset(preset);
                }}
                className={joinClassNames(
                  'inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors',
                  isActive
                    ? 'border-primary bg-primary/12 text-primary'
                    : 'border-border bg-card text-foreground hover:border-border-strong hover:bg-accent',
                )}
              >
                <span>{preset.label}</span>
                <span className="font-mono text-[10px] text-muted-foreground">
                  {preset.outputKind}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Output Type & Turn Assignment */}
      <div className="grid grid-cols-2 gap-2.5">
        <div className="space-y-1">
          <label
            htmlFor={`agent-node-output-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
          >
            Output Type
          </label>
          <select
            id={`agent-node-output-${node.id}`}
            data-testid="agent-node-output-select"
            value={currentOutputKind}
            onChange={(event) => {
              const parsed = parseOutputKind(event.target.value);
              if (parsed !== null) {
                updateUiMeta({ agent_output_kind: parsed });
              }
            }}
            className={EDITOR_INPUT_CLASS}
          >
            {ALL_OUTPUT_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {kind}
              </option>
            ))}
          </select>
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`agent-node-turn-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
          >
            Turn ID
          </label>
          <input
            id={`agent-node-turn-${node.id}`}
            data-testid="agent-node-turn-input"
            type="text"
            value={currentTurnId}
            onChange={(event) => {
              const nextVal = event.target.value;
              updateUiMeta({
                turn_id: nextVal.trim().length > 0 ? nextVal : null,
              });
            }}
            placeholder="e.g. turn-1"
            className={joinClassNames(EDITOR_INPUT_CLASS, 'font-mono')}
          />
        </div>
      </div>

      {/* Gate Role Selector */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-gate-role-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Gate Role
        </label>
        <select
          id={`agent-node-gate-role-${node.id}`}
          data-testid="agent-node-gate-role-select"
          value={currentGateRole}
          onChange={(event) => {
            const parsed = parseGateRole(event.target.value);
            updateUiMeta({ gate_role: parsed });
          }}
          className={EDITOR_INPUT_CLASS}
        >
          <option value="">None (Standard Agent)</option>
          <option value="AutoDecision">AutoDecision</option>
          <option value="LoopRouter">LoopRouter</option>
          <option value="HumanReview">HumanReview</option>
        </select>
      </div>

      {/* Can Talk To (Consult Peers) */}
      <div className="space-y-1">
        <label
          htmlFor={`agent-node-consults-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Can Talk To (Consult Agents)
        </label>
        <input
          id={`agent-node-consults-${node.id}`}
          data-testid="agent-node-consults-input"
          type="text"
          value={(node.ui_meta?.consult_agent_names ?? []).join(', ')}
          onChange={(event) => {
            const parsed = event.target.value
              .split(',')
              .map((entry) => entry.trim())
              .filter((entry) => entry.length > 0);
            updateUiMeta({
              consult_agent_names: parsed.length > 0 ? parsed : null,
            });
          }}
          placeholder="e.g. Architect, Backend Dev"
          className={EDITOR_INPUT_CLASS}
        />
        <p className="text-[11px] text-muted-foreground">
          Peers this agent may consult ad-hoc without transferring turn ownership.
        </p>
      </div>

      <div className="space-y-1.5">
        <span className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
          CLI Profile Preset
        </span>
        <div className="flex flex-wrap gap-1.5">
          {HARNESS_PROFILE_PRESETS.map((preset) => {
            const isActive =
              currentBasename === preset.cliBin.toLowerCase() ||
              currentHarness.cli_bin.trim() === preset.cliBin;
            return (
              <Button
                key={preset.id}
                size="sm"
                variant={isActive ? 'primary' : 'secondary'}
                testId={`harness-preset-${preset.id}`}
                onClick={() => {
                  const nextArgs =
                    currentHarness.args_template.length > 0
                      ? currentHarness.args_template
                      : [...preset.defaultArgs];
                  if (currentHarness.args_template.length === 0) {
                    setArgsText(nextArgs.join('\n'));
                  }
                  emitHarnessUpdate({
                    cli_bin: preset.cliBin,
                    args_template: nextArgs,
                  });
                }}
              >
                {preset.label}
              </Button>
            );
          })}
        </div>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-cli-bin-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          CLI Binary
        </label>
        <input
          id={`harness-cli-bin-${node.id}`}
          type="text"
          value={currentHarness.cli_bin}
          onChange={(event) => {
            emitHarnessUpdate({ cli_bin: event.target.value });
          }}
          placeholder="claude"
          className={joinClassNames(EDITOR_INPUT_CLASS, 'font-mono')}
        />
        <p className="text-[11px] text-muted-foreground">
          Inherits local host CLI session — zero credentials stored.
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-args-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Args Template (one per line)
        </label>
        <textarea
          id={`harness-args-${node.id}`}
          rows={3}
          value={argsText}
          onChange={(event) => {
            const nextText = event.target.value;
            setArgsText(nextText);
            emitHarnessUpdate({ args_template: parseArgsLines(nextText) });
          }}
          placeholder={'--print\n{{prompt}}'}
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-prompt-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Prompt Template
        </label>
        <textarea
          id={`harness-prompt-${node.id}`}
          rows={4}
          value={currentHarness.prompt_template}
          onChange={(event) => {
            emitHarnessUpdate({ prompt_template: event.target.value });
          }}
          placeholder="Inspect workspace and apply task."
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-globs-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-muted-foreground"
        >
          Output Globs (comma or newline separated)
        </label>
        <textarea
          id={`harness-globs-${node.id}`}
          rows={2}
          value={globsText}
          onChange={(event) => {
            const nextText = event.target.value;
            setGlobsText(nextText);
            emitHarnessUpdate({ output_globs: parseGlobList(nextText) });
          }}
          placeholder="dist/*.png, artifacts/*.glb"
          className={EDITOR_MONO_TEXTAREA_CLASS}
        />
      </div>
    </div>
  );
}

export const harnessNodePlugin: NodePlugin = {
  kind: 'Harness',
  displayName: 'Agent',
  description:
    'Runs a configured agent or local CLI harness over an isolated git worktree.',
  accentClass: HARNESS_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = {
      Harness: {
        cli_bin: 'claude',
        args_template: ['--print', '{{prompt}}'],
        prompt_template: 'Inspect workspace and apply task.',
        output_globs: [],
      },
    };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Agent',
      position,
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
  },
  getPorts(node: FlowNode): {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  } {
    if (node.inputs.length === 0 && node.outputs.length === 0) {
      return createDefaultPortsForKind(node.kind);
    }
    return {
      inputs: node.inputs,
      outputs: node.outputs,
    };
  },
  CardComponent: HarnessNodeCard,
  ConfigEditorComponent: HarnessNodeConfigEditor,
};
