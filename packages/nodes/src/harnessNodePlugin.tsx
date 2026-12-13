import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  FlowNode,
  FlowNodeUiMeta,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  OutputKind,
  PortSchema,
} from '@prometheon/contracts';
import { Badge, Button } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { Terminal } from 'lucide-react';
import { getOutputKindBadgeStyle } from './agentHelpers';
import { joinClassNames } from './classNames';
import { NodeCardShell } from './NodeCardShell';

const HARNESS_ACCENT_CLASS: string =
  'border-cyan-500/40 bg-cyan-500/15 text-cyan-300';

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
  readonly tone: BadgeTone;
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
    return { label: 'unset binary', tone: 'warning' };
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
    return { label: stem, tone: 'info' };
  }

  if (lower.includes('fake') || lower.includes('fixture')) {
    return { label: basename, tone: 'accent' };
  }

  return { label: `custom: ${basename}`, tone: 'neutral' };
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

function formatNodeOutputKindLabel(kind: OutputKind): string {
  const style = getOutputKindBadgeStyle(kind);
  return kind === 'Cards'
    ? 'Output: Cards (Placeholder)'
    : `Output: ${style.label}`;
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

function HarnessNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const ports = harnessNodePlugin.getPorts(node);

  if (!('Harness' in node.kind)) {
    return (
      <NodeCardShell
        nodeId={node.id}
        title={node.label}
        kindLabel="Agent"
        kindBadgeTone="info"
        accentClass={HARNESS_ACCENT_CLASS}
        icon={<Terminal className="h-3.5 w-3.5" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
      >
        <p className="text-rose-300">Mismatched node kind for Agent plugin.</p>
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
  const subtitle =
    agentRole.length > 0
      ? `${agentRole} · ${profile.label}`
      : `CLI Harness · ${profile.label}`;
  const outputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
  const outputStyle = getOutputKindBadgeStyle(outputKind);

  return (
    <NodeCardShell
      nodeId={node.id}
      title={node.label}
      kindLabel="Agent"
      kindBadgeTone="info"
      accentClass={HARNESS_ACCENT_CLASS}
      icon={<Terminal className="h-3.5 w-3.5" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
    >
      <div className="space-y-1.5">
        <div className="flex flex-wrap items-center justify-between gap-1.5">
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge tone={profile.tone} testId={`harness-profile-${node.id}`}>
              <span className="font-mono">{profile.label}</span>
            </Badge>
            {turnId.length > 0 ? (
              <Badge tone="neutral" testId="agent-node-turn-badge">
                {`Turn: ${turnId}`}
              </Badge>
            ) : null}
          </div>
          <span
            data-testid={`harness-globs-${node.id}`}
            className="font-mono text-[10px] text-zinc-400"
          >
            {globLabel}
          </span>
        </div>

        <p
          data-testid={`agent-node-subtitle-${node.id}`}
          title={subtitle}
          className="truncate text-[11px] font-medium text-zinc-300"
        >
          {subtitle}
        </p>

        <div className="flex items-center">
          <span
            data-testid="agent-node-output-kind"
            className={joinClassNames(
              'inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
              outputStyle.className,
            )}
          >
            {formatNodeOutputKindLabel(outputKind)}
          </span>
        </div>

        <p
          data-testid={`harness-prompt-preview-${node.id}`}
          title={harness.prompt_template}
          className="line-clamp-2 break-words text-[11px] leading-4 text-zinc-400"
        >
          {truncatePrompt(harness.prompt_template, 110)}
        </p>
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
      <p className="text-xs text-rose-300">
        Mismatched node kind for Agent config editor.
      </p>
    );
  }

  const currentHarness = harness;
  const currentBasename = extractBinaryBasename(currentHarness.cli_bin).toLowerCase();
  const currentOutputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
  const currentTurnId: string = node.ui_meta?.turn_id ?? '';
  const currentRoleName: string = node.ui_meta?.agent_role ?? '';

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
          className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
          className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 focus:border-zinc-500 focus:outline-none"
        />
      </div>

      {/* Agent Preset / Role Quick Selector */}
      <div className="space-y-1.5">
        <span className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400">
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
                    ? 'border-zinc-400 bg-zinc-800 text-zinc-100'
                    : 'border-zinc-800 bg-[#121215] text-zinc-300 hover:border-zinc-700 hover:text-zinc-100',
                )}
              >
                <span>{preset.label}</span>
                <span className="font-mono text-[10px] text-zinc-500">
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
            className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
            className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 py-1.5 text-xs text-zinc-100 focus:border-zinc-500 focus:outline-none"
          >
            {ALL_OUTPUT_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {kind === 'Cards' ? 'Cards (Placeholder)' : kind}
              </option>
            ))}
          </select>
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`agent-node-turn-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
              updateUiMeta({ turn_id: nextVal.trim().length > 0 ? nextVal : null });
            }}
            placeholder="e.g. turn-1"
            className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 font-mono text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
          />
        </div>
      </div>

      <div className="space-y-1.5">
        <span className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400">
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
          className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
          className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 font-mono text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
        />
        <p className="text-[11px] text-zinc-400">
          Inherits local host CLI session — zero credentials stored.
        </p>
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-args-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
          className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-2 font-mono text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-prompt-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
          className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-2 font-mono text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
        />
      </div>

      <div className="space-y-1">
        <label
          htmlFor={`harness-globs-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-zinc-400"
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
          className="w-full rounded-md border border-zinc-800 bg-[#0b0b0d] px-2.5 py-2 font-mono text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-500 focus:outline-none"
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
